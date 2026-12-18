// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! Bytes in one end of the client, the same bytes out of the other.
//!
//! Both pipelines meet here, and so do the two things that make the LP path its own: a payload that
//! is a payload frame with no ack and no wrapper, and a sphinx packet that spans more than one LP
//! frame. Neither is visible from either pipeline alone. The network between them is the handler's
//! [`TestNetwork`].
//!
//! Replies to a sender tag cross here too: the client plays both Alice, who builds the SURBs, and
//! Bob, who replies with them.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use nym_crypto::rng::OsRng;
use nym_lp_data::clients::traits::{ClientUnwrappingPipeline, ClientWrappingPipeline};
use nym_lp_data::common::traits::FramingUnwrap;
use nym_lp_data::packet::frame::{
    ForwardSphinxFrameAttributes, LpFrameKind, SphinxFrameAttributes,
};
use nym_lp_data::packet::{FRAMES_PER_SPHINX_PACKET, LpFrame};
use nym_lp_data::{PipelineInput, TimedData, TimedPayload};
use nym_sphinx::chunking::reconstruction::MessageReconstructor;
use nym_sphinx::params::SphinxKeyRotation;
use nym_sphinx::preparer::lp::prepare_reply_chunk_for_lp;

use super::LpOutboundPipeline;
use crate::client::lp::constants::REPLY_SURB_BYTE_CAP;
use crate::client::lp::data::handler::messages::ClientMessage;
use crate::client::lp::data::handler::test_network::{BATCH_KEY_ROTATION, TestNetwork};
use crate::client::lp::message::LpMessage;
use crate::client::lp::payload_frame::PayloadFrame;
use crate::client::lp::reply_surbs::configs::ReplySurbConfigs;
use crate::client::lp::reply_surbs::test_helpers::{BATCH_SIZE, batch, supply_without_pushes, tag};
use crate::client::lp::reply_surbs::{ReplySurbStatus, SurbBatch};
use crate::client::lp::stages::chunking;
use crate::client::lp::stages::payload_framing::{LpDestination, LpOutboundOptions};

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

/// A full reply frame built on a SURB crosses the mixes and the egress gateway to the client that
/// built the SURB, which recovers it with what it kept.
#[test]
fn a_reply_through_a_surb_reaches_its_creator_and_is_recovered() {
    let network = TestNetwork::new();
    let topology = network.topology_accessor.current_route_provider().unwrap();

    // Alice builds a SURB to herself, and Bob replies with it: his status and a full chunk
    let prepared = TestNetwork::preparer()
        .generate_reply_surb_for_lp(&topology, &network.recipient)
        .unwrap();
    let status = ReplySurbStatus {
        available: 5,
        wanted: 66,
        batch_number: 7,
    };
    let data = vec![0xab; LpOutboundPipeline::<OsRng>::payload_content_size()];
    let reply = PayloadFrame::ReplyData {
        status,
        data: data.clone(),
    }
    .into_bytes();
    let frame = prepare_reply_chunk_for_lp(
        prepared.surb,
        topology.current_key_rotation(),
        &reply,
        TestNetwork::plaintext_size(),
    )
    .unwrap();

    assert_eq!(
        LpFrameKind::ForwardSphinxPacket,
        frame.kind(),
        "the gateway was asked to do something other than forward"
    );

    // the mixes and her gateway carry it to her, and she recovers it with what she kept
    assert_eq!(
        (status, data),
        network.recover_reply(frame, &[prepared.recovery])
    );
}

/// A batch of the size the defaults take from the client's content size fills one packet's frame,
/// and one SURB more does not fit.
#[test]
fn a_default_batch_fits_one_packet_and_one_more_surb_does_not() {
    let batch_size = SurbBatch::max_surbs(LpOutboundPipeline::<OsRng>::payload_content_size());
    let framed_size = |surbs| {
        PayloadFrame::SurbBatch {
            sender_tag: tag(1),
            batch: batch(1, 0, surbs),
        }
        .into_bytes()
        .len()
    };

    assert!(framed_size(batch_size) <= TestNetwork::plaintext_size());
    assert!(framed_size(batch_size + 1) > TestNetwork::plaintext_size());
}

/// The values Alice's supply runs with at the standard MTU, computed as the client computes them
/// when it starts: the batch size follows from the content size, the rest from the batch size.
#[test]
fn the_supply_defaults_are_in_force_at_the_standard_mtu() {
    let configs = ReplySurbConfigs::new(
        SurbBatch::max_surbs(LpOutboundPipeline::<OsRng>::payload_content_size()),
        REPLY_SURB_BYTE_CAP,
    );

    let supply = configs.supply;
    assert_eq!(6, supply.batch_size);
    assert_eq!(264, supply.ceiling);
    assert_eq!(264, supply.issue_rate_cap);
    assert_eq!(18, supply.opener);
    assert_eq!(66, supply.top_up_size);
}

