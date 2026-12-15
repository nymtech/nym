// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! A client at one end and the provider's pair at the other: requests reach the provider, and its
//! replies come back to the client through her reply SURBs.
//!
//! What sits between them is the part a provider cannot test: the gateway reading a frame and
//! forwarding the sphinx packet inside. That is done here by hand, with keys this test generated,
//! which makes these assertions about the *format* rather than about any node's behaviour.
//!
//! Mix hops are disabled throughout, so a route is one gateway rather than four nodes. The layer
//! that matters is the same either way - the provider and the client are each the last sphinx hop
//! of what is sent to them.
//!
//! The provider's pipelines are built by its own start-up's function. Its outbound one is driven
//! through the handler's tick, since a reply held for a SURB leaves on a later one.
//!
//! Alice runs as a client does where replies are concerned: her supply orders her batches, the
//! pipeline her workers use builds them, and her inbound reads the replies and applies their
//! statuses.

use std::sync::Arc;
use std::time::Instant;

use nym_client_core::client::lp::data::handler::messages::ClientMessage;
use nym_client_core::client::lp::data::handler::pipeline::inbound::LpInboundPipeline;
use nym_client_core::client::lp::data::handler::pipeline::outbound::{
    LpDestination, LpOutboundOptions, LpOutboundPipeline,
};
use nym_client_core::client::lp::data::handler::pipeline::routing_security::SphinxPacketKind;
use nym_client_core::client::lp::data::shared::{LpGatewaySessions, SharedLpDataState};
use nym_client_core::client::lp::message::{LpMessage, LpReceivedMessage};
use nym_client_core::client::lp::reply_surbs::configs::ReplySurbConfigs;
use nym_client_core::client::lp::reply_surbs::recovery::SharedReplySurbRecoveryStore;
use nym_client_core::client::lp::reply_surbs::store::SharedReplySurbStore;
use nym_client_core::client::lp::reply_surbs::supply::ReplySurbSupply;
use nym_client_core::client::topology_control::LpTopologyAccessor;
use nym_client_core::config::DebugConfig;
use nym_crypto::asymmetric::{ed25519, x25519};
use nym_crypto::rng::{os_rng, OsRng};
use nym_lp::peer::LpRemotePeer;
use nym_lp_data::clients::traits::{
    Chunking, ClientUnwrappingPipeline, ClientWrappingPipeline, RoutingSecurity,
};
use nym_lp_data::packet::frame::{
    ForwardSphinxFrameAttributes, LpFrameKind, SphinxFrameAttributes,
};
use nym_lp_data::packet::LpFrame;
use nym_lp_data::{PipelinePayload, TimedPayload};
use nym_sphinx::addressing::clients::Recipient;
use nym_sphinx::addressing::nodes::NymNodeRoutingAddress;
use nym_sphinx::anonymous_replies::requests::AnonymousSenderTag;
use nym_sphinx::{ProcessedPacketData, SphinxPacket};
use nym_test_utils::helpers::deterministic_rng;
use nym_topology::lp::{LpRoutingNode, LpTopology};
use nym_topology::{CachedEpochRewardedSet, NodeId, NymTopologyMetadata, SupportedRoles};
use time::OffsetDateTime;

use super::SpInboundPipeline;
use crate::embedded::{provider_output_channel, ProviderOutputReceiver};
use crate::lp::build_pipelines;
use crate::lp::constants::{
    PIPELINE_TICKING_DURATION, PROVIDER_CHANNEL_BUFFER, REPLY_SURB_BYTE_CAP,
};
use crate::lp::handler::outbound::{ServiceProviderReply, SpOutbound};

/// The epoch and key rotation the test network's topology shows.
const EPOCH: u32 = 1;
const KEY_ROTATION: u32 = 0;

/// The SURBs in one of Alice's batches.
const BATCH_SIZE: usize = 6;

/// The gateway both ends sit behind, the provider, and Alice, a client talking to it.
struct TestNetwork {
    gateway_id: NodeId,
    gateway_keys: x25519::KeyPair,

