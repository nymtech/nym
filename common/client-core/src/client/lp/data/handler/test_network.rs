// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! A client and the network around it, for the tests of its pipelines and of its handler.
//!
//! What sits between the client's two pipelines is the network a client cannot test: the gateway
//! decrypting the LP layer and forwarding, and each mix peeling one sphinx layer. Both are done here
//! by hand, with keys the test generated, which is what makes a test an assertion about the *format*
//! rather than about any node's behaviour.
//!
//! The client plays both Alice, who builds the SURBs, and Bob, who replies with them, so a reply
//! comes back to keys the test holds.

use nym_sphinx::receiver::ReconstructedMessage;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;

use nym_client_core_config_types::DebugConfig;
use nym_crypto::asymmetric::{ed25519, x25519};
use nym_crypto::rng::{OsRng, os_rng};
use nym_kkt_ciphersuite::KEM;
use nym_lp::peer::LpRemotePeer;
use nym_lp::{LpTransportSession, SessionsMock};
use nym_lp_data::clients::traits::{ClientUnwrappingPipeline, ClientWrappingPipeline};
use nym_lp_data::fragmentation::fragment::Fragment as LpFragment;
use nym_lp_data::fragmentation::reconstruction::MessageReconstructor as LpFrameReconstructor;
use nym_lp_data::packet::frame::{
    ForwardSphinxFrameAttributes, LpFrameKind, SphinxFrameAttributes,
};
use nym_lp_data::packet::{EncryptedLpPacket, LpFrame};
use nym_lp_data::{AddressedTimedData, PipelineInput, TimedPayload};
use nym_lp_gateway_client::extract_forwarded_response;
use nym_mixnet_contract_common::EpochId;
use nym_sphinx::addressing::clients::Recipient;
use nym_sphinx::addressing::nodes::NymNodeRoutingAddress;
use nym_sphinx::anonymous_replies::requests::AnonymousSenderTag;
use nym_sphinx::preparer::lp::{LpPacketPreparer, PreparedLpReplySurb};
use nym_sphinx::{NodeAddressBytes, ProcessedPacketData, SphinxPacket, SurbReplyRecovery};
use nym_topology::lp::{LpRoutingNode, LpTopology};
use nym_topology::{CachedEpochRewardedSet, NodeId, NymTopologyMetadata, SupportedRoles};
use time::OffsetDateTime;

use super::messages::ClientMessage;
use super::pipeline::{LpInboundPipeline, LpOutboundPipeline};
use crate::client::lp::data::shared::{LpGatewaySession, LpGatewaySessions, SharedLpDataState};
use crate::client::lp::message::LpMessage;
use crate::client::lp::payload_frame::PayloadFrame;
use crate::client::lp::reply_surbs::builder::SurbBatchBuilder;
use crate::client::lp::reply_surbs::test_helpers::{
    BATCH_SIZE, KNOWN_EPOCH, OPENER, controller, holding_queue_config,
};
use crate::client::lp::reply_surbs::{ReadyBatch, ReplySurbStatus, SurbBatch};
use crate::client::lp::stages::payload_framing::{LpDestination, LpOutboundOptions};
use crate::client::topology_control::LpTopologyAccessor;

/// How many mix hops a packet takes, which is what `random_path_to_egress` builds.
const MIX_LAYERS: usize = 3;

/// The key rotation the test network's topology shows.
pub(super) const KEY_ROTATION: u32 = 1;

/// The key rotation Alice's hand-built batches name: of the other parity than the topology's, so
/// that a reply's frame shows which of the two it was framed with.
pub(super) const BATCH_KEY_ROTATION: u32 = KEY_ROTATION + 1;

/// A node in the test network, with the private key its own layer is peeled with.
struct TestNode {
    routing: LpRoutingNode,
    sphinx_keys: x25519::KeyPair,
}

