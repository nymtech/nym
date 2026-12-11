// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! A client's pipeline at one end, the provider's pair in the middle, the client's keys at the
//! other: requests reach the provider, and its replies leave through the client's reply SURBs.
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

use std::sync::{Arc, Mutex};
use std::time::Instant;

use nym_client_core::client::lp::data::handler::pipeline::chunking;
use nym_client_core::client::lp::data::handler::pipeline::outbound::{
    LpDestination, LpOutboundOptions, LpOutboundPipeline,
};
use nym_client_core::client::lp::data::handler::pipeline::routing_security::SphinxPacketKind;
use nym_client_core::client::lp::data::shared::LpGatewaySessions;
use nym_client_core::client::lp::message::{LpMessage, LpReceivedMessage};
use nym_client_core::client::lp::reply_surbs::recovery::SharedReplySurbRecoveryStore;
use nym_client_core::client::lp::reply_surbs::{ReplySurbStatus, SurbBatch};
use nym_client_core::client::topology_control::LpTopologyAccessor;
use nym_client_core::config::DebugConfig;
use nym_crypto::asymmetric::{ed25519, x25519};
use nym_crypto::rng::{os_rng, OsRng};
use nym_lp::peer::LpRemotePeer;
use nym_lp_data::clients::traits::{
    Chunking, ClientUnwrappingPipeline, ClientWrappingPipeline, RoutingSecurity,
};
use nym_lp_data::packet::frame::{ForwardSphinxFrameAttributes, LpFrameKind};
use nym_lp_data::packet::LpFrame;
use nym_lp_data::PipelinePayload;
use nym_sphinx::addressing::clients::Recipient;
use nym_sphinx::addressing::nodes::NymNodeRoutingAddress;
use nym_sphinx::anonymous_replies::requests::AnonymousSenderTag;
use nym_sphinx::chunking::reconstruction::MessageReconstructor;
use nym_sphinx::preparer::FragmentPreparer;
use nym_sphinx::{ProcessedPacketData, SphinxPacket, SurbReplyRecovery};
use nym_test_utils::helpers::deterministic_rng;
use nym_topology::lp::{LpRoutingNode, LpTopology};
use nym_topology::{CachedEpochRewardedSet, NodeId, NymTopologyMetadata, SupportedRoles};
use time::OffsetDateTime;

use super::SpInboundPipeline;
use crate::embedded::{provider_output_channel, ProviderOutputReceiver};
use crate::lp::build_pipelines;
use crate::lp::constants::{PIPELINE_TICKING_DURATION, PROVIDER_CHANNEL_BUFFER};
use crate::lp::handler::outbound::{ServiceProviderReply, SpOutbound};

/// The epoch and key rotation the test network's topology shows.
const EPOCH: u32 = 1;
const KEY_ROTATION: u32 = 0;

/// The SURBs in one of Alice's batches.
const BATCH_SIZE: usize = 6;

/// A batch as Alice sends it, and what she keeps to recover the replies sent with its SURBs.
struct AliceBatch {
    batch: SurbBatch,
    recoveries: Vec<SurbReplyRecovery>,
}

/// The gateway both ends sit behind, the provider, and Alice, a client talking to it.
struct TestNetwork {
    gateway_id: NodeId,
    gateway_keys: x25519::KeyPair,

    /// The provider's address, and the key its inbound half peels with.
    provider_address: Recipient,
    provider_keys: Arc<x25519::KeyPair>,