    /// The provider's address, and the key its inbound half peels with.
    provider_address: Recipient,
    provider_keys: Arc<x25519::KeyPair>,

    /// Alice's address, and the key she peels replies with.
    alice_address: Recipient,
    alice_keys: Arc<x25519::KeyPair>,

    /// What Alice recovers replies with: entered by her pipeline as it builds her batches, taken
    /// out by her inbound as the replies arrive.
    alice_recovery_store: SharedReplySurbRecoveryStore,

    topology_accessor: LpTopologyAccessor,
}

impl TestNetwork {
    fn new() -> Self {
        let mut rng = deterministic_rng();

        let gateway_id: NodeId = 1;
        let gateway_identity = ed25519::KeyPair::new(&mut rng);
        let gateway_keys = x25519::KeyPair::new(&mut rng);

        let routing = LpRoutingNode {
            node_id: gateway_id,
            data_host: "10.0.0.1:51264".parse().unwrap(),
            control_host: "10.0.0.1:41264".parse().unwrap(),
            ip_addresses: vec!["10.0.0.1".parse().unwrap()],
            identity_key: *gateway_identity.public_key(),
            sphinx_key: *gateway_keys.public_key(),
            supported_roles: SupportedRoles {
                mixnode: false,
                mixnet_entry: true,
                mixnet_exit: true,
            },
            control_port: 41264,
            data_port: 51264,
            // nothing here dials, so the remote peer's keys are never used
            remote_peer: LpRemotePeer::new((*gateway_keys.public_key()).into()),
            build_version: "1.39.0".parse().unwrap(),
        };

        let mut rewarded_set = CachedEpochRewardedSet::default();
        rewarded_set.entry_gateways.insert(gateway_id);
        rewarded_set.exit_gateways.insert(gateway_id);

        let topology_accessor = LpTopologyAccessor::new();
        topology_accessor.manually_change_topology(LpTopology::new(
            NymTopologyMetadata::new(KEY_ROTATION, EPOCH, OffsetDateTime::now_utc()),
            rewarded_set,
            vec![routing.clone()],
        ));

        // both ends sit behind that gateway, which is how a route to either is found
        let provider_keys = Arc::new(x25519::KeyPair::new(&mut rng));
        let provider_address = Recipient::new(
            *ed25519::KeyPair::new(&mut rng).public_key(),
            *provider_keys.public_key(),
            routing.identity_key,
        );
        let alice_keys = Arc::new(x25519::KeyPair::new(&mut rng));
        let alice_address = Recipient::new(
            *ed25519::KeyPair::new(&mut rng).public_key(),
            *alice_keys.public_key(),
            routing.identity_key,
        );

        TestNetwork {
            gateway_id,
            gateway_keys,
            provider_address,
            provider_keys,
            alice_address,
            alice_keys,
            alice_recovery_store: SharedReplySurbRecoveryStore::default(),
            topology_accessor,
        }
    }

    /// The provider's two directions, built as its start-up builds them.
    fn provider(&self) -> TestProvider {
        let (inbound, outbound) = build_pipelines(
            self.provider_keys.clone(),
            self.topology_accessor.clone(),
            EPOCH,
        );

        let (replies, from_provider) = tokio::sync::mpsc::channel(PROVIDER_CHANNEL_BUFFER);
        let (to_node, frames) = provider_output_channel(1);

        TestProvider {
            inbound,
            outbound: SpOutbound::new(outbound, from_provider, to_node),
            replies,
            frames,
        }
    }

    /// The pipeline Alice sends with: a client's own.
    fn alice_outbound(&self) -> LpOutboundPipeline<OsRng> {
        let mut debug_config = DebugConfig::default();
        // one gateway is a whole route, which is all this test needs to reach a final hop
        debug_config.traffic.disable_mix_hops = true;

        // nothing here encrypts for a gateway, so Alice holds no session
        LpOutboundPipeline::new(
            os_rng(),
            debug_config,
            self.topology_accessor.clone(),
            LpGatewaySessions::default(),
            self.alice_recovery_store.clone(),
            self.alice_address,
        )
    }