impl TestNode {
    fn new(node_id: NodeId, mixnode: bool) -> Self {
        let identity = ed25519::KeyPair::new(&mut rand::rng());
        let sphinx_keys = x25519::KeyPair::new(&mut rand::rng());

        TestNode {
            routing: LpRoutingNode {
                node_id,
                // distinct per node, so a peeled packet says which one it is addressed to
                data_host: format!("10.0.0.{node_id}:51264").parse().unwrap(),
                control_host: format!("10.0.0.{node_id}:41264").parse().unwrap(),
                ip_addresses: vec![format!("10.0.0.{node_id}").parse().unwrap()],
                identity_key: *identity.public_key(),
                sphinx_key: *sphinx_keys.public_key(),
                supported_roles: SupportedRoles {
                    mixnode,
                    mixnet_entry: !mixnode,
                    mixnet_exit: !mixnode,
                },
                control_port: 41264,
                data_port: 51264,
                // nothing here dials, so the remote peer's keys are never used
                remote_peer: LpRemotePeer::new((*sphinx_keys.public_key()).into()),
                build_version: semver::Version::new(1, 39, 0),
            },
            sphinx_keys,
        }
    }

    /// How a sphinx packet on an LP route names this node as its next hop.
    fn sphinx_address(&self) -> String {
        let routing: NymNodeRoutingAddress = self.routing.data_host.into();
        let address: NodeAddressBytes = routing.try_into().unwrap();

        address.as_base58_string()
    }
}

/// A batch as Alice sends it, and what she keeps to recover the replies sent with its SURBs.
pub(super) struct AliceBatch {
    pub(super) batch: SurbBatch,
    pub(super) recoveries: Vec<SurbReplyRecovery>,
}

/// Everything the two pipelines need, plus the keys to play the network between them.
pub(super) struct TestNetwork {
    /// Every node on the route - the mixes and the egress gateway - by the address a sphinx packet
    /// names them with.
    node_keys: HashMap<String, x25519::KeyPair>,

    /// The mixes by id, which is how the LP frame names the first of them.
    mix_addresses: HashMap<NodeId, String>,

    /// What the topology is built from whenever it is made to show an epoch.
    routing_nodes: Vec<LpRoutingNode>,
    rewarded_set: CachedEpochRewardedSet,

    /// Where this client's packets go, and the gateway's half of the session they arrive on.
    pub(super) gateway_address: SocketAddr,
    gateway_session: LpTransportSession,

    /// Who the message is for, and the key its last sphinx layer is peeled with.
    pub(super) recipient: Recipient,
    recipient_keys: Arc<x25519::KeyPair>,

    pub(super) topology_accessor: LpTopologyAccessor,
    pub(super) shared_state: SharedLpDataState,

    /// The sending end of the controller's buffer of ready batches, which a builder stepped by
    /// the test fills.
    ready_batch_tx: tokio::sync::mpsc::Sender<ReadyBatch>,
}

impl TestNetwork {
    pub(super) fn new() -> Self {
        // one mix per layer to route through, plus the gateway the recipient sits behind
        let mixes: Vec<_> = (1..=MIX_LAYERS)
            .map(|i| TestNode::new(i as NodeId, true))
            .collect();
        let egress = TestNode::new(MIX_LAYERS as NodeId + 1, false);

        // layer membership is what route selection draws from, so it has to be said explicitly
        let mut rewarded_set = CachedEpochRewardedSet::default();
        for (layer, mix) in mixes.iter().enumerate() {
            let id = mix.routing.node_id;
            match layer {
                0 => rewarded_set.layer1.insert(id),
                1 => rewarded_set.layer2.insert(id),
                _ => rewarded_set.layer3.insert(id),
            };
        }

        let routing_nodes: Vec<_> = mixes
            .iter()
            .chain(std::iter::once(&egress))
            .map(|node| node.routing.clone())
            .collect();

        // the epoch the reply SURB controller starts in and the fixtures' stores and supplies know,
        // so that a batch the client builds is of the epoch its supply counts in
        let topology_accessor = LpTopologyAccessor::new();
        topology_accessor.manually_change_topology(Self::topology_showing(
            KNOWN_EPOCH,
            &rewarded_set,
            &routing_nodes,
        ));

        // the recipient is behind the egress gateway, which is how a route to them is found
        let recipient_keys = Arc::new(x25519::KeyPair::new(&mut rand::rng()));
        let recipient_identity = ed25519::KeyPair::new(&mut rand::rng());
        let recipient = Recipient::new(
            *recipient_identity.public_key(),
            *recipient_keys.public_key(),
            egress.routing.identity_key,
        );

        // the session the client would have established with its own gateway at startup
        let sessions = SessionsMock::mock_seeded_post_handshake(42, KEM::default());
        let gateway_address: SocketAddr = "10.0.0.42:51264".parse().unwrap();

        let gateway_sessions = LpGatewaySessions::default();
        gateway_sessions.insert(LpGatewaySession {
            gateway: egress.routing.identity_key,
            session: sessions.initiator,
            data_address: gateway_address,
        });

        let (reply_surb_controller, ready_batch_tx) =
            controller(topology_accessor.clone(), Instant::now());

        TestNetwork {
            mix_addresses: mixes
                .iter()
                .map(|mix| (mix.routing.node_id, mix.sphinx_address()))
                .collect(),
            // the egress gateway peels a layer too, so its key belongs here with the mixes'
            node_keys: mixes
                .into_iter()
                .chain(std::iter::once(egress))
                .map(|node| (node.sphinx_address(), node.sphinx_keys))
                .collect(),
            routing_nodes,
            rewarded_set,
            gateway_address,
            gateway_session: sessions.responder,
            recipient,
            recipient_keys,
            shared_state: SharedLpDataState::new(gateway_sessions, reply_surb_controller),
            topology_accessor,
            ready_batch_tx,
        }
    }