/// A reply that takes several packets takes a SURB for each, each framed with the key rotation its
/// batch named, and each packet's frame tells Alice what Bob held once its own SURB was taken.
#[test]
fn a_reply_of_several_chunks_takes_a_surb_for_each_with_the_status_of_its_take() {
    let mut network = TestNetwork::new();
    let mut bob = network.outbound();
    let now = Instant::now();

    let alice = network.alice_batch(7);
    network
        .shared_state
        .reply_surb_controller()
        .file_batch(tag(1), alice.batch, now);

    let message = vec![0xcd; 2 * chunk_capacity()];
    let frames = network.replies(&mut bob, tag(1), message.clone(), now);
    assert!(
        frames.len() > 1,
        "the point of this test is a reply that had to be split"
    );

    let reconstructor = Mutex::new(MessageReconstructor::new());
    let mut reassembled = None;
    for (taken, frame) in frames.into_iter().enumerate() {
        // the topology shows another rotation than the batch's
        let attributes =
            ForwardSphinxFrameAttributes::try_from(frame.header.frame_attributes).unwrap();
        assert_eq!(
            SphinxKeyRotation::from(BATCH_KEY_ROTATION),
            attributes.key_rotation,
            "the reply was not framed with its batch's key rotation"
        );

        let (status, chunk) = network.recover_reply(frame, &alice.recoveries);
        assert_eq!(BATCH_SIZE - 1 - taken, status.available as usize);
        assert_eq!(7, status.batch_number);

        if let Some(message) = chunking::reassemble(&reconstructor, &chunk).unwrap() {
            reassembled = Some(message);
        }
    }

    let reassembled = LpMessage::try_from_bytes(reassembled.unwrap()).unwrap();
    let LpMessage::Plain(data) = reassembled else {
        panic!("the reply did not come back as plain data");
    };
    assert_eq!(message, data);
}

/// A reply with no SURB to take waits, and leaves through every later stage on the first tick with
/// nothing new once a batch has landed, telling Alice what Bob held when it left rather than when
/// it was made.
#[test]
fn a_held_reply_leaves_on_an_idle_tick_with_the_status_of_its_release() {
    let mut network = TestNetwork::new();
    let mut bob = network.outbound();
    let made = Instant::now();

    let held = network.replies(&mut bob, tag(1), b"later".to_vec(), made);
    assert!(held.is_empty(), "a reply left with no SURB to take");

    let landed = made + Duration::from_secs(1);
    let alice = network.alice_batch(9);
    network
        .shared_state
        .reply_surb_controller()
        .file_batch(tag(1), alice.batch, landed);

    let released = bob.process(None, landed).unwrap();
    let mut frames = network.forwarded(released, landed);
    assert_eq!(
        1,
        frames.len(),
        "the held reply did not leave on the idle tick"
    );

    let (status, _) = network.recover_reply(frames.pop().unwrap(), &alice.recoveries);
    assert_eq!(BATCH_SIZE - 1, status.available as usize);
    assert_eq!(9, status.batch_number);
}

