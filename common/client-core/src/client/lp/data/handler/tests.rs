// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! The client's outbound handler on the handler's [`TestNetwork`], driven tick by tick with
//! explicit instants.
//!
//! Its workers are real threads, so a test that waits for what they build ticks until it has been
//! released, for as long as [`WORKER_DEADLINE`] allows.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use nym_lp_data::AddressedTimedData;
use nym_lp_data::clients::traits::ClientWrappingPipeline;
use nym_lp_data::packet::frame::{ForwardSphinxFrameAttributes, LpFrameKind};
use nym_lp_data::packet::{EncryptedLpPacket, FRAMES_PER_SPHINX_PACKET, LpFrame};
use nym_sphinx::params::SphinxKeyRotation;
use nym_task::ShutdownTracker;

use super::outbound::ClientOutbound;
use super::test_network::{KEY_ROTATION, TestNetwork};
use crate::client::lp::constants::REPLY_SURB_EPOCH_OVERLAP;
use crate::client::lp::data::input::LpOutboundMessage;
use crate::client::lp::reply_surbs::supply::ReplySurbSupply;
use crate::client::lp::reply_surbs::test_helpers::{
    BATCH_SIZE, KNOWN_EPOCH, OPENER, TOP_UP_MAX_DELAY, TOP_UP_SIZE, supply, supply_without_pushes,
    tag,
};

/// How long a test waits for the workers to finish what it expects to be released.
const WORKER_DEADLINE: Duration = Duration::from_secs(10);

/// The client's outbound handler, with the far ends of its channels.
struct TestClient {
    outbound: ClientOutbound,
    input_tx: tokio::sync::mpsc::Sender<LpOutboundMessage>,
    output_rx: tokio::sync::mpsc::Receiver<(EncryptedLpPacket, SocketAddr)>,
}

impl TestClient {
    /// The handler as the client builds it, with one worker and `supply` as Alice's.
    fn new(network: &TestNetwork, supply: ReplySurbSupply) -> Self {
        let (input_tx, input_rx) = tokio::sync::mpsc::channel(8);
        let (output_tx, output_rx) = tokio::sync::mpsc::channel(256);

        TestClient {
            outbound: ClientOutbound::new(
                network.replying_outbound(),
                input_rx,
                output_tx,
                network.shared_state.clone(),
                supply,
                1,
                &ShutdownTracker::default(),
            ),
            input_tx,
            output_rx,
        }
    }

    fn send(&self, message: LpOutboundMessage) {
        self.input_tx.try_send(message).unwrap();
    }

    fn tick(&mut self, now: Instant) {
        self.outbound.tick(now);
    }

    /// The LP packets released since this was last asked.
    fn released(&mut self) -> Vec<(EncryptedLpPacket, SocketAddr)> {
        std::iter::from_fn(|| self.output_rx.try_recv().ok()).collect()
    }

    /// Tick at `now` until `sphinx_packets` have been released, waiting on the workers that build
    /// them; what was released, as the gateway forwards it.
    fn tick_until_released(
        &mut self,
        network: &mut TestNetwork,
        now: Instant,
        sphinx_packets: usize,
    ) -> Vec<LpFrame> {
        let deadline = Instant::now() + WORKER_DEADLINE;
        let mut released = Vec::new();
        while released.len() < sphinx_packets * FRAMES_PER_SPHINX_PACKET {
            assert!(
                Instant::now() < deadline,
                "{} of the {sphinx_packets} sphinx packets expected were released",
                released.len() / FRAMES_PER_SPHINX_PACKET
            );
            self.tick(now);
            released.extend(self.released());
            std::thread::sleep(Duration::from_millis(1));
        }

        let packets = released
            .into_iter()
            .map(|(packet, dst)| AddressedTimedData::new_addressed(now, packet, dst))
            .collect();
        let frames = network.forwarded(packets, now);
        assert_eq!(
            sphinx_packets,
            frames.len(),
            "more was released than expected"
        );
        frames
    }

