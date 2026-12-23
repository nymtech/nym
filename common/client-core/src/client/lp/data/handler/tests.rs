// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! The client's outbound handler on the handler's [`TestNetwork`], driven tick by tick with
//! explicit instants.
//!
//! Its builder is stepped by the test rather than run on its thread: the test has it put ready
//! batches in the buffer, and the next tick issues from them. Where the builder does run, at the
//! end of this file, the test only waits for its thread to end.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use nym_lp_data::AddressedTimedData;
use nym_lp_data::packet::frame::{ForwardSphinxFrameAttributes, LpFrameKind};
use nym_lp_data::packet::{EncryptedLpPacket, LpFrame};
use nym_sphinx::params::SphinxKeyRotation;

use super::outbound::ClientOutbound;
use super::test_network::{KEY_ROTATION, TestNetwork};
use crate::client::lp::constants::{MESSAGES_PER_OUTBOUND_TICK, REPLY_SURB_EPOCH_OVERLAP};
use crate::client::lp::data::input::LpOutboundMessage;
use crate::client::lp::data::shared::LpGatewaySessions;
use crate::client::lp::reply_surbs::controller::ReplySurbController;
use crate::client::lp::reply_surbs::test_helpers::{
    BATCH_SIZE, KNOWN_EPOCH, OPENER, TOP_UP_MAX_DELAY, TOP_UP_SIZE, tag,
};

/// The client's outbound handler, with the far ends of its channels and the controller its upkeep
/// task runs on.
struct TestClient {
    outbound: ClientOutbound,
    controller: ReplySurbController,
    input_tx: tokio::sync::mpsc::Sender<LpOutboundMessage>,
    output_rx: tokio::sync::mpsc::Receiver<(EncryptedLpPacket, SocketAddr)>,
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

