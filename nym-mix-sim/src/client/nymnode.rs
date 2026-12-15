// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! [`SimNymClient`] — simulated client that produces sphinx-in-LP packets
//! consumed by the [`SimNymNode`](crate::node::nymnode::SimNymNode).
//!
//! Both directions are the real client's: [`LpOutboundPipeline`] wraps what this client sends and
//! [`LpInboundPipeline`] unwraps what arrives, the same two a `nym-client` runs. What the simulation
//! supplies is only what a client would otherwise learn from a directory and a control plane - a
//! topology, a session per node, and who to address.

use std::{sync::Arc, time::Instant};

use nym_client_core::client::lp::constants::REPLY_SURB_BYTE_CAP;
use nym_client_core::client::lp::data::handler::pipeline::inbound::LpInboundPipeline;
use nym_client_core::client::lp::data::handler::pipeline::outbound::{
    LpDestination, LpOutboundOptions, LpOutboundPipeline,
};
use nym_client_core::client::lp::data::handler::pipeline::routing_security::SphinxPacketKind;
use nym_client_core::client::lp::data::shared::{LpGatewaySessions, SharedLpDataState};
use nym_client_core::client::lp::message::LpMessage;
use nym_client_core::client::lp::reply_surbs::configs::ReplySurbConfigs;
use nym_client_core::client::lp::reply_surbs::recovery::SharedReplySurbRecoveryStore;
use nym_client_core::client::lp::reply_surbs::store::SharedReplySurbStore;
use nym_client_core::client::topology_control::LpTopologyAccessor;
use nym_crypto::asymmetric::x25519;
use nym_lp::peer::LpLocalPeer;
use nym_lp_data::{
    AddressedTimedData, PipelineInput,
    clients::traits::{Chunking, ClientUnwrappingPipeline, ClientWrappingPipeline},
    packet::EncryptedLpPacket,
};
use nym_sphinx_addressing::ClientAddress;
use rand::rngs::StdRng;

use crate::{
    client::{AppMessage, BaseClient, ClientId, ProcessingClient},
    peers::random_peer_mlkem_only,
    sim::env::SimEnv,
    topology::{TopologyClient, directory::Directory},
};

/// A simulated client that produces sphinx-in-LP packets.
///
/// Timestamps are [`Instant`]s, as the real pipelines require.
///
/// Transport and routing are handled by the embedded [`BaseClient`]; this
/// struct adds the wrapping/unwrapping pipelines.
pub type SimNymClient = BaseClient<SimNymProcessingClient, EncryptedLpPacket>;

