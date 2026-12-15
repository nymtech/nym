// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use std::sync::{Arc, mpsc};
use std::time::Instant;

use crate::client::lp::constants::{PACKET_BUFFER_SIZE, REPLY_SURB_BYTE_CAP};
use crate::client::lp::data::handler::LpDataHandler;
use crate::client::lp::data::handler::inbound::ClientInbound;
use crate::client::lp::data::handler::outbound::ClientOutbound;
use crate::client::lp::data::handler::pipeline::routing_security::{
    AnonymousReplyPreparer, SphinxPacketKind,
};
use crate::client::lp::data::handler::pipeline::{LpInboundPipeline, LpOutboundPipeline};
use crate::client::lp::data::input::LpOutboundMessageReceiver;
use crate::client::lp::data::listener::LpDataListener;
use crate::client::lp::data::shared::{LpGatewaySessions, SharedLpDataState};
use crate::client::lp::message::{LpMessage, LpReceivedMessage};
use crate::client::lp::reply_surbs::configs::ReplySurbConfigs;
use crate::client::lp::reply_surbs::recovery::SharedReplySurbRecoveryStore;
use crate::client::lp::reply_surbs::store::SharedReplySurbStore;
use crate::client::lp::reply_surbs::supply::ReplySurbSupply;
use crate::client::topology_control::LpTopologyAccessor;
use crate::config::Config;
use crate::error::ClientCoreError;

use nym_crypto::asymmetric::x25519;
use nym_crypto::rng::os_rng;
use nym_lp::transport::LpDatagramChannel;
use nym_lp_data::clients::traits::{Chunking, ClientWrappingPipeline};
use nym_lp_gateway_client::LpGatewayDataClient;
use nym_sphinx::addressing::clients::Recipient;
use nym_task::ShutdownTracker;
use nym_topology::NymTopologyError;
use tokio::net::UdpSocket;
use tracing::info;

pub mod handler;
pub mod input;
mod listener;
pub mod shared;

pub struct LpDataSetup<D = UdpSocket>
where
    D: LpDatagramChannel,
{
    listener: LpDataListener<D>,

    handler: LpDataHandler,

    /// Shutdown coordination
    shutdown: ShutdownTracker,
}

impl<D> LpDataSetup<D>
where
    // `'static` because the listener owning the socket is spawned as its own task
    D: LpDatagramChannel + 'static,
{
    /// Everything the LP data plane needs, from the parts a client already has.
    ///
    /// The two pipelines are built here rather than handed in, so that the one place that says how
    /// a message is wrapped is also the one that says how it is unwrapped.
    #[expect(clippy::too_many_arguments)]
    pub(crate) async fn new(
        config: &Config,
        encryption_keys: Arc<x25519::KeyPair>,
        gateway_sessions: LpGatewaySessions,
        topology_accessor: LpTopologyAccessor,
        received_tx: tokio::sync::mpsc::Sender<LpReceivedMessage>,
        outbound_input_rx: LpOutboundMessageReceiver,
        self_address: Recipient,
        shutdown: ShutdownTracker,
    ) -> Result<Self, ClientCoreError> {
        let socket =
            LpGatewayDataClient::<D>::bind(config.debug.lewes_protocol.data_socket_addr).await?;

        info!("LP data socket bound on {}", socket.local_address()?);

        // needs no config, so it can go into the outbound pipeline the configs follow from
        let reply_surb_recovery_store = SharedReplySurbRecoveryStore::default();

        // the workers get one of each pipeline, cloned from them. The outbound one is built first:
        // the reply SURB defaults follow from what it chunks a batch at
        let outbound_pipeline = LpOutboundPipeline::new(
            os_rng(),
            config.debug,
            topology_accessor.clone(),
            gateway_sessions.clone(),
            reply_surb_recovery_store.clone(),
            self_address,
        );

        // a batch travels to its recipient in one forward packet
        let capacity = outbound_pipeline
            .single_chunk_capacity(outbound_pipeline.chunk_size(SphinxPacketKind::Forward));
        let reply_surb_configs = ReplySurbConfigs::new(
            LpMessage::max_surbs_in_one_chunk(capacity),
            REPLY_SURB_BYTE_CAP,
        );

        // the store and Alice's supply start in the epoch her LP view shows; with none there is
        // nothing to build SURBs against, so the client does not start
        let epoch = topology_accessor
            .current_epoch_id()
            .ok_or(NymTopologyError::EmptyNetworkTopology)?;
        let now = Instant::now();

        // what both directions need; anything only one of them touches stays with that one
        let reply_surb_store = SharedReplySurbStore::new(reply_surb_configs.store, epoch, now);
        let shared_state = SharedLpDataState::new(
            gateway_sessions,
            reply_surb_store,
            reply_surb_recovery_store,
        );

        let supply = ReplySurbSupply::new(reply_surb_configs.supply, epoch, now);

        let anonymous_reply_preparer = AnonymousReplyPreparer::new(
            shared_state.reply_surb_store().clone(),
            reply_surb_configs.holding_queue,
            topology_accessor,
        );
        let inbound_pipeline = LpInboundPipeline::new(shared_state.clone(), encryption_keys);

        let (inbound_input_tx, inbound_input_rx) = mpsc::sync_channel(PACKET_BUFFER_SIZE);
        let (outbound_output_tx, outbound_output_rx) =
            tokio::sync::mpsc::channel(PACKET_BUFFER_SIZE);

        let listener = LpDataListener::new(
            socket,
            inbound_input_tx,
            outbound_output_rx,
            shutdown.clone_shutdown_token(),
        );

        // a pool of zero would silently drop everything handed to it
        let worker_count = config.debug.lewes_protocol.worker_threads.max(1);

        let inbound = ClientInbound::new(
            inbound_pipeline,
            inbound_input_rx,
            received_tx,
            worker_count,
            &shutdown,
        );

        let outbound = ClientOutbound::new(
            outbound_pipeline.with_anonymous_reply_preparer(anonymous_reply_preparer),
            outbound_input_rx,
            outbound_output_tx,
            shared_state,
            supply,
            worker_count,
            &shutdown,
        );

        let handler = LpDataHandler::new(inbound, outbound, &shutdown);

        Ok(LpDataSetup {
            listener,
            handler,
            shutdown,
        })
    }

    pub fn start_tasks(mut self) {
        // the listener owns the data socket: what arrives from gateways goes to the inbound
        // pipeline, and what the outbound pipeline finished goes out to them
        let mut listener = self.listener;
        self.shutdown
            .try_spawn_named(async move { listener.run().await }, "LP::LpDataListener");

        // the handler ticks both directions: inbound decrypts, unwraps and reassembles for the
        // client to read, outbound wraps what the client sends
        self.shutdown
            .try_spawn_named(async move { self.handler.run().await }, "LP::LpDataHandler");
    }
}
