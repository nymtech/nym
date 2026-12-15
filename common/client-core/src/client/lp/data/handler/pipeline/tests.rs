// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! Bytes in one end of the client, the same bytes out of the other.
//!
//! Both pipelines meet here, and so do the two things that make the LP path its own: a payload that
//! is a bare `Fragment` with no ack and no wrapper, and a sphinx packet that spans more than one LP
//! frame. Neither is visible from either pipeline alone. The network between them is the handler's
//! [`TestNetwork`].
//!
//! Replies to a sender tag cross here too: the client plays both Alice, who builds the SURBs, and
//! Bob, who replies with them.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use nym_lp_data::clients::traits::{Chunking, ClientUnwrappingPipeline, ClientWrappingPipeline};
use nym_lp_data::packet::frame::{
    ForwardSphinxFrameAttributes, LpFrameKind, SphinxFrameAttributes,
};
use nym_lp_data::{PipelineInput, PipelinePayload, TimedPayload};
use nym_sphinx::chunking::reconstruction::MessageReconstructor;
use nym_sphinx::params::SphinxKeyRotation;
use nym_sphinx::preparer::{FragmentPreparer, prepare_reply_chunk_for_lp};

use super::LpOutboundOptions;
use super::chunking;
use super::outbound::LpDestination;
use super::routing_security::SphinxPacketKind;
use crate::client::lp::constants::REPLY_SURB_BYTE_CAP;
use crate::client::lp::data::handler::messages::ClientMessage;
use crate::client::lp::data::handler::test_network::{
    BATCH_KEY_ROTATION, KEY_ROTATION, TestNetwork,
};
use crate::client::lp::message::LpMessage;
use crate::client::lp::reply_surbs::ReplySurbStatus;
use crate::client::lp::reply_surbs::configs::ReplySurbConfigs;
use crate::client::lp::reply_surbs::test_helpers::{
    BATCH_SIZE, KNOWN_EPOCH, batch, supply_without_pushes, tag,
};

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
                    destination: LpDestination::Recipient(Box::new(network.recipient)),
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
    let frames = network.forwarded(packets, now);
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
    let message = vec![0xab; outbound.chunk_size(SphinxPacketKind::Forward)];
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
        destination: LpDestination::Recipient(Box::new(network.recipient)),
    };
    let chunk_size = outbound.chunk_size(SphinxPacketKind::Forward);
    let capacity = outbound.single_chunk_capacity(chunk_size);
    let batch_size = LpMessage::max_surbs_in_one_chunk(capacity);

    let now = Instant::now();
    let mut chunks = |message: Vec<u8>| {
        let input = PipelinePayload::new(now, message, options.clone(), network.gateway_address);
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

/// A batch names the epoch and key rotation of the topology its SURBs were built against.
#[test]
fn a_built_batch_names_the_epoch_and_rotation_of_its_topology() {
    let network = TestNetwork::new();
    let mut alice = network.outbound();
    let now = Instant::now();

    let mut supply = supply_without_pushes(now);
    supply.record_data_sent(network.recipient, now);
    let order = supply.issue_batches(now).remove(0);

    let batch = alice.build_surb_batch(&order).unwrap();
    assert_eq!(
        (KNOWN_EPOCH, KEY_ROTATION),
        (batch.epoch_id, batch.key_rotation_id)
    );
}

/// The values Alice's supply runs with at the standard MTU, computed as the client computes them
/// when it starts: the batch size follows from the frame budget, the rest from the batch size.
#[test]
fn the_supply_defaults_are_in_force_at_the_standard_mtu() {
    let network = TestNetwork::new();
    let outbound = network.outbound();

    let capacity = outbound.single_chunk_capacity(outbound.chunk_size(SphinxPacketKind::Forward));
    let configs = ReplySurbConfigs::new(
        LpMessage::max_surbs_in_one_chunk(capacity),
        REPLY_SURB_BYTE_CAP,
    );

    let supply = configs.supply;
    assert_eq!(6, supply.batch_size);
    assert_eq!(264, supply.ceiling);
    assert_eq!(264, supply.issue_rate_cap);
    assert_eq!(18, supply.opener);
    assert_eq!(66, supply.top_up_size);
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

    let reply_chunk_size = bob.chunk_size(SphinxPacketKind::Reply);
    let message = vec![0xcd; 2 * bob.single_chunk_capacity(reply_chunk_size)];
    let frames = network.replies(&mut bob, tag(1), message.clone(), now);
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

    let held = network.replies(&mut bob, tag(1), b"later".to_vec(), made);
    assert!(held.is_empty(), "a reply left with no SURB to take");

    let landed = made + Duration::from_secs(1);
    let alice = network.alice_batch(9);
    network
        .shared_state
        .reply_surb_store()
        .file_batch(tag(1), alice.batch, landed);

    let released = bob.process(None, landed).unwrap();
    let mut frames = network.forwarded(released, landed);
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

    let held = network.replies(&mut bob, tag(1), b"first".to_vec(), made);
    assert!(held.is_empty(), "a reply left with no SURB to take");

    let landed = made + Duration::from_secs(1);
    let alice = network.alice_batch(0);
    network
        .shared_state
        .reply_surb_store()
        .file_batch(tag(1), alice.batch, landed);

    let frames = network.replies(&mut bob, tag(1), b"second".to_vec(), landed);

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
        destination: LpDestination::Recipient(Box::new(network.recipient)),
    };
    let to_tag = LpOutboundOptions {
        destination: LpDestination::SenderTag(tag(1)),
    };

    let mut sphinx_packet_size = |options: LpOutboundOptions| {
        let chunk_size = bob.chunk_size(options.destination.sphinx_packet_kind());
        let full_chunk = vec![0; bob.single_chunk_capacity(chunk_size)];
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
        let frames = network.forwarded(packets, now);
        assert_eq!(1, frames.len(), "a full chunk made more than one packet");
        frames[0].content.len()
    };

    assert_eq!(sphinx_packet_size(to_recipient), sphinx_packet_size(to_tag));
}