    /// Have the topology show `epoch`, as a refresh does once the network has moved on.
    pub(super) fn show_epoch(&self, epoch: EpochId) {
        self.topology_accessor
            .manually_change_topology(Self::topology_showing(
                epoch,
                &self.rewarded_set,
                &self.routing_nodes,
            ));
    }

    /// The network's nodes, as a topology showing `epoch`.
    fn topology_showing(
        epoch: EpochId,
        rewarded_set: &CachedEpochRewardedSet,
        routing_nodes: &[LpRoutingNode],
    ) -> LpTopology {
        let metadata = NymTopologyMetadata::new(KEY_ROTATION, epoch, OffsetDateTime::now_utc());
        LpTopology::new(metadata, rewarded_set.clone(), routing_nodes.to_vec())
    }

    /// The plaintext of every sphinx packet the client builds: a framed payload.
    pub(super) fn plaintext_size() -> usize {
        LpOutboundPipeline::<OsRng>::framed_payload_size()
    }

    /// A packet preparer as the client builds one from its default config.
    pub(super) fn preparer() -> LpPacketPreparer<OsRng> {
        let traffic = DebugConfig::default().traffic;
        LpPacketPreparer::new(
            os_rng(),
            traffic.disable_mix_hops,
            traffic.average_packet_delay,
        )
    }

    /// The client's outbound pipeline: it replies to sender tags through the controller both
    /// directions share.
    pub(super) fn outbound(&self) -> LpOutboundPipeline<OsRng> {
        LpOutboundPipeline::new(
            os_rng(),
            DebugConfig::default(),
            self.topology_accessor.clone(),
            self.shared_state.sessions().clone(),
            self.shared_state.reply_surb_controller().clone(),
            holding_queue_config(),
        )
    }

    pub(super) fn inbound(&self) -> LpInboundPipeline {
        LpInboundPipeline::new(self.shared_state.clone(), self.recipient_keys.clone())
    }

    /// A batch builder as the client builds one, filling `ready_batches`: it builds its SURBs for
    /// itself, the recipient, with `sessions` to look its main gateway up in.
    pub(super) fn builder(
        &self,
        sessions: LpGatewaySessions,
        ready_batches: tokio::sync::mpsc::Sender<ReadyBatch>,
    ) -> SurbBatchBuilder<OsRng> {
        SurbBatchBuilder::new(
            os_rng(),
            DebugConfig::default(),
            self.topology_accessor.clone(),
            sessions,
            self.recipient,
            BATCH_SIZE,
            ready_batches,
        )
    }

    /// `batches` more ready batches in the controller's buffer, built as the builder's thread
    /// builds them, against the topology as it stands.
    pub(super) fn build_ready_batches(&self, batches: usize) {
        let mut builder = self.builder(
            self.shared_state.sessions().clone(),
            self.ready_batch_tx.clone(),
        );
        for _ in 0..batches {
            let batch = builder
                .build_batch()
                .expect("the builder could not build a batch");
            self.ready_batch_tx
                .try_send(batch)
                .expect("the buffer of ready batches has no room");
        }
    }