/// A reply still waiting when the next one to its tag is made leaves on that tick, ahead of it: a
/// tick with something new releases what is held, as an idle one does.
#[test]
fn a_held_reply_leaves_ahead_of_the_next_reply_to_its_tag() {
    let mut network = TestNetwork::new();
    let mut bob = network.outbound();
    let made = Instant::now();

    let held = network.replies(&mut bob, tag(1), b"first".to_vec(), made);
    assert!(held.is_empty(), "a reply left with no SURB to take");

    let landed = made + Duration::from_secs(1);
    let alice = network.alice_batch(0);
    network
        .shared_state
        .reply_surb_controller()
        .file_batch(tag(1), alice.batch, landed);

    let frames = network.replies(&mut bob, tag(1), b"second".to_vec(), landed);

    // what Bob held once each had taken its SURB, and the message each carried
    let reconstructor = Mutex::new(MessageReconstructor::new());
    let replies: Vec<_> = frames
        .into_iter()
        .map(|frame| {
            let (status, chunk) = network.recover_reply(frame, &alice.recoveries);
            let message = chunking::reassemble(&reconstructor, &chunk)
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

/// Replies and batches look like data on the wire: a full chunk to a sender tag and a batch each
/// make a sphinx packet the size of the one a full chunk to a recipient makes, and each leaves in
/// the number of link frames the sizes were derived for.
#[test]
fn a_reply_and_a_batch_are_each_the_size_of_a_data_packet() {
    let mut network = TestNetwork::new();
    let mut outbound = network.outbound();
    let now = Instant::now();
    let controller = network.shared_state.reply_surb_controller().clone();
    controller.file_batch(tag(1), network.alice_batch(0).batch, now);

    let gateway = network.gateway_address;
    let full_chunk = |destination| {
        Some(PipelineInput::new(
            vec![0; chunk_capacity()],
            LpOutboundOptions { destination },
            gateway,
        ))
    };
    let to_recipient = LpDestination::Recipient(Box::new(network.recipient));
    let data = outbound.process(full_chunk(to_recipient), now).unwrap();
    let reply = outbound
        .process(full_chunk(LpDestination::SenderTag(tag(1))), now)
        .unwrap();

    // a batch the builder finished, the first the tick orders, let in by a run with no input
    controller.record_data_sent(network.recipient, now);
    let mut orders = controller.tick(now);
    orders.truncate(1);
    network.build_orders(orders);
    let batch = outbound.process(None, now).unwrap();

    let sizes: Vec<_> = [data, reply, batch]
        .into_iter()
        .map(|packets| {
            // the sizes leave exactly room for a sphinx packet in this many link frames
            assert_eq!(FRAMES_PER_SPHINX_PACKET, packets.len());
            let frames = network.forwarded(packets, now);
            assert_eq!(1, frames.len(), "one packet's worth made more than one");
            frames[0].content.len()
        })
        .collect();
    assert_eq!(vec![sizes[0]; 3], sizes);
}

/// A reply carries as much data per packet as a message to a recipient: data of two full chunks
/// makes two packets either way.
#[test]
fn the_same_data_is_chunked_alike_to_a_recipient_and_to_a_sender_tag() {
    let mut network = TestNetwork::new();
    let mut outbound = network.outbound();
    let now = Instant::now();
    network.shared_state.reply_surb_controller().file_batch(
        tag(1),
        network.alice_batch(0).batch,
        now,
    );

    let gateway = network.gateway_address;
    let mut packets = |destination| {
        let data = vec![0; 2 * chunk_capacity()];
        let input = PipelineInput::new(data, LpOutboundOptions { destination }, gateway);
        outbound.process(Some(input), now).unwrap()
    };
    let to_recipient = packets(LpDestination::Recipient(Box::new(network.recipient)));
    let to_tag = packets(LpDestination::SenderTag(tag(1)));

    assert_eq!(2, network.forwarded(to_recipient, now).len());
    assert_eq!(2, network.forwarded(to_tag, now).len());
}

/// What Alice sends Bob: her data comes out with her tag, and her batch is filed under it as its
/// own packet arrives, before reassembly and handing nothing on, so that Bob's next reply to her
/// tag takes a SURB from it.
#[test]
fn alices_data_comes_with_her_tag_and_her_batch_feeds_the_replies_to_it() {
    let mut network = TestNetwork::new();
    let mut bob = network.outbound();
    let now = Instant::now();
    let controller = network.shared_state.reply_surb_controller().clone();

    // her conversation starts, and the first batch of its opener is built before her data is
    // wrapped, so both leave together
    let alices_tag = controller.record_data_sent(network.recipient, now);
    let mut orders = controller.tick(now);
    orders.truncate(1);
    network.build_orders(orders);
    let received = network.deliver(
        LpMessage::Conversation {
            sender_tag: alices_tag,
            data: b"hello bob".to_vec(),
        },
        now,
    );
    assert_eq!(1, received.len(), "a batch was handed on");
    assert_eq!(b"hello bob".to_vec(), received[0].data);
    assert_eq!(Some(alices_tag), received[0].sender_tag);

    let later = now + Duration::from_millis(1);
    let frames = network.replies(&mut bob, alices_tag, b"hello alice".to_vec(), later);
    assert_eq!(1, frames.len(), "the reply took no SURB from the batch");

    // recovered through the entry the builder made for the SURB that carried it
    let received = network.receive(frames, later);
    assert_eq!(1, received.len(), "the reply was not handed on");
    assert_eq!(b"hello alice".to_vec(), received[0].data);
    assert_eq!(None, received[0].sender_tag);
}

/// Alice applies the status a reply packet carries as it arrives, before reassembly, so a reply
/// whose message never completes still tells her what Bob holds.
#[test]
fn a_replys_status_is_applied_though_its_message_never_completes() {
    let mut network = TestNetwork::new();
    let mut bob = network.outbound();
    let now = Instant::now();

    let mut supply = supply_without_pushes(now);
    let alices_tag = supply.record_data_sent(network.recipient, now);
    let opener = supply.issue_batches(now);
    network.send_batches(opener, now);
    assert!(
        supply.issue_batches(now).is_empty(),
        "the opener left her count short of her level"
    );

    // a reply of several packets, of which only the first arrives
    let message = vec![0xcd; 2 * chunk_capacity()];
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

/// Only plain data comes back on a SURB: a reply completing a message that carries a sender tag,
/// or a batch on a SURB, is dropped with nothing filed, so that Bob can neither pose as another
/// sender nor file SURBs into Alice's store through the SURBs she gave him.
#[test]
fn a_reply_that_is_not_plain_data_is_dropped() {
    let mut network = TestNetwork::new();
    let mut bob = network.outbound();
    let now = Instant::now();
    let controller = network.shared_state.reply_surb_controller().clone();

    // two of her batches: one Bob holds for her tag, the other's SURBs used by hand
    let alices_tag = controller.record_data_sent(network.recipient, now);
    let mut orders = controller.tick(now);
    orders.truncate(2);
    network.build_orders(orders);
    let mut finished = controller.take_finished_batches();
    controller.file_batch(alices_tag, finished.remove(0).batch, now);
    let mut by_hand = finished.remove(0).batch;

    // reply data completing a message that names a sender
    let posing_as_a_sender = LpMessage::Conversation {
        sender_tag: tag(9),
        data: b"answer me here".to_vec(),
    };
    let to_alice = LpOutboundOptions {
        destination: LpDestination::SenderTag(alices_tag),
    };
    let packets = bob
        .process(
            Some(PipelineInput::new(
                posing_as_a_sender.into_bytes(),
                to_alice,
                network.gateway_address,
            )),
            now,
        )
        .unwrap();
    let frames = network.forwarded(packets, now);
    assert!(!frames.is_empty(), "the reply took no SURB");
    assert!(
        network.receive(frames, now).is_empty(),
        "a reply completing a message that names a sender was handed on"
    );

    // a batch for another tag, sent on one of her SURBs in place of reply data
    let planting_surbs = PayloadFrame::SurbBatch {
        sender_tag: tag(9),
        batch: network.alice_batch(0).batch,
    };
    let frame = prepare_reply_chunk_for_lp(
        by_hand.surbs.remove(0),
        by_hand.key_rotation_id,
        &planting_surbs.into_bytes(),
        TestNetwork::plaintext_size(),
    )
    .unwrap();
    assert!(network.receive(vec![frame], now).is_empty());

    // nothing was filed under the tag the batch named: a reply to it finds no SURB and waits
    let later = now + Duration::from_millis(1);
    assert!(
        network
            .replies(&mut bob, tag(9), b"to the planted tag".to_vec(), later)
            .is_empty(),
        "the batch a SURB carried was filed"
    );
}

/// What comes in the wrong way is dropped with nothing filed: reply data in a forward packet, a
/// payload of a kind the client does not know, and a batch straight from the link rather than
/// inside a sphinx packet.
#[test]
fn a_payload_arriving_the_wrong_way_is_dropped() {
    let mut network = TestNetwork::new();
    let mut bob = network.outbound();
    let now = Instant::now();

    let reply_data_off_a_surb = PayloadFrame::ReplyData {
        status: ReplySurbStatus {
            available: 0,
            wanted: 66,
            batch_number: 0,
        },
        data: LpMessage::Plain(b"not on a SURB".to_vec()).into_bytes(),
    }
    .into_bytes();
    let unknown_kind = LpFrame::new(LpFrameKind::Unknown(77), vec![1, 2, 3]).to_bytes();
    for payload in [reply_data_off_a_surb, unknown_kind] {
        let frame = network.forward_packet_carrying(&payload);
        assert!(network.receive(vec![frame], now).is_empty());
    }

    let bare_batch = PayloadFrame::SurbBatch {
        sender_tag: tag(9),
        batch: network.alice_batch(0).batch,
    };
    let bare_batch = LpFrame::decode(&bare_batch.into_bytes()).unwrap();
    assert!(
        network
            .inbound()
            .frame_to_message(TimedData::new(now, bare_batch))
            .is_none()
    );

    // nothing was filed under the tag the batch named: a reply to it finds no SURB and waits
    let later = now + Duration::from_millis(1);
    assert!(
        network
            .replies(&mut bob, tag(9), b"to the batch's tag".to_vec(), later)
            .is_empty(),
        "a batch from the link was filed"
    );
}

/// The most data one of the client's chunks carries, whoever it goes to.
fn chunk_capacity() -> usize {
    chunking::single_chunk_capacity(LpOutboundPipeline::<OsRng>::chunk_size())
}