    /// Alice's address, the key she peels replies with, and the sender tag she talks to the
    /// provider under.
    alice_address: Recipient,
    alice_keys: x25519::KeyPair,
    alice_tag: AnonymousSenderTag,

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
        let alice_keys = x25519::KeyPair::new(&mut rng);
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
            alice_tag: AnonymousSenderTag::new_random(&mut rng),
            topology_accessor,
        }
    }

    /// The provider's two directions, built as its start-up builds them.
    fn provider(&self) -> TestProvider {
        let (inbound, outbound) =
            build_pipelines(self.provider_keys.clone(), self.topology_accessor.clone());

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

        // nothing here encrypts for a gateway or recovers a reply through her pipelines, so Alice
        // holds no session and her recovery store stays empty
        LpOutboundPipeline::new(
            os_rng(),
            debug_config,
            self.topology_accessor.clone(),
            LpGatewaySessions::default(),
            SharedReplySurbRecoveryStore::default(),
            self.alice_address,
        )
    }

    /// A batch of SURBs that end at Alice, built as she builds them.
    fn alice_batch(&self) -> AliceBatch {
        let mut alice = self.alice_outbound();
        let topology = self.topology_accessor.current_route_provider().unwrap();
        let (surbs, recoveries) = (0..BATCH_SIZE)
            .map(|_| {
                let prepared = alice
                    .generate_reply_surb_for_lp(&topology, &self.alice_address)
                    .unwrap();
                (prepared.surb, prepared.recovery)
            })
            .unzip();

        AliceBatch {
            batch: SurbBatch {
                epoch_id: EPOCH,
                key_rotation_id: KEY_ROTATION,
                batch_number: 0,
                surbs,
            },
            recoveries,
        }
    }

    /// Alice's message as her pipeline wraps it for the provider, short of the two wire stages
    /// that encrypt for her gateway and split for the MTU: one frame per sphinx packet, as her
    /// gateway reads it.
    fn alice_frames(&self, message: LpMessage, now: Instant) -> Vec<LpFrame> {
        let mut alice = self.alice_outbound();
        let to_provider = LpOutboundOptions {
            destination: LpDestination::Recipient(self.provider_address),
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

    /// Alice's batch the whole way to the provider, which files it and hands nothing on.
    fn send_batch(&self, provider: &mut TestProvider, batch: SurbBatch, now: Instant) {
        let message = LpMessage::SurbBatch {
            sender_tag: self.alice_tag,
            batch,
        };
        assert!(
            self.deliver(provider, message, now).is_none(),
            "the provider was handed a batch"
        );
    }

    /// What Alice reads of the reply `frames` carry, each packet recovered with whichever of
    /// `recoveries` its identifier names.
    fn read_reply(&self, frames: Vec<LpFrame>, recoveries: &[SurbReplyRecovery]) -> Vec<u8> {
        let reconstructor = Mutex::new(MessageReconstructor::new());
        let mut completed = None;
        for frame in frames {
            let plaintext = self.recover_reply(frame, recoveries);
            // the status the provider wrote when it took the SURB, then the chunk
            let chunk = &plaintext[ReplySurbStatus::SIZE..];
            if let Some(message) = chunking::reassemble(&reconstructor, chunk).unwrap() {
                assert!(
                    completed.replace(message).is_none(),
                    "one reply completed twice"
                );
            }
        }

        let message = completed.expect("the reply did not complete");
        let LpMessage::Plain(data) = LpMessage::try_from_bytes(message).unwrap() else {
            panic!("a reply was not plain data");
        };
        data
    }

    /// One reply packet the whole way to Alice, recovered: the status, then the chunk.
    fn recover_reply(&self, frame: LpFrame, recoveries: &[SurbReplyRecovery]) -> Vec<u8> {
        let arriving = self.forward(frame, &self.alice_address);
        let processed = SphinxPacket::from_bytes(&arriving)
            .unwrap()
            .process(self.alice_keys.private_key().as_ref())
            .unwrap();
        let ProcessedPacketData::FinalHop {
            identifier,
            payload,
            ..
        } = processed.data
        else {
            panic!("the reply did not end at Alice");
        };

        let recovery = recoveries
            .iter()
            .find(|recovery| recovery.identifier() == &identifier)
            .expect("the reply named a SURB that was not in Alice's batch");
        recovery.recover_plaintext(payload).unwrap()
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

    // the idle tick tells the store the epoch, without which it files nothing
    assert!(provider.tick(now).is_empty());

    let request = LpMessage::Conversation {
        sender_tag: network.alice_tag,
        data: b"a request".to_vec(),
    };
    let received = network
        .deliver(&mut provider, request, now)
        .expect("the request did not complete");
    assert_eq!(
        Some(network.alice_tag),
        received.sender_tag,
        "the request reached the provider without its sender tag"
    );

    let alice_batch = network.alice_batch();
    network.send_batch(&mut provider, alice_batch.batch, now);

    provider.reply(network.alice_tag, b"a reply");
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
        b"a reply".to_vec(),
        network.read_reply(frames, &alice_batch.recoveries)
    );
}

/// A reply to a tag the provider holds no SURB for waits, and the first idle tick after Alice's
/// batch arrives sends it.
#[test]
fn a_reply_waits_for_a_surb_and_leaves_on_an_idle_tick_once_a_batch_arrives() {
    let network = TestNetwork::new();
    let mut provider = network.provider();
    let now = Instant::now();

    provider.reply(network.alice_tag, b"a reply");
    assert!(
        provider.tick(now).is_empty(),
        "a reply left with no SURB to take"
    );

    let alice_batch = network.alice_batch();
    network.send_batch(&mut provider, alice_batch.batch, now);

    let frames = provider.tick(now + PIPELINE_TICKING_DURATION);
    assert_eq!(
        b"a reply".to_vec(),
        network.read_reply(frames, &alice_batch.recoveries)
    );
}