impl SimNymClient {
    /// Open both endpoints through `env` and return a new client.
    ///
    /// # Errors
    ///
    /// Returns an error if either endpoint cannot be opened.
    pub fn new(
        topology_client: TopologyClient,
        directory: Arc<Directory>,
        env: &mut dyn SimEnv,
    ) -> anyhow::Result<(Self, SimNymClientLpIdentity)> {
        // LP keys are generated per run, as they are for nodes: the simulation carries no identity
        // across runs and an ML-KEM768 keypair would be kilobytes of JSON per client.
        let local_peer = random_peer_mlkem_only(&mut env.rng());

        // the driver fills this in, one session per node - which is what a real client would have
        // got from registering, except that it registers with every node here
        let sessions = LpGatewaySessions::default();

        let identity = SimNymClientLpIdentity {
            client_id: topology_client.client_id,
            local_peer,
            sessions: sessions.clone(),
            client_address: directory
                .client(topology_client.client_id)
                .map(|client| client.client_address)
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "client {} is not in the directory",
                        topology_client.client_id
                    )
                })?,
        };

        // what a client would refresh from a nym-api, standing still for the whole run
        let lp_topology = directory.as_lp_topology();
        let epoch = lp_topology.metadata().absolute_epoch_id;
        let topology_accessor = LpTopologyAccessor::new();
        topology_accessor.manually_change_topology(lp_topology);

        // the sphinx key this client is the final hop with, as a keypair the pipeline can peel with
        let sphinx_public = x25519::PublicKey::from(&topology_client.sphinx_private_key);
        let sphinx_keys = x25519::KeyPair::from_bytes(
            &topology_client.sphinx_private_key.to_bytes(),
            &sphinx_public.to_bytes(),
        )?;

        // where the reply SURBs this client builds lead
        let self_address = directory
            .recipient_of(topology_client.client_id)
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "client {} has no gateway in the directory",
                    topology_client.client_id
                )
            })?;

        // built as a client builds them: the outbound pipeline first, since the reply SURB defaults
        // follow from what it chunks a batch at
        let rng = env.rng();
        let reply_surb_recovery_store = SharedReplySurbRecoveryStore::default();
        let wrapper = LpOutboundPipeline::new(
            env.rng(),
            env.debug_config(),
            topology_accessor,
            sessions.clone(),
            reply_surb_recovery_store.clone(),
            self_address,
        );
        let capacity = wrapper.single_chunk_capacity(wrapper.chunk_size(SphinxPacketKind::Forward));
        let reply_surb_configs = ReplySurbConfigs::new(
            LpMessage::max_surbs_in_one_chunk(capacity),
            REPLY_SURB_BYTE_CAP,
        );
        let shared_state = SharedLpDataState::new(
            sessions,
            SharedReplySurbStore::new(reply_surb_configs.store, epoch, Instant::now()),
            reply_surb_recovery_store,
        );

        let processing_client = SimNymProcessingClient {
            directory: directory.clone(),
            rng,
            wrapper,
            unwrapper: LpInboundPipeline::new(shared_state, Arc::new(sphinx_keys)),
        };

        let client = BaseClient::new_base(&topology_client, processing_client, env)?;

        Ok((client, identity))
    }
}

/// What a client has to expose for the driver to pair it with the nodes.
///
/// A client's entry is drawn per packet, so it holds a session with every node rather than one
/// gateway. The node side of each session is filed under [`Self::client_address`] - that, not an
/// IP, is how a node addresses a client.
pub struct SimNymClientLpIdentity {
    pub client_id: ClientId,
    pub local_peer: LpLocalPeer,
    pub sessions: LpGatewaySessions,
    pub client_address: ClientAddress,
}

/// Drives the real client pipelines from the simulation's own clock and directory.
pub struct SimNymProcessingClient {
    /// Where the entry node for each packet is drawn from, and who its recipients are.
    directory: Arc<Directory>,

    /// Draws that entry node. The pipelines carry their own randomness.
    rng: StdRng,

    wrapper: LpOutboundPipeline<StdRng>,
    unwrapper: LpInboundPipeline,
}

impl ProcessingClient<EncryptedLpPacket> for SimNymProcessingClient {
    fn process(
        &mut self,
        input: Option<AppMessage>,
        timestamp: Instant,
    ) -> Vec<AddressedTimedData<EncryptedLpPacket>> {
        let input = match input {
            None => None,
            Some(AppMessage { dst, payload }) => {
                let Some(recipient) = self.directory.recipient_of(dst) else {
                    tracing::error!("Destination {dst} does not exist in the topology");
                    return Vec::new();
                };

                // any gateway will do, and a gateway is never a mix layer, so whichever is drawn is
                // never the first hop the pipeline then asks it to forward to
                let Some(entry) = self.directory.random_gateway(&mut self.rng) else {
                    tracing::error!("the topology has no gateway to send through");
                    return Vec::new();
                };

                Some(PipelineInput::new(
                    LpMessage::Plain(payload).into_bytes(),
                    LpOutboundOptions {
                        destination: LpDestination::Recipient(Box::new(recipient)),
                    },
                    entry.addr,
                ))
            }
        };

        self.wrapper
            .process(input, timestamp)
            .inspect_err(|e| tracing::error!("Failed to wrap a packet: {e}"))
            .unwrap_or_default()
    }

    fn unwrap(
        &mut self,
        input: EncryptedLpPacket,
        timestamp: Instant,
    ) -> anyhow::Result<Option<Vec<u8>>> {
        Ok(self
            .unwrapper
            .unwrap(input, timestamp)?
            .map(|message| message.data))
    }
}
