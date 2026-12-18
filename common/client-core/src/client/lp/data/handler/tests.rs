// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! The client's outbound handler on the handler's [`TestNetwork`], driven tick by tick with
//! explicit instants.
//!
//! Its builder is stepped by the test rather than run on its thread: a tick queues the orders, the
//! test takes them off the queue and builds them, and the next tick lets the batches in.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use nym_lp_data::AddressedTimedData;
use nym_lp_data::packet::frame::{ForwardSphinxFrameAttributes, LpFrameKind};
use nym_lp_data::packet::{EncryptedLpPacket, LpFrame};
use nym_sphinx::params::SphinxKeyRotation;

use super::outbound::ClientOutbound;
use super::test_network::{KEY_ROTATION, TestNetwork};
use crate::client::lp::constants::{
    MESSAGES_PER_OUTBOUND_TICK, REPLY_SURB_EPOCH_OVERLAP, REPLY_SURB_ORDER_QUEUE_BOUND,
};
use crate::client::lp::data::input::LpOutboundMessage;
use crate::client::lp::reply_surbs::supply::BatchOrder;
use crate::client::lp::reply_surbs::test_helpers::{
    BATCH_SIZE, KNOWN_EPOCH, OPENER, TOP_UP_MAX_DELAY, TOP_UP_SIZE, supply_without_pushes, tag,
};

/// The client's outbound handler, with the far ends of its channels.
struct TestClient {
    outbound: ClientOutbound,
    input_tx: tokio::sync::mpsc::Sender<LpOutboundMessage>,
    output_rx: tokio::sync::mpsc::Receiver<(EncryptedLpPacket, SocketAddr)>,
    order_rx: crossbeam_channel::Receiver<BatchOrder>,
}

impl TestClient {
    /// The handler as the client builds it.
    fn new(network: &TestNetwork) -> Self {
        Self::with_input_depth(network, MESSAGES_PER_OUTBOUND_TICK)
    }

    /// The handler behind an input channel that holds `input_depth` messages.
    fn with_input_depth(network: &TestNetwork, input_depth: usize) -> Self {
        let (input_tx, input_rx) = tokio::sync::mpsc::channel(input_depth);
        let (output_tx, output_rx) = tokio::sync::mpsc::channel(256);
        let (order_tx, order_rx) = crossbeam_channel::bounded(REPLY_SURB_ORDER_QUEUE_BOUND);

        TestClient {
            outbound: ClientOutbound::new(
                network.outbound(),
                input_rx,
                output_tx,
                order_tx,
                network.shared_state.clone(),
                network.recipient.gateway(),
            ),
            input_tx,
            output_rx,
            order_rx,
        }
    }

    fn send(&self, message: LpOutboundMessage) {
        self.input_tx.try_send(message).unwrap();
    }

    /// Her data to herself, in a conversation.
    fn send_in_conversation(&self, network: &TestNetwork, data: &[u8]) {
        self.send(LpOutboundMessage::in_conversation_with(
            network.recipient,
            data.to_vec(),
        ));
    }

    fn tick(&mut self, now: Instant) {
        self.outbound.tick(now);
    }

    /// Have the builder build the next `orders` orders the handler has queued for it.
    fn build_orders(&self, network: &TestNetwork, orders: usize) {
        let queued = (0..orders)
            .map(|_| {
                self.order_rx
                    .try_recv()
                    .expect("fewer orders were queued than expected")
            })
            .collect();
        network.build_orders(queued);
    }

    /// Tick at `now`, have the builder build the `orders` that tick queued, and tick at `now`
    /// again, which lets the batches in.
    fn tick_and_build(&mut self, network: &TestNetwork, now: Instant, orders: usize) {
        self.tick(now);
        self.build_orders(network, orders);
        self.tick(now);
    }

    /// What was released since this was last asked, as the gateway forwards it.
    fn released(&mut self, network: &mut TestNetwork, now: Instant) -> Vec<LpFrame> {
        let packets = std::iter::from_fn(|| self.output_rx.try_recv().ok())
            .map(|(packet, dst)| AddressedTimedData::new_addressed(now, packet, dst))
            .collect();
        network.forwarded(packets, now)
    }

    /// Alice writes to herself in a conversation: the frames of her data, and of the opener the
    /// tick after the one that took her data orders.
    fn start_conversation(&mut self, network: &mut TestNetwork, now: Instant) -> Vec<LpFrame> {
        self.send_in_conversation(network, b"hello bob");
        self.tick(now);
        self.tick_and_build(network, now, OPENER / BATCH_SIZE);

        let frames = self.released(network, now);
        assert_eq!(1 + OPENER / BATCH_SIZE, frames.len());
        frames
    }
}