    /// Alice as a client starts, with her supply and pipelines built from the defaults its
    /// start-up computes.
    fn alice(&self, now: Instant) -> TestAlice {
        let reply_surb_configs = ReplySurbConfigs::new(BATCH_SIZE, REPLY_SURB_BYTE_CAP);
        let shared_state = SharedLpDataState::new(
            LpGatewaySessions::default(),
            SharedReplySurbStore::new(reply_surb_configs.store, EPOCH, now),
            self.alice_recovery_store.clone(),
        );

        TestAlice {
            supply: ReplySurbSupply::new(reply_surb_configs.supply, EPOCH, now),
            outbound: self.alice_outbound(),
            inbound: LpInboundPipeline::new(shared_state, self.alice_keys.clone()),
        }
    }

    /// Alice's message as her pipeline wraps it for the provider, short of the two wire stages
    /// that encrypt for her gateway and split for the MTU: one frame per sphinx packet, as her
    /// gateway reads it.
    fn alice_frames(&self, message: LpMessage, now: Instant) -> Vec<LpFrame> {
        let mut alice = self.alice_outbound();
        let to_provider = LpOutboundOptions {
            destination: LpDestination::Recipient(Box::new(self.provider_address)),
        };
        let chunk_size = alice.chunk_size(SphinxPacketKind::Forward);
        // nothing reads where Alice's frames would go: her gateway is played by hand
        let input = PipelinePayload::new(
            now,
            message.into_bytes(),
            to_provider,
            "127.0.0.1:0".parse().unwrap(),
        );

        alice
            .chunked(input, chunk_size, now)
            .into_iter()
            .flat_map(|chunk| alice.encrypt(Some(chunk), now))
            .map(|payload| LpFrame::decode(&payload.data.data).unwrap())
            .collect()
    }

    /// The size of a sphinx packet Alice sends forward.
    fn forward_packet_size(&self) -> usize {
        self.alice_frames(LpMessage::Plain(Vec::new()), Instant::now())[0]
            .content
            .len()
    }

    /// Alice's message the whole way to the provider: what its inbound hands on.
    fn deliver(
        &self,
        provider: &mut TestProvider,
        message: LpMessage,
        now: Instant,
    ) -> Option<LpReceivedMessage> {
        let mut delivered = None;
        for frame in self.alice_frames(message, now) {
            let packet = self.forward(frame, &self.provider_address);
            if let Some(received) = provider.inbound.unwrap(packet, now).unwrap() {
                assert!(
                    delivered.replace(received).is_none(),
                    "one message completed twice"
                );
            }
        }

        delivered
    }

    /// What the gateway does with a frame it is handed: read where the sphinx packet goes, peel its
    /// own layer, and pass on what is left.
    ///
    /// Returns the packet as it would reach `to`, who is the final hop.
    fn forward(&self, frame: LpFrame, to: &Recipient) -> Vec<u8> {
        assert_eq!(
            LpFrameKind::ForwardSphinxPacket,
            frame.kind(),
            "the frame was something the gateway would not forward"
        );

        let attributes = ForwardSphinxFrameAttributes::try_from(frame.header.frame_attributes)
            .expect("the frame did not carry forwarding attributes");
        assert_eq!(
            self.gateway_id, attributes.next_hop,
            "the frame named a first hop that is not the gateway"
        );

        let packet = SphinxPacket::from_bytes(&frame.content).unwrap();

        match packet
            .process(self.gateway_keys.private_key().as_ref())
            .unwrap()
            .data
        {
            ProcessedPacketData::ForwardHop {
                next_hop_packet,
                next_hop_address,
                ..
            } => {
                assert_eq!(
                    NymNodeRoutingAddress::try_from(next_hop_address).unwrap(),
                    NymNodeRoutingAddress::Client(*to.client_address()),
                    "the gateway's next hop was not who the packet was for"
                );
                next_hop_packet.to_bytes()
            }
            ProcessedPacketData::FinalHop { .. } => {
                panic!("the packet ended at the gateway, before reaching its final hop")
            }
        }
    }
}

