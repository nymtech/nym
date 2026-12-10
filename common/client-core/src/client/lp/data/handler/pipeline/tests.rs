// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! Bytes in one end of the client, the same bytes out of the other.
//!
//! Both pipelines meet here, and so do the two things that make the LP path its own: a payload that
//! is a bare `Fragment` with no ack and no wrapper, and a sphinx packet that spans more than one LP
//! frame. Neither is visible from either pipeline alone.
//!
//! What sits between them is the network a client cannot test: the gateway decrypting the LP layer
//! and forwarding, and each mix peeling one sphinx layer. Both are done here by hand, with keys this
//! test generated, which is what makes this an assertion about the *format* rather than about any
//! node's behaviour.
//!
//! Replies to a sender tag cross here too. One client plays both Alice, who builds the SURBs, and
//! Bob, who replies with them, so a reply comes back to keys the test holds. The client's outbound
//! handler is tested here as well, since it runs those replies through a pipeline of its own.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nym_client_core_config_types::DebugConfig;
use nym_crypto::asymmetric::{ed25519, x25519};
use nym_crypto::rng::{OsRng, os_rng};
use nym_kkt_ciphersuite::KEM;
use nym_lp::peer::LpRemotePeer;
use nym_lp::{LpTransportSession, SessionsMock};
use nym_lp_data::clients::traits::{Chunking, ClientUnwrappingPipeline, ClientWrappingPipeline};
use nym_lp_data::fragmentation::fragment::Fragment as LpFragment;
use nym_lp_data::fragmentation::reconstruction::MessageReconstructor as LpFrameReconstructor;
use nym_lp_data::packet::frame::{
    ForwardSphinxFrameAttributes, LpFrameKind, SphinxFrameAttributes,
};
use nym_lp_data::packet::{EncryptedLpPacket, FRAMES_PER_SPHINX_PACKET, LpFrame};
use nym_lp_data::{AddressedTimedData, PipelineInput, PipelinePayload, TimedPayload};
use nym_lp_gateway_client::extract_forwarded_response;
use nym_mixnet_contract_common::EpochId;
use nym_sphinx::addressing::clients::Recipient;
use nym_sphinx::addressing::nodes::NymNodeRoutingAddress;
use nym_sphinx::anonymous_replies::requests::AnonymousSenderTag;
use nym_sphinx::chunking::reconstruction::MessageReconstructor;
use nym_sphinx::params::SphinxKeyRotation;
use nym_sphinx::preparer::{FragmentPreparer, PreparedLpReplySurb, prepare_reply_chunk_for_lp};
use nym_sphinx::{NodeAddressBytes, ProcessedPacketData, SphinxPacket, SurbReplyRecovery};
use nym_task::ShutdownTracker;
use nym_topology::lp::{LpRoutingNode, LpTopology};
use nym_topology::{CachedEpochRewardedSet, NodeId, NymTopologyMetadata, SupportedRoles};
use time::OffsetDateTime;

use super::chunking;
use super::outbound::LpDestination;
use super::routing_security::AnonymousReplyPreparer;
use super::{LpInboundPipeline, LpOutboundOptions, LpOutboundPipeline};
use crate::client::lp::data::handler::messages::ClientMessage;
use crate::client::lp::data::handler::outbound::ClientOutbound;
use crate::client::lp::data::input::LpOutboundMessage;
use crate::client::lp::data::shared::{LpGatewaySession, LpGatewaySessions, SharedLpDataState};
use crate::client::lp::message::{LpMessage, LpReceivedMessage};
use crate::client::lp::reply_surbs::test_helpers::{
    batch, holding_queue_config, shared_store, tag,
};
use crate::client::lp::reply_surbs::{ReplySurbStatus, SurbBatch};
use crate::client::topology_control::LpTopologyAccessor;

/// How many mix hops a packet takes, which is what `random_path_to_egress` builds.
const MIX_LAYERS: usize = 3;

/// The epoch and key rotation the test network's topology shows.
const EPOCH: EpochId = 1;
const KEY_ROTATION: u32 = 1;