    /// What `bob` sends for a reply of `data` to `sender_tag`, as the gateway forwards it.
    pub(super) fn replies(
        &mut self,
        bob: &mut LpOutboundPipeline<OsRng>,
        sender_tag: AnonymousSenderTag,
        data: Vec<u8>,
        now: Instant,
    ) -> Vec<LpFrame> {
        // as the client's outbound handler hands a reply to its pipeline
        let reply = PipelineInput::new(
            LpMessage::Plain(data).into_bytes(),
            LpOutboundOptions {
                destination: LpDestination::SenderTag(sender_tag),
            },
            self.gateway_address,
        );
        let packets = bob.process(Some(reply), now).unwrap();
        self.forwarded(packets, now)
    }

    /// A batch of SURBs that end at this network's client, built as Alice builds them.
    pub(super) fn alice_batch(&self, batch_number: u32) -> AliceBatch {
        let mut preparer = Self::preparer();
        let topology = self.topology_accessor.current_route_provider().unwrap();
        let (surbs, recoveries) = (0..BATCH_SIZE)
            .map(|_| {
                let prepared: PreparedLpReplySurb = preparer
                    .generate_reply_surb_for_lp(&topology, &self.recipient)
                    .unwrap();
                (prepared.surb, prepared.recovery)
            })
            .unzip();

        AliceBatch {
            batch: SurbBatch {
                epoch_id: KNOWN_EPOCH,
                key_rotation_id: BATCH_KEY_ROTATION,
                batch_number,
                surbs,
            },
            recoveries,
        }
    }

    /// Alice's conversation with this network's client started and its opener sent the whole way:
    /// issued from ready batches by a run of her pipeline, which enters their recovery material,
    /// and filed into Bob's store by the client's inbound. Her sender tag in it.
    pub(super) fn send_opener(&mut self, now: Instant) -> AnonymousSenderTag {
        self.build_ready_batches(OPENER / BATCH_SIZE);
        let sender_tag = self
            .shared_state
            .reply_surb_controller()
            .record_data_sent(self.recipient, now);

        let packets = self.outbound().process(None, now).unwrap();
        assert!(
            self.receive_packets(packets, now).is_empty(),
            "a batch was handed on"
        );
        sender_tag
    }

    /// A forward packet to this network's client carrying `plaintext` as its payload, as the
    /// gateway forwards it.
    pub(super) fn forward_packet_carrying(&self, plaintext: &[u8]) -> LpFrame {
        let topology = self.topology_accessor.current_route_provider().unwrap();
        Self::preparer()
            .prepare_chunk_for_lp(
                plaintext,
                Self::plaintext_size(),
                &topology,
                &self.recipient,
            )
            .unwrap()
    }

    /// A message from Alice the whole way to this network's client: what its inbound hands on.
    pub(super) fn deliver(
        &mut self,
        message: LpMessage,
        now: Instant,
    ) -> Vec<ReconstructedMessage> {
        let to_client = LpOutboundOptions {
            destination: LpDestination::Recipient(Box::new(self.recipient)),
        };
        let packets = self
            .outbound()
            .process(
                Some(PipelineInput::new(
                    message.into_bytes(),
                    to_client,
                    self.gateway_address,
                )),
                now,
            )
            .unwrap();

        self.receive_packets(packets, now)
    }

    /// Packets the client sent, the whole way back to it: what its inbound hands on.
    fn receive_packets(
        &mut self,
        packets: Vec<AddressedTimedData<EncryptedLpPacket>>,
        now: Instant,
    ) -> Vec<ReconstructedMessage> {
        let frames = self.forwarded(packets, now);
        self.receive(frames, now)
    }

    /// Frames the gateway forwards, carried by the mixes to this network's client: what its inbound
    /// hands on.
    pub(super) fn receive(&self, frames: Vec<LpFrame>, now: Instant) -> Vec<ReconstructedMessage> {
        let mut inbound = self.inbound();
        frames
            .into_iter()
            .filter_map(|frame| {
                let attributes =
                    ForwardSphinxFrameAttributes::try_from(frame.header.frame_attributes).unwrap();
                let arriving = self.route_to_recipient(attributes.next_hop, &frame.content);
                inbound.process_unwrapped(
                    TimedPayload::new(now, arriving),
                    ClientMessage::Sphinx(SphinxFrameAttributes {
                        key_rotation: attributes.key_rotation,
                    }),
                )
            })
            .collect()
    }