/// A provider's two directions as its start-up builds them, with the ends its own loop and its
/// node hold.
struct TestProvider {
    inbound: SpInboundPipeline,
    outbound: SpOutbound<OsRng>,

    /// The provider loop's end: what it wants sent.
    replies: tokio::sync::mpsc::Sender<ServiceProviderReply>,

    /// The node's end: the frames the provider hands it.
    frames: ProviderOutputReceiver,
}

impl TestProvider {
    /// The provider answers `to` with `data`.
    fn reply(&self, to: AnonymousSenderTag, data: &[u8]) {
        self.replies
            .try_send(ServiceProviderReply {
                data: data.to_vec(),
                to,
            })
            .unwrap();
    }

    /// One tick of the outbound direction, and the frames it handed the node.
    fn tick(&mut self, now: Instant) -> Vec<LpFrame> {
        assert!(self.outbound.tick(now), "the outbound direction stopped");
        std::iter::from_fn(|| self.frames.try_recv().ok()).collect()
    }
}

/// Alice as a client runs: the supply her tick keeps, the pipeline her workers build batches with,
/// and her inbound, the last two sharing her recovery entries.
struct TestAlice {
    supply: ReplySurbSupply,
    outbound: LpOutboundPipeline<OsRng>,
    inbound: LpInboundPipeline,
}

impl TestAlice {
    /// The batches her supply orders at `now`, built as her workers build them and sent the whole
    /// way to the provider, which files them and hands nothing on; how many there were.
    fn send_batches(
        &mut self,
        network: &TestNetwork,
        provider: &mut TestProvider,
        now: Instant,
    ) -> usize {
        let orders = self.supply.issue_batches(now);
        let ordered = orders.len();
        for order in orders {
            let message = LpMessage::SurbBatch {
                sender_tag: order.conversation.sender_tag(),
                batch: self.outbound.build_surb_batch(&order).unwrap(),
            };
            assert!(
                network.deliver(provider, message, now).is_none(),
                "the provider was handed a batch"
            );
        }
        ordered
    }

    /// Frames the provider handed its node, the whole way to Alice: the data of what her inbound
    /// hands on.
    fn receive(
        &mut self,
        network: &TestNetwork,
        frames: Vec<LpFrame>,
        now: Instant,
    ) -> Vec<Vec<u8>> {
        frames
            .into_iter()
            .filter_map(|frame| {
                let attributes =
                    ForwardSphinxFrameAttributes::try_from(frame.header.frame_attributes).unwrap();
                let packet = network.forward(frame, &network.alice_address);
                self.inbound.process_unwrapped(
                    TimedPayload::new(now, packet),
                    ClientMessage::Sphinx(SphinxFrameAttributes {
                        key_rotation: attributes.key_rotation,
                    }),
                )
            })
            .map(|message| message.data)
            .collect()
    }
}

/// A request that fits in one packet, from a client's pipeline to the provider's.
#[test]
fn a_small_request_reaches_the_provider() {
    let network = TestNetwork::new();
    let mut provider = network.provider();
    let request = b"a request, to a provider".to_vec();

    let received = network.deliver(
        &mut provider,
        LpMessage::Plain(request.clone()),
        Instant::now(),
    );
    assert_eq!(Some(request), received.map(|message| message.data));
}

/// One that does not fit, so it is split into several packets and has to be put back together.
///
/// This is the assertion that message-level reassembly survived dropping the client's delivery
/// machinery: the pipeline holds the fragments itself and completes on the last one.
#[test]
fn a_fragmented_request_is_reassembled() {
    let network = TestNetwork::new();
    let mut provider = network.provider();
    let request = vec![0xab; 10 * 1024];

    let received = network.deliver(
        &mut provider,
        LpMessage::Plain(request.clone()),
        Instant::now(),
    );
    assert_eq!(Some(request), received.map(|message| message.data));
}