/// The client's outbound handler sends a reply to a sender tag through the pipeline its tick runs,
/// on the tick it is handed over; one that found no SURB leaves on a later tick with nothing new.
#[tokio::test]
async fn the_client_replies_on_its_tick_and_sends_a_held_reply_on_a_later_idle_one() {
    let mut network = TestNetwork::new();
    let start = Instant::now();
    let mut client = TestClient::new(&network);

    // nothing is held for her tag yet, so the reply waits in the tick's pipeline
    client.send(LpOutboundMessage::to_sender_tag(tag(1), b"first".to_vec()));
    client.tick(start);
    assert!(client.released(&mut network, start).is_empty());

    let alice = network.alice_batch(0);
    network
        .shared_state
        .reply_surb_controller()
        .file_batch(tag(1), alice.batch, start);

    // a tick with nothing new sends it
    let idle = start + Duration::from_millis(1);
    client.tick(idle);
    assert_eq!(1, client.released(&mut network, idle).len());

    // and one handed over once SURBs are held leaves on the same tick
    let next = start + Duration::from_millis(2);
    client.send(LpOutboundMessage::to_sender_tag(tag(1), b"second".to_vec()));
    client.tick(next);
    assert_eq!(1, client.released(&mut network, next).len());
}

/// A tick takes no more messages than the client's input channel holds, however many wait: behind
/// a deeper channel, as if senders had refilled it while the tick took from it, the next message
/// waits for the next tick.
#[tokio::test]
async fn a_tick_takes_no_more_messages_than_the_input_channel_holds() {
    let mut network = TestNetwork::new();
    let start = Instant::now();
    let mut client = TestClient::with_input_depth(&network, 2 * MESSAGES_PER_OUTBOUND_TICK);

    for _ in 0..2 * MESSAGES_PER_OUTBOUND_TICK {
        client.send_in_conversation(&network, b"hello bob");
    }

    client.tick(start);
    assert_eq!(
        MESSAGES_PER_OUTBOUND_TICK,
        client.released(&mut network, start).len()
    );

    client.tick(start);
    assert_eq!(
        MESSAGES_PER_OUTBOUND_TICK,
        client.released(&mut network, start).len()
    );
}

/// Alice's batches take every step her data takes: they leave through the same release, as forward
/// packets the size of hers, and once delivered they are filed rather than handed on.
#[tokio::test]
async fn a_conversations_batches_leave_as_its_data_does() {
    let mut network = TestNetwork::new();
    let start = Instant::now();
    let mut client = TestClient::new(&network);

    // her data and the opener's three batches, all taken off the channel release writes to
    let frames = client.start_conversation(&mut network, start);

    assert!(
        frames
            .iter()
            .all(|frame| frame.kind() == LpFrameKind::ForwardSphinxPacket),
        "a batch left as something other than a forward packet"
    );
    assert!(
        frames
            .iter()
            .all(|frame| frame.content.len() == frames[0].content.len()),
        "a batch's packet is not the size of a data packet"
    );

    let received = network.receive(frames, start);
    assert_eq!(1, received.len(), "a batch was handed on");
    assert_eq!(b"hello bob".to_vec(), received[0].data);
}

/// A reply on one of the client's own SURBs is framed with the key rotation its batch named,
/// recognised by its identifier, recovered and handed on with no sender; a second copy finds no
/// recovery entry and is dropped.
#[tokio::test]
async fn a_reply_is_recovered_once_and_handed_on_with_no_sender() {
    let mut network = TestNetwork::new();
    let start = Instant::now();
    let mut client = TestClient::new(&network);

    // Bob receives her data with her tag, and her opener fills his store for it
    let opened = client.start_conversation(&mut network, start);
    let alices_tag = network.receive(opened, start)[0]
        .sender_tag
        .expect("her data came without her tag");

    let replied = start + Duration::from_millis(1);
    client.send(LpOutboundMessage::to_sender_tag(
        alices_tag,
        b"hello alice".to_vec(),
    ));
    client.tick(replied);
    let reply = client.released(&mut network, replied);
    assert_eq!(1, reply.len(), "the reply did not leave on its tick");

    // the rotation of the snapshot the builder built her batch against
    let attributes =
        ForwardSphinxFrameAttributes::try_from(reply[0].header.frame_attributes).unwrap();
    assert_eq!(
        SphinxKeyRotation::from(KEY_ROTATION),
        attributes.key_rotation,
        "the reply was not framed with the key rotation her batch named"
    );

    let received = network.receive(reply.clone(), replied);
    assert_eq!(1, received.len(), "the reply was not handed on");
    assert_eq!(b"hello alice".to_vec(), received[0].data);
    assert_eq!(None, received[0].sender_tag);

    assert!(
        network.receive(reply, replied).is_empty(),
        "a SURB's reply was recovered twice"
    );
}