/// The key rotation Alice's batches name: of the other parity than the topology's, so that a
/// reply's frame shows which of the two it was framed with.
const BATCH_KEY_ROTATION: u32 = KEY_ROTATION + 1;

/// The SURBs in one of Alice's batches.
const BATCH_SIZE: usize = 6;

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
struct AliceBatch {
    batch: SurbBatch,
    recoveries: Vec<SurbReplyRecovery>,
}

/// Everything the two pipelines need, plus the keys to play the network between them.
struct TestNetwork {
    /// Every node on the route - the mixes and the egress gateway - by the address a sphinx packet
    /// names them with.
    node_keys: HashMap<String, x25519::KeyPair>,

    /// The mixes by id, which is how the LP frame names the first of them.
    mix_addresses: HashMap<NodeId, String>,

    /// Where this client's packets go, and the gateway's half of the session they arrive on.
    gateway_address: SocketAddr,
    gateway_session: LpTransportSession,

    /// Who the message is for, and the key its last sphinx layer is peeled with.
    recipient: Recipient,
    recipient_keys: Arc<x25519::KeyPair>,

    topology_accessor: LpTopologyAccessor,
    shared_state: SharedLpDataState,
}

impl TestNetwork {
    fn new() -> Self {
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

        let nodes = mixes
            .iter()
            .chain(std::iter::once(&egress))
            .map(|node| node.routing.clone())
            .collect();

        let metadata = NymTopologyMetadata::new(KEY_ROTATION, EPOCH, OffsetDateTime::now_utc());

        let topology_accessor = LpTopologyAccessor::new();
        topology_accessor.manually_change_topology(LpTopology::new(metadata, rewarded_set, nodes));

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
            gateway_address,
            gateway_session: sessions.responder,
            recipient,
            recipient_keys,
            topology_accessor,
            shared_state: SharedLpDataState::new(gateway_sessions, shared_store()),
        }
    }

    fn outbound(&self) -> LpOutboundPipeline<OsRng> {
        LpOutboundPipeline::new(
            os_rng(),
            DebugConfig::default(),
            self.topology_accessor.clone(),
            self.shared_state.sessions().clone(),
        )
    }

    fn inbound(&self) -> LpInboundPipeline {
        LpInboundPipeline::new(self.shared_state.clone(), self.recipient_keys.clone())
    }

    /// The pipeline the client's outbound tick runs: it replies to sender tags through the store
    /// both directions share.
    fn replying_outbound(&self) -> LpOutboundPipeline<OsRng> {
        self.outbound()
            .with_anonymous_reply_preparer(self.anonymous_reply_preparer())
    }

    fn anonymous_reply_preparer(&self) -> AnonymousReplyPreparer {
        AnonymousReplyPreparer::new(
            self.shared_state.reply_surb_store().clone(),
            holding_queue_config(),
            self.topology_accessor.clone(),
        )
    }

    /// `data` as the client's outbound handler hands it to a pipeline, for `sender_tag`.
    fn reply(
        &self,
        sender_tag: AnonymousSenderTag,
        data: Vec<u8>,
    ) -> PipelineInput<LpOutboundOptions> {
        PipelineInput::new(
            LpMessage::Plain(data).into_bytes(),
            LpOutboundOptions {
                destination: LpDestination::SenderTag(sender_tag),
            },
            self.gateway_address,
        )
    }

    /// A batch of SURBs that end at this network's client, built as Alice builds them.
    fn alice_batch(&self, batch_number: u32) -> AliceBatch {
        let mut outbound = self.outbound();
        let topology = self.topology_accessor.current_route_provider().unwrap();
        let (surbs, recoveries) = (0..BATCH_SIZE)
            .map(|_| {
                let prepared: PreparedLpReplySurb = outbound
                    .generate_reply_surb_for_lp(&topology, &self.recipient)
                    .unwrap();
                (prepared.surb, prepared.recovery)
            })
            .unzip();

        AliceBatch {
            batch: SurbBatch {
                epoch_id: EPOCH,
                key_rotation_id: BATCH_KEY_ROTATION,
                batch_number,
                surbs,
            },
            recoveries,
        }
    }

    /// A message from Alice the whole way to this network's client: what its inbound hands on.
    fn deliver(&mut self, message: LpMessage, now: Instant) -> Vec<LpReceivedMessage> {
        let to_client = LpOutboundOptions {
            destination: LpDestination::Recipient(self.recipient),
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

        let mut inbound = self.inbound();
        rebuild_frames(self.gateway_unwrap(packets), now)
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
    /// `recoveries` its identifier names: the status, then the chunk.
    fn recover_reply(&self, frame: LpFrame, recoveries: &[SurbReplyRecovery]) -> Vec<u8> {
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
        recovery.recover_plaintext(payload).unwrap()
    }

    /// What the entry gateway does: decrypt the LP layer and read the frame inside.
    fn gateway_unwrap(
        &mut self,
        packets: Vec<AddressedTimedData<EncryptedLpPacket>>,
    ) -> Vec<LpFrame> {
        packets
            .into_iter()
            .map(|packet| {
                assert_eq!(
                    self.gateway_address, packet.dst,
                    "a packet went somewhere other than our own gateway"
                );

                extract_forwarded_response(packet.data.data, &mut self.gateway_session).unwrap()
            })
            .collect()
    }

    /// What each node on the route does: peel its own layer and pass the packet on.
    ///
    /// Returns the packet as it would reach the recipient, after the mix layers and then the
    /// recipient's egress gateway - the hop that can actually reach them.
    fn route_to_recipient(&self, first_hop: NodeId, sphinx_bytes: &[u8]) -> Vec<u8> {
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

/// Reassemble the LP frames a sphinx packet was split across.
///
/// A sphinx packet does not fit in one frame, so this is the counterpart of the outbound side's
/// fragmentation - the gateway would do the same before forwarding.
fn rebuild_frames(frames: Vec<LpFrame>, now: Instant) -> Vec<LpFrame> {
    let reconstructor = LpFrameReconstructor::default();
    let mut rebuilt = Vec::new();

    for frame in frames {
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

#[test]
fn a_message_survives_the_whole_client_path() {
    let mut network = TestNetwork::new();
    let mut outbound = network.outbound();
    let mut inbound = network.inbound();

    let original = vec![0xab; 10 * 1024];
    let now = Instant::now();

    // the client wraps it, as the plain message its outbound handler hands the pipeline
    let packets = outbound
        .process(
            Some(PipelineInput::new(
                LpMessage::Plain(original.clone()).into_bytes(),
                LpOutboundOptions {
                    destination: LpDestination::Recipient(network.recipient),
                },
                network.gateway_address,
            )),
            now,
        )
        .unwrap();
    assert!(
        !packets.is_empty(),
        "a message this size produced no packets at all"
    );

    // its gateway decrypts and reassembles what it was asked to forward
    let frames = network.gateway_unwrap(packets);
    let frames = rebuild_frames(frames, now);
    assert!(
        frames.len() > 1,
        "the point of this test is a message that had to be split across packets"
    );

    // ... the mixes carry each packet to the recipient, who unwraps it
    let mut recovered = None;
    for frame in frames {
        assert_eq!(
            LpFrameKind::ForwardSphinxPacket,
            frame.kind(),
            "the gateway was asked to do something other than forward"
        );

        let attributes = ForwardSphinxFrameAttributes::try_from(frame.header.frame_attributes)
            .expect("the forwarding attributes did not parse back");

        let arriving = network.route_to_recipient(attributes.next_hop, &frame.content);

        let out = inbound.process_unwrapped(
            TimedPayload::new(now, arriving),
            ClientMessage::Sphinx(SphinxFrameAttributes {
                key_rotation: attributes.key_rotation,
            }),
        );

        if out.is_some() {
            assert!(
                recovered.is_none(),
                "more than one packet completed the message"
            );
            recovered = out;
        }
    }

    assert_eq!(Some(original), recovered.map(|message| message.data));
}

#[test]
fn a_reply_through_a_surb_reaches_its_creator_and_is_recovered() {
    let network = TestNetwork::new();
    let mut outbound = network.outbound();
    let topology = network.topology_accessor.current_route_provider().unwrap();

    // Alice builds a SURB to herself, and Bob replies with it: his status and a full chunk
    let prepared = outbound
        .generate_reply_surb_for_lp(&topology, &network.recipient)
        .unwrap();
    let to_recipient = LpOutboundOptions {
        destination: LpDestination::Recipient(network.recipient),
    };
    let message = vec![0xab; outbound.chunk_size(&to_recipient)];
    let frame =
        prepare_reply_chunk_for_lp(prepared.surb, topology.current_key_rotation(), &message)
            .unwrap();

    assert_eq!(
        LpFrameKind::ForwardSphinxPacket,
        frame.kind(),
        "the gateway was asked to do something other than forward"
    );

    // the mixes and her gateway carry it to her, and she recovers it with what she kept
    assert_eq!(message, network.recover_reply(frame, &[prepared.recovery]));
}

#[test]
fn a_batch_of_the_reported_size_is_one_chunk_and_one_surb_more_makes_two() {
    let network = TestNetwork::new();
    let mut outbound = network.outbound();
    let options = LpOutboundOptions {
        destination: LpDestination::Recipient(network.recipient),
    };
    let chunk_size = outbound.chunk_size(&options);
    let capacity = outbound.single_chunk_capacity(chunk_size);
    let batch_size = LpMessage::max_surbs_in_one_chunk(capacity);

    let now = Instant::now();
    let mut chunks = |message: Vec<u8>| {
        let input = PipelinePayload::new(now, message, options, network.gateway_address);
        outbound.chunked(input, chunk_size, now).len()
    };
    let batch_message = |surbs| {
        LpMessage::SurbBatch {
            sender_tag: tag(1),
            batch: batch(1, 0, surbs),
        }
        .into_bytes()
    };

    // the capacity the stage reports is exact
    assert_eq!(1, chunks(vec![0; capacity]));
    assert_eq!(2, chunks(vec![0; capacity + 1]));

    assert_eq!(1, chunks(batch_message(batch_size)));
    assert_eq!(2, chunks(batch_message(batch_size + 1)));
}

/// A reply that takes several packets takes a SURB for each, and each packet tells Alice what Bob
/// held once its own SURB was taken.
#[test]
fn a_reply_of_several_chunks_takes_a_surb_for_each_with_the_status_of_its_take() {
    let mut network = TestNetwork::new();
    let mut bob = network.replying_outbound();
    let now = Instant::now();

    // the tick tells the store the epoch, without which it files nothing
    assert!(bob.process(None, now).unwrap().is_empty());
    let alice = network.alice_batch(7);
    network
        .shared_state
        .reply_surb_store()
        .file_batch(tag(1), alice.batch, now);

    let to_alice = LpOutboundOptions {
        destination: LpDestination::SenderTag(tag(1)),
    };
    let message = vec![0xcd; 2 * bob.single_chunk_capacity(bob.chunk_size(&to_alice))];
    let packets = bob
        .process(Some(network.reply(tag(1), message.clone())), now)
        .unwrap();

    let frames = rebuild_frames(network.gateway_unwrap(packets), now);
    assert!(
        frames.len() > 1,
        "the point of this test is a reply that had to be split"
    );

    let reconstructor = Mutex::new(MessageReconstructor::new());
    let mut reassembled = None;
    for (taken, frame) in frames.into_iter().enumerate() {
        let attributes =
            ForwardSphinxFrameAttributes::try_from(frame.header.frame_attributes).unwrap();
        assert_eq!(
            SphinxKeyRotation::from(BATCH_KEY_ROTATION),
            attributes.key_rotation,
            "the reply was not framed with its batch's key rotation"
        );

        let plaintext = network.recover_reply(frame, &alice.recoveries);
        let status = ReplySurbStatus::try_from_bytes(&plaintext).unwrap();
        assert_eq!(BATCH_SIZE - 1 - taken, status.available as usize);
        assert_eq!(7, status.batch_number);

        if let Some(message) =
            chunking::reassemble(&reconstructor, &plaintext[ReplySurbStatus::SIZE..]).unwrap()
        {
            reassembled = Some(message);
        }
    }

    let reassembled = LpMessage::try_from_bytes(reassembled.unwrap()).unwrap();
    let LpMessage::Plain(data) = reassembled else {
        panic!("the reply did not come back as plain data");
    };
    assert_eq!(message, data);
}

/// A reply with no SURB to take waits, and leaves on the first tick with nothing new once a batch
/// has landed, telling Alice what Bob held when it left rather than when it was made.
#[test]
fn a_held_reply_leaves_on_an_idle_tick_with_the_status_of_its_release() {
    let mut network = TestNetwork::new();
    let mut bob = network.replying_outbound();
    let made = Instant::now();

    let held = bob
        .process(Some(network.reply(tag(1), b"later".to_vec())), made)
        .unwrap();
    assert!(held.is_empty(), "a reply left with no SURB to take");

    let landed = made + Duration::from_secs(1);
    let alice = network.alice_batch(9);
    network
        .shared_state
        .reply_surb_store()
        .file_batch(tag(1), alice.batch, landed);

    let released = bob.process(None, landed).unwrap();
    let mut frames = rebuild_frames(network.gateway_unwrap(released), landed);
    assert_eq!(
        1,
        frames.len(),
        "the held reply did not leave on the idle tick"
    );

    let plaintext = network.recover_reply(frames.pop().unwrap(), &alice.recoveries);
    let status = ReplySurbStatus::try_from_bytes(&plaintext).unwrap();
    assert_eq!(BATCH_SIZE - 1, status.available as usize);
    assert_eq!(9, status.batch_number);
}

/// A reply still waiting when the next one to its tag is made leaves on that tick, ahead of it: a
/// tick with something new releases what is held, as an idle one does.
#[test]
fn a_held_reply_leaves_ahead_of_the_next_reply_to_its_tag() {
    let mut network = TestNetwork::new();
    let mut bob = network.replying_outbound();
    let made = Instant::now();

    let held = bob
        .process(Some(network.reply(tag(1), b"first".to_vec())), made)
        .unwrap();
    assert!(held.is_empty(), "a reply left with no SURB to take");

    let landed = made + Duration::from_secs(1);
    let alice = network.alice_batch(0);
    network
        .shared_state
        .reply_surb_store()
        .file_batch(tag(1), alice.batch, landed);

    let packets = bob
        .process(Some(network.reply(tag(1), b"second".to_vec())), landed)
        .unwrap();
    let frames = rebuild_frames(network.gateway_unwrap(packets), landed);

    // what Bob held once each had taken its SURB, and the message each carried
    let reconstructor = Mutex::new(MessageReconstructor::new());
    let replies: Vec<_> = frames
        .into_iter()
        .map(|frame| {
            let plaintext = network.recover_reply(frame, &alice.recoveries);
            let status = ReplySurbStatus::try_from_bytes(&plaintext).unwrap();
            let message = chunking::reassemble(&reconstructor, &plaintext[ReplySurbStatus::SIZE..])
                .unwrap()
                .expect("a reply of one chunk did not come back whole");
            (status.available as usize, message)
        })
        .collect();

    assert_eq!(
        vec![
            (
                BATCH_SIZE - 1,
                LpMessage::Plain(b"first".to_vec()).into_bytes()
            ),
            (
                BATCH_SIZE - 2,
                LpMessage::Plain(b"second".to_vec()).into_bytes()
            ),
        ],
        replies,
        "the held reply did not leave first, on the tick the next one was made"
    );
}

/// Replies look like forward packets on the wire: a full chunk to a sender tag makes a sphinx
/// packet the size of the one a full chunk to a recipient makes.
#[test]
fn a_reply_packet_is_the_size_of_a_forward_packet() {
    let mut network = TestNetwork::new();
    let mut bob = network.replying_outbound();
    let now = Instant::now();

    bob.process(None, now).unwrap();
    let alice = network.alice_batch(0);
    network
        .shared_state
        .reply_surb_store()
        .file_batch(tag(1), alice.batch, now);

    let to_recipient = LpOutboundOptions {
        destination: LpDestination::Recipient(network.recipient),
    };
    let to_tag = LpOutboundOptions {
        destination: LpDestination::SenderTag(tag(1)),
    };

    let mut sphinx_packet_size = |options: LpOutboundOptions| {
        let full_chunk = vec![0; bob.single_chunk_capacity(bob.chunk_size(&options))];
        let packets = bob
            .process(
                Some(PipelineInput::new(
                    full_chunk,
                    options,
                    network.gateway_address,
                )),
                now,
            )
            .unwrap();
        let frames = rebuild_frames(network.gateway_unwrap(packets), now);
        assert_eq!(1, frames.len(), "a full chunk made more than one packet");
        frames[0].content.len()
    };

    assert_eq!(sphinx_packet_size(to_recipient), sphinx_packet_size(to_tag));
}

/// What Alice sends Bob: her data comes out with her sender tag, and her batch is filed under it,
/// handing nothing on, so that Bob's next reply to her tag takes a SURB from it.
#[test]
fn alices_data_comes_with_her_tag_and_her_batch_feeds_the_replies_to_it() {
    let mut network = TestNetwork::new();
    let mut bob = network.replying_outbound();
    let now = Instant::now();

    // the tick tells the store the epoch, without which it files nothing
    bob.process(None, now).unwrap();

    let received = network.deliver(
        LpMessage::Conversation {
            sender_tag: tag(1),
            data: b"hello bob".to_vec(),
        },
        now,
    );
    assert_eq!(1, received.len());
    assert_eq!(b"hello bob".to_vec(), received[0].data);
    assert_eq!(Some(tag(1)), received[0].sender_tag);

    let alice = network.alice_batch(0);
    let received = network.deliver(
        LpMessage::SurbBatch {
            sender_tag: tag(1),
            batch: alice.batch,
        },
        now,
    );
    assert!(received.is_empty(), "a batch was handed on");

    let later = now + Duration::from_millis(1);
    let packets = bob
        .process(Some(network.reply(tag(1), b"hello alice".to_vec())), later)
        .unwrap();
    let mut frames = rebuild_frames(network.gateway_unwrap(packets), later);
    assert_eq!(1, frames.len(), "the reply took no SURB from the batch");

    // panics unless one of the batch's SURBs carried it
    network.recover_reply(frames.pop().unwrap(), &alice.recoveries);
}

/// The client's outbound handler sends a reply to a sender tag through the pipeline its tick runs,
/// on the tick it is handed over; one that found no SURB leaves on a later tick with nothing new.
#[tokio::test]
async fn the_client_replies_on_its_tick_and_sends_a_held_reply_on_a_later_idle_one() {
    let network = TestNetwork::new();
    let (input_tx, input_rx) = tokio::sync::mpsc::channel(8);
    let (output_tx, mut output_rx) = tokio::sync::mpsc::channel(16);
    let mut outbound = ClientOutbound::new(
        network.replying_outbound(),
        input_rx,
        output_tx,
        network.shared_state.clone(),
        network.recipient.gateway(),
        1,
        &ShutdownTracker::default(),
    );
    let mut sent = || std::iter::from_fn(|| output_rx.try_recv().ok()).count();

    let to_alice = LpOutboundOptions {
        destination: LpDestination::SenderTag(tag(1)),
    };
    let start = Instant::now();

    // nothing is held for her tag yet, so the reply waits in the tick's pipeline
    input_tx
        .try_send(LpOutboundMessage::new(b"first".to_vec(), to_alice))
        .unwrap();
    outbound.tick(start);
    assert_eq!(0, sent());

    let alice = network.alice_batch(0);
    network
        .shared_state
        .reply_surb_store()
        .file_batch(tag(1), alice.batch, start);

    // a tick with nothing new sends it
    outbound.tick(start + Duration::from_millis(1));
    assert_eq!(FRAMES_PER_SPHINX_PACKET, sent());

    // and one handed over once SURBs are held leaves on the same tick
    input_tx
        .try_send(LpOutboundMessage::new(b"second".to_vec(), to_alice))
        .unwrap();
    outbound.tick(start + Duration::from_millis(2));
    assert_eq!(FRAMES_PER_SPHINX_PACKET, sent());
}