/// Alice's request reaches the provider with her sender tag, and the provider's answer to that tag
/// leaves on its tick through one of the SURBs she sent, in a packet the size of her own.
#[test]
fn a_reply_to_a_request_leaves_through_a_surb_held_for_its_tag() {
    let network = TestNetwork::new();
    let mut provider = network.provider();
    let now = Instant::now();
    let mut alice = network.alice(now);

    // the idle tick tells the store the epoch, without which it files nothing
    assert!(provider.tick(now).is_empty());

    let sender_tag = alice.supply.record_data_sent(network.provider_address, now);
    let request = LpMessage::Conversation {
        sender_tag,
        data: b"a request".to_vec(),
    };
    let received = network
        .deliver(&mut provider, request, now)
        .expect("the request did not complete");
    assert_eq!(
        Some(sender_tag),
        received.sender_tag,
        "the request reached the provider without its sender tag"
    );
    alice.send_batches(&network, &mut provider, now);

    provider.reply(sender_tag, b"a reply");
    let frames = provider.tick(now);
    assert_eq!(
        1,
        frames.len(),
        "a short reply left as other than one packet"
    );
    assert_eq!(
        network.forward_packet_size(),
        frames[0].content.len(),
        "a reply packet is not the size of a forward packet"
    );
    assert_eq!(
        vec![b"a reply".to_vec()],
        alice.receive(&network, frames, now)
    );
}

/// A reply to a tag the provider holds no SURB for waits, and the first idle tick after Alice's
/// batches arrive sends it.
#[test]
fn a_reply_waits_for_a_surb_and_leaves_on_an_idle_tick_once_a_batch_arrives() {
    let network = TestNetwork::new();
    let mut provider = network.provider();
    let now = Instant::now();
    let mut alice = network.alice(now);

    // her supply starts the conversation; the provider need not have seen her request
    let sender_tag = alice.supply.record_data_sent(network.provider_address, now);
    provider.reply(sender_tag, b"a reply");
    assert!(
        provider.tick(now).is_empty(),
        "a reply left with no SURB to take"
    );

    alice.send_batches(&network, &mut provider, now);

    let later = now + PIPELINE_TICKING_DURATION;
    let frames = provider.tick(later);
    assert_eq!(
        vec![b"a reply".to_vec()],
        alice.receive(&network, frames, later)
    );
}

/// A reply far longer than Alice's opener reaches her whole: the provider sends what her SURBs
/// carry and holds the rest, the status each reply packet carries brings her replacement batches,
/// and each provider tick after they arrive sends more of the reply.
#[test]
fn a_reply_longer_than_the_opener_reaches_alice_through_the_replacements_her_statuses_bring() {
    let network = TestNetwork::new();
    let mut provider = network.provider();
    let mut now = Instant::now();
    let mut alice = network.alice(now);

    // the idle tick tells the store the epoch, without which it files nothing
    assert!(provider.tick(now).is_empty());

    // Alice opens the conversation: her request with her tag, then the opener's batches
    let request = LpMessage::Conversation {
        sender_tag: alice.supply.record_data_sent(network.provider_address, now),
        data: b"a request".to_vec(),
    };
    let received = network
        .deliver(&mut provider, request, now)
        .expect("the request did not complete");
    alice.send_batches(&network, &mut provider, now);

    // 43 packets, against the opener's 18 SURBs
    let reply = vec![0xcd; 100 * 1024];
    provider.reply(received.sender_tag.unwrap(), &reply);
    let mut read = alice.receive(&network, provider.tick(now), now);
    assert!(read.is_empty(), "the opener alone carried the whole reply");

    // a round: Alice's tick sends the batches her supply orders, then the provider's tick sends
    // what the SURBs filed since carry
    while read.is_empty() {
        now += PIPELINE_TICKING_DURATION;
        let batches = alice.send_batches(&network, &mut provider, now);
        let frames = provider.tick(now);
        assert!(
            batches > 0 || !frames.is_empty(),
            "the conversation stalled before the reply was complete"
        );
        read = alice.receive(&network, frames, now);
    }
    assert_eq!(vec![reply], read);
}