/// A new epoch shown to the tick restarts the conversation's level at the top-up size, which
/// orders at once what the opener left short of it, and schedules the top-up, which goes out once
/// its delay has passed.
#[tokio::test]
async fn a_new_epoch_shown_to_the_tick_restarts_the_level_and_brings_the_top_up() {
    let mut network = TestNetwork::new();
    let start = Instant::now();
    let mut client = TestClient::new(&network);
    client.start_conversation(&mut network, start);

    let epoch_change = start + Duration::from_secs(1);
    network.show_epoch(KNOWN_EPOCH + 1);
    let restarted = (TOP_UP_SIZE - OPENER) / BATCH_SIZE;
    client.tick_and_build(&network, epoch_change, restarted);
    assert_eq!(restarted, client.released(&mut network, epoch_change).len());

    // the delay is drawn up to its maximum
    let topped_up = epoch_change + TOP_UP_MAX_DELAY;
    client.tick_and_build(&network, topped_up, TOP_UP_SIZE / BATCH_SIZE);
    assert_eq!(
        TOP_UP_SIZE / BATCH_SIZE,
        client.released(&mut network, topped_up).len()
    );
}

/// The tick drops the recovery entries of an epoch once its replies can no longer arrive, its
/// overlap and a minute after the next epoch was shown: a reply made within the overlap is
/// recovered before that tick, and one still in transit after it is dropped.
#[tokio::test]
async fn a_reply_whose_recovery_entry_expired_on_a_tick_is_dropped() {
    let mut network = TestNetwork::new();
    let start = Instant::now();
    let mut bob = network.outbound();

    // Alice's batches are built and filed here, so that the handler's own supply, which only
    // follows the epoch, orders nothing
    let mut supply = supply_without_pushes(start);
    let alices_tag = supply.record_data_sent(network.recipient, start);
    network.send_batches(supply.issue_batches(start), start);

    let mut client = TestClient::new(&network);
    client.tick(start);

    let epoch_change = start + Duration::from_secs(1);
    network.show_epoch(KNOWN_EPOCH + 1);
    client.tick(epoch_change);

    // Bob still replies on the old epoch's SURBs within the overlap
    let in_overlap = epoch_change + Duration::from_secs(5 * 60);
    let on_time = network.replies(&mut bob, alices_tag, b"on time".to_vec(), in_overlap);
    let late = network.replies(&mut bob, alices_tag, b"late".to_vec(), in_overlap);

    let expired = epoch_change + REPLY_SURB_EPOCH_OVERLAP + Duration::from_secs(60);
    let just_before = expired - Duration::from_secs(1);
    client.tick(just_before);
    assert_eq!(1, network.receive(on_time, just_before).len());

    client.tick(expired);
    assert!(
        network.receive(late, expired).is_empty(),
        "a reply was recovered after its SURB's entry expired"
    );
}

/// A batch the builder has finished leaves ahead of the data of the tick that lets it in.
#[tokio::test]
async fn a_finished_batch_leaves_ahead_of_the_data_of_the_tick_that_takes_it() {
    let mut network = TestNetwork::new();
    let start = Instant::now();
    let mut client = TestClient::new(&network);

    // her first data starts the conversation, and the next tick orders its opener
    client.send_in_conversation(&network, b"hello bob");
    client.tick(start);
    assert_eq!(1, client.released(&mut network, start).len());
    client.tick(start);
    client.build_orders(&network, OPENER / BATCH_SIZE);

    // her next data is taken on the tick that lets the batches in
    client.send_in_conversation(&network, b"more");
    client.tick(start);
    let frames = client.released(&mut network, start);

    // one at a time, as they left: the batches are filed, then her data is handed on
    let handed_on: Vec<_> = frames
        .into_iter()
        .map(|frame| network.receive(vec![frame], start).len())
        .collect();
    let mut batches_then_data = vec![0; OPENER / BATCH_SIZE];
    batches_then_data.push(1);
    assert_eq!(batches_then_data, handed_on);
}

/// Her data's queue being full when the tick orders a batch keeps it neither from being ordered
/// nor from being built and sent.
#[tokio::test]
async fn a_full_data_queue_keeps_no_batch_from_being_ordered_and_built() {
    let mut network = TestNetwork::new();
    let start = Instant::now();
    let mut client = TestClient::new(&network);

    // her first data starts the conversation
    client.send_in_conversation(&network, b"hello bob");
    client.tick(start);
    assert_eq!(1, client.released(&mut network, start).len());

    // her data's queue is full when the tick orders the opener
    let mut queued = 0;
    while client
        .input_tx
        .try_send(LpOutboundMessage::in_conversation_with(
            network.recipient,
            b"more".to_vec(),
        ))
        .is_ok()
    {
        queued += 1;
    }
    client.tick_and_build(&network, start, OPENER / BATCH_SIZE);

    let frames = client.released(&mut network, start);
    assert_eq!(queued + OPENER / BATCH_SIZE, frames.len());
    assert_eq!(
        queued,
        network.receive(frames, start).len(),
        "a batch was handed on"
    );
}