        TestClient {
            outbound: ClientOutbound::new(
                network.outbound(),
                input_rx,
                output_tx,
                network.shared_state.clone(),
                network.recipient.gateway(),
            ),
            controller: network.shared_state.reply_surb_controller().clone(),
            input_tx,
            output_rx,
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

    /// The controller's upkeep, as its task runs it at `now`.
    fn upkeep(&self, now: Instant) {
        self.controller.tick(now);
    }

    /// What was released since this was last asked, as the gateway forwards it.
    fn released(&mut self, network: &mut TestNetwork, now: Instant) -> Vec<LpFrame> {
        let packets = std::iter::from_fn(|| self.output_rx.try_recv().ok())
            .map(|(packet, dst)| AddressedTimedData::new_addressed(now, packet, dst))
            .collect();
        network.forwarded(packets, now)
    }

    /// Alice writes to herself in a conversation with its opener ready: the frames of the opener,
    /// issued on the tick that takes her data, and of her data.
    fn start_conversation(&mut self, network: &mut TestNetwork, now: Instant) -> Vec<LpFrame> {
        network.build_ready_batches(OPENER / BATCH_SIZE);
        self.send_in_conversation(network, b"hello bob");
        self.tick(now);

        let frames = self.released(network, now);
        assert_eq!(OPENER / BATCH_SIZE + 1, frames.len());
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
    assert_eq!(b"hello bob".to_vec(), received[0].message);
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
    assert_eq!(b"hello alice".to_vec(), received[0].message);
    assert_eq!(None, received[0].sender_tag);

    assert!(
        network.receive(reply, replied).is_empty(),
        "a SURB's reply was recovered twice"
    );
}

/// A new epoch seen by the upkeep restarts the conversation's level at the top-up size, which
/// issues what the opener left short of it once batches of the new epoch are ready, and schedules
/// the top-up, which goes out once its delay has passed.
#[tokio::test]
async fn a_new_epoch_seen_by_the_upkeep_restarts_the_level_and_brings_the_top_up() {
    let mut network = TestNetwork::new();
    let start = Instant::now();
    let mut client = TestClient::new(&network);
    client.start_conversation(&mut network, start);

    // a batch built before the change is still ready when the upkeep sees the new epoch: it is
    // discarded on the next tick and nothing is issued
    network.build_ready_batches(1);
    let epoch_change = start + Duration::from_secs(1);
    network.show_epoch(KNOWN_EPOCH + 1);
    client.upkeep(epoch_change);
    client.tick(epoch_change);
    assert!(client.released(&mut network, epoch_change).is_empty());

    // the builder has since built against the new epoch
    let restarted = (TOP_UP_SIZE - OPENER) / BATCH_SIZE;
    network.build_ready_batches(restarted);
    let rebuilt = epoch_change + Duration::from_millis(1);
    client.tick(rebuilt);
    assert_eq!(restarted, client.released(&mut network, rebuilt).len());

    // the delay is drawn up to its maximum
    network.build_ready_batches(TOP_UP_SIZE / BATCH_SIZE);
    let topped_up = epoch_change + TOP_UP_MAX_DELAY;
    client.tick(topped_up);
    assert_eq!(
        TOP_UP_SIZE / BATCH_SIZE,
        client.released(&mut network, topped_up).len()
    );
}

/// The upkeep drops the recovery entries of an epoch once its replies can no longer arrive, its
/// overlap and a minute after the next epoch was shown: a reply made within the overlap is
/// recovered before that upkeep, and one still in transit after it is dropped.
#[tokio::test]
async fn a_reply_whose_recovery_entry_expired_on_an_upkeep_is_dropped() {
    let mut network = TestNetwork::new();
    let start = Instant::now();
    let mut bob = network.outbound();

    // Alice's opener reaches Bob before the handler runs; no batch is ready after it, so only the
    // upkeep has anything to do
    let alices_tag = network.send_opener(start);

    let client = TestClient::new(&network);
    client.upkeep(start);

    let epoch_change = start + Duration::from_secs(1);
    network.show_epoch(KNOWN_EPOCH + 1);
    client.upkeep(epoch_change);

    // Bob still replies on the old epoch's SURBs within the overlap
    let in_overlap = epoch_change + Duration::from_secs(5 * 60);
    let on_time = network.replies(&mut bob, alices_tag, b"on time".to_vec(), in_overlap);
    let late = network.replies(&mut bob, alices_tag, b"late".to_vec(), in_overlap);

    let expired = epoch_change + REPLY_SURB_EPOCH_OVERLAP + Duration::from_secs(60);
    let just_before = expired - Duration::from_secs(1);
    client.upkeep(just_before);
    assert_eq!(1, network.receive(on_time, just_before).len());

    client.upkeep(expired);
    assert!(
        network.receive(late, expired).is_empty(),
        "a reply was recovered after its SURB's entry expired"
    );
}

/// With batches ready, a conversation's opener leaves on the tick of its first message, ahead of
/// that message's packets.
#[tokio::test]
async fn the_opener_leaves_on_the_tick_of_the_first_message_ahead_of_it() {
    let mut network = TestNetwork::new();
    let start = Instant::now();
    let mut client = TestClient::new(&network);

    let frames = client.start_conversation(&mut network, start);

    assert_eq!(
        batches_then_one_message(OPENER / BATCH_SIZE),
        handed_on_one_at_a_time(&network, frames, start)
    );
}

/// A batch that found no SURBs ready is issued on a later tick, once they are, and leaves ahead
/// of the data that tick takes. Her data's queue is full on that tick, which keeps no batch from
/// being issued.
#[tokio::test]
async fn a_batch_issued_on_a_later_tick_leaves_ahead_of_that_ticks_data() {
    let mut network = TestNetwork::new();
    let start = Instant::now();
    let mut client = TestClient::new(&network);

    // her first data starts the conversation; nothing is ready, so it leaves alone
    client.send_in_conversation(&network, b"hello bob");
    client.tick(start);
    assert_eq!(1, client.released(&mut network, start).len());

    // the opener is ready by the tick that takes her next data, which fills her data's queue
    network.build_ready_batches(OPENER / BATCH_SIZE);
    client.send_in_conversation(&network, b"more");
    let next = start + Duration::from_millis(1);
    client.tick(next);
    let frames = client.released(&mut network, next);

    assert_eq!(
        batches_then_one_message(OPENER / BATCH_SIZE),
        handed_on_one_at_a_time(&network, frames, next)
    );
}

/// With no session with the main gateway the builder builds nothing; with one, a ready batch of
/// the epoch its topology shows, to leave through that gateway's address.
#[test]
fn the_builder_builds_only_with_a_session_with_the_main_gateway() {
    let network = TestNetwork::new();
    let (ready_batch_tx, _ready_batches) = tokio::sync::mpsc::channel(1);

    let mut without_session = network.builder(LpGatewaySessions::default(), ready_batch_tx.clone());
    assert!(without_session.build_batch().is_none());

    let mut with_session = network.builder(network.shared_state.sessions().clone(), ready_batch_tx);
    let batch = with_session
        .build_batch()
        .expect("the builder built nothing");
    assert_eq!(BATCH_SIZE, batch.surbs.len());
    assert_eq!(BATCH_SIZE, batch.recoveries.len());
    assert_eq!(KNOWN_EPOCH, batch.epoch_id);
    assert_eq!(network.gateway_address, batch.gateway_address);
}

/// A builder whose buffer is full ends once the buffer closes.
#[test]
fn the_builder_ends_once_its_full_buffer_closes() {
    let network = TestNetwork::new();
    let (ready_batch_tx, ready_batches) = tokio::sync::mpsc::channel(1);
    let builder = network.builder(
        network.shared_state.sessions().clone(),
        ready_batch_tx.clone(),
    );
    let running = std::thread::spawn(move || builder.run());

    // the buffer is full, so the builder's next batch has nowhere to go
    while ready_batch_tx.capacity() > 0 {
        std::thread::yield_now();
    }
    drop(ready_batches);

    running.join().expect("the builder's thread panicked");
}

/// A builder that cannot build, here for want of a session, ends once the buffer has closed: it
/// asks before each try.
#[test]
fn a_builder_that_cannot_build_ends_once_its_buffer_has_closed() {
    let network = TestNetwork::new();
    let (ready_batch_tx, ready_batches) = tokio::sync::mpsc::channel(1);
    let builder = network.builder(LpGatewaySessions::default(), ready_batch_tx);
    let running = std::thread::spawn(move || builder.run());

    drop(ready_batches);

    running.join().expect("the builder's thread panicked");
}

/// What the client's inbound hands on for each of `frames`, taken one at a time in the order they
/// left: a batch is filed and hands on nothing, a message's packet hands on one message.
fn handed_on_one_at_a_time(
    network: &TestNetwork,
    frames: Vec<LpFrame>,
    now: Instant,
) -> Vec<usize> {
    frames
        .into_iter()
        .map(|frame| network.receive(vec![frame], now).len())
        .collect()
}

/// What [`handed_on_one_at_a_time`] gives for `batches` batches followed by a message of one
/// packet.
fn batches_then_one_message(batches: usize) -> Vec<usize> {
    let mut handed_on = vec![0; batches];
    handed_on.push(1);
    handed_on
}