    /// Alice writes to herself in a conversation: the frames of her data, and of the opener the
    /// tick after the one that took her data orders.
    fn start_conversation(&mut self, network: &mut TestNetwork, now: Instant) -> Vec<LpFrame> {
        self.send(LpOutboundMessage::in_conversation_with(
            network.recipient,
            b"hello bob".to_vec(),
        ));
        self.tick_until_released(network, now, 1 + OPENER / BATCH_SIZE)
    }
}

/// The client's outbound handler sends a reply to a sender tag through the pipeline its tick runs,
/// on the tick it is handed over; one that found no SURB leaves on a later tick with nothing new.
#[tokio::test]
async fn the_client_replies_on_its_tick_and_sends_a_held_reply_on_a_later_idle_one() {
    let network = TestNetwork::new();
    let start = Instant::now();
    let mut client = TestClient::new(&network, supply(start));

    // nothing is held for her tag yet, so the reply waits in the tick's pipeline
    client.send(LpOutboundMessage::to_sender_tag(tag(1), b"first".to_vec()));
    client.tick(start);
    assert!(client.released().is_empty());

    let alice = network.alice_batch(0);
    network
        .shared_state
        .reply_surb_store()
        .file_batch(tag(1), alice.batch, start);

    // a tick with nothing new sends it
    client.tick(start + Duration::from_millis(1));
    assert_eq!(FRAMES_PER_SPHINX_PACKET, client.released().len());

    // and one handed over once SURBs are held leaves on the same tick
    client.send(LpOutboundMessage::to_sender_tag(tag(1), b"second".to_vec()));
    client.tick(start + Duration::from_millis(2));
    assert_eq!(FRAMES_PER_SPHINX_PACKET, client.released().len());
}

/// Alice's batches take every step her data takes: they leave through the same release, as forward
/// packets the size of hers, and once delivered they are filed rather than handed on.
#[tokio::test]
async fn a_conversations_batches_leave_as_its_data_does() {
    let mut network = TestNetwork::new();
    let start = Instant::now();
    let mut client = TestClient::new(&network, supply_without_pushes(start));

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
    let mut client = TestClient::new(&network, supply_without_pushes(start));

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
    let reply = client.tick_until_released(&mut network, replied, 1);

    // the rotation of the snapshot the worker built her batch against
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
    let mut client = TestClient::new(&network, supply_without_pushes(start));
    client.start_conversation(&mut network, start);

    let epoch_change = start + Duration::from_secs(1);
    network.show_epoch(KNOWN_EPOCH + 1);
    client.tick_until_released(
        &mut network,
        epoch_change,
        (TOP_UP_SIZE - OPENER) / BATCH_SIZE,
    );

    // the delay is drawn up to its maximum
    client.tick_until_released(
        &mut network,
        epoch_change + TOP_UP_MAX_DELAY,
        TOP_UP_SIZE / BATCH_SIZE,
    );
}

/// The tick drops the recovery entries of an epoch once its replies can no longer arrive, its
/// overlap and a minute after the next epoch was shown: a reply made within the overlap is
/// recovered before that tick, and one still in transit after it is dropped.
#[tokio::test]
async fn a_reply_whose_recovery_entry_expired_on_a_tick_is_dropped() {
    let mut network = TestNetwork::new();
    let start = Instant::now();
    let mut bob = network.replying_outbound();
    // the tick tells Bob's store the epoch, without which it files nothing
    bob.process(None, start).unwrap();

    // Alice's batches are built and filed here, so that the handler's own supply, which only
    // follows the epoch, orders nothing
    let mut supply = supply_without_pushes(start);
    let alices_tag = supply.record_data_sent(network.recipient, start);
    network.send_batches(supply.issue_batches(start), start);

    let mut client = TestClient::new(&network, supply_without_pushes(start));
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