/// What Alice sends Bob: her data comes out with her tag, and her batch is filed under it,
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
    let mut frames = network.replies(&mut bob, tag(1), b"hello alice".to_vec(), later);
    assert_eq!(1, frames.len(), "the reply took no SURB from the batch");

    // panics unless one of the batch's SURBs carried it
    network.recover_reply(frames.pop().unwrap(), &alice.recoveries);
}

/// Alice applies the status a reply packet carries as it arrives, before reassembly, so a reply
/// whose message never completes still tells her what Bob holds.
#[test]
fn a_replys_status_is_applied_though_its_message_never_completes() {
    let mut network = TestNetwork::new();
    let mut bob = network.replying_outbound();
    let now = Instant::now();

    // the tick tells Bob's store the epoch, without which it files nothing
    bob.process(None, now).unwrap();

    let mut supply = supply_without_pushes(now);
    let alices_tag = supply.record_data_sent(network.recipient, now);
    let opener = supply.issue_batches(now);
    network.send_batches(opener, now);
    assert!(
        supply.issue_batches(now).is_empty(),
        "the opener left her count short of her level"
    );

    // a reply of several packets, of which only the first arrives
    let reply_chunk_size = bob.chunk_size(SphinxPacketKind::Reply);
    let message = vec![0xcd; 2 * bob.single_chunk_capacity(reply_chunk_size)];
    let mut frames = network.replies(&mut bob, alices_tag, message, now);
    assert!(
        frames.len() > 1,
        "the point of this test is a reply that had to be split"
    );
    frames.truncate(1);
    assert!(network.receive(frames, now).is_empty());

    // once its SURB was taken Bob held less than his low threshold, so his status asked for more
    assert!(
        !supply.issue_batches(now).is_empty(),
        "the status of the packet that arrived was not applied"
    );
}

/// A reply is plain data: one that completes a message carrying a sender tag, or a batch, is
/// dropped, so that Bob can neither pose as another sender nor file SURBs into Alice's store
/// through the SURBs she gave him.
#[test]
fn a_reply_that_is_not_plain_data_is_dropped() {
    let mut network = TestNetwork::new();
    let mut bob = network.replying_outbound();
    let now = Instant::now();

    // the tick tells Bob's store the epoch, without which it files nothing
    bob.process(None, now).unwrap();

    let mut supply = supply_without_pushes(now);
    let alices_tag = supply.record_data_sent(network.recipient, now);
    let opener = supply.issue_batches(now);
    network.send_batches(opener, now);

    let posing_as_a_sender = LpMessage::Conversation {
        sender_tag: tag(9),
        data: b"answer me here".to_vec(),
    };
    let planting_surbs = LpMessage::SurbBatch {
        sender_tag: tag(9),
        batch: network.alice_batch(0).batch,
    };
    let to_alice = LpOutboundOptions {
        destination: LpDestination::SenderTag(alices_tag),
    };
    for message in [posing_as_a_sender, planting_surbs] {
        let packets = bob
            .process(
                Some(PipelineInput::new(
                    message.into_bytes(),
                    to_alice.clone(),
                    network.gateway_address,
                )),
                now,
            )
            .unwrap();
        let frames = network.forwarded(packets, now);
        assert!(!frames.is_empty(), "the reply took no SURB");
        assert!(
            network.receive(frames, now).is_empty(),
            "a reply that is not plain data was handed on"
        );
    }

    // nothing was filed under the tag the batch named: a reply to it finds no SURB and waits
    let later = now + Duration::from_millis(1);
    assert!(
        network
            .replies(&mut bob, tag(9), b"to the planted tag".to_vec(), later)
            .is_empty(),
        "the batch a reply carried was filed"
    );
}