    /// A reply packet the whole way to this network's client, recovered with whichever of
    /// `recoveries` its identifier names: the status its frame carries, and its chunk.
    pub(super) fn recover_reply(
        &self,
        frame: LpFrame,
        recoveries: &[SurbReplyRecovery],
    ) -> (ReplySurbStatus, Vec<u8>) {
        let attributes = ForwardSphinxFrameAttributes::try_from(frame.header.frame_attributes)
            .expect("the forwarding attributes did not parse back");
        let arriving = self.route_to_recipient(attributes.next_hop, &frame.content);

        let processed = SphinxPacket::from_bytes(&arriving)
            .unwrap()
            .process(self.recipient_keys.private_key().as_ref())
            .unwrap();
        let ProcessedPacketData::FinalHop {
            identifier,
            payload,
            ..
        } = processed.data
        else {
            panic!("the reply did not end at the client that built the SURB");
        };

        let recovery = recoveries
            .iter()
            .find(|recovery| recovery.identifier() == &identifier)
            .expect("the reply named a SURB that was not in the batch");
        let plaintext = recovery.recover_plaintext(payload).unwrap();

        let PayloadFrame::ReplyData { status, data } = PayloadFrame::try_from_bytes(plaintext)
            .expect("the reply's payload is not a payload frame")
        else {
            panic!("the reply did not come framed as reply data");
        };
        (status, data)
    }

    /// What the entry gateway does with the client's packets: decrypt the LP layer, and put back
    /// together the frames a sphinx packet was split across, before forwarding it.
    pub(super) fn forwarded(
        &mut self,
        packets: Vec<AddressedTimedData<EncryptedLpPacket>>,
        now: Instant,
    ) -> Vec<LpFrame> {
        // a sphinx packet does not fit in one frame, so this is the counterpart of the outbound
        // side's fragmentation
        let reconstructor = LpFrameReconstructor::default();
        let mut rebuilt = Vec::new();

        for packet in packets {
            assert_eq!(
                self.gateway_address, packet.dst,
                "a packet went somewhere other than our own gateway"
            );

            let frame =
                extract_forwarded_response(packet.data.data, &mut self.gateway_session).unwrap();
            match frame.kind() {
                LpFrameKind::FragmentedData => {
                    let fragment = LpFragment::try_from(frame).unwrap();
                    if let Some(whole) = reconstructor.insert_new_fragment(fragment, now) {
                        rebuilt.push(whole.unwrap());
                    }
                }
                // small enough to have travelled whole
                _ => rebuilt.push(frame),
            }
        }

        rebuilt
    }

    /// What each node on the route does: peel its own layer and pass the packet on.
    ///
    /// Returns the packet as it would reach the recipient, after the mix layers and then the
    /// recipient's egress gateway - the hop that can actually reach them.
    pub(super) fn route_to_recipient(&self, first_hop: NodeId, sphinx_bytes: &[u8]) -> Vec<u8> {
        let mut address = self
            .mix_addresses
            .get(&first_hop)
            .expect("the frame named a first hop that is not a mix in the topology")
            .clone();
        let mut packet = SphinxPacket::from_bytes(sphinx_bytes).unwrap();

        for hop in 0..=MIX_LAYERS {
            let keys = self
                .node_keys
                .get(&address)
                .unwrap_or_else(|| panic!("hop {hop} names a node that is not in the topology"));

            match packet.process(keys.private_key().as_ref()).unwrap().data {
                ProcessedPacketData::ForwardHop {
                    next_hop_packet,
                    next_hop_address,
                    ..
                } => {
                    packet = next_hop_packet;
                    address = next_hop_address.as_base58_string();
                }
                ProcessedPacketData::FinalHop { .. } => {
                    panic!("the packet ended at hop {hop}, before reaching the recipient")
                }
            }
        }

        packet.to_bytes()
    }
}
