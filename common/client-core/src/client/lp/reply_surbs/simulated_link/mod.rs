// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! A sender and a receiver driven through a simulated link in each direction, with no pipeline and
//! no sphinx: a SURB is a stand-in that carries only its identifier. The sender's buffer of ready
//! batches is kept full, so that no rule ever finds it short.

use super::holding_queue::{HoldingQueue, HoldingQueueConfig, ReplyPacket, ReplyWithSurb};
use super::recovery::ReplySurbRecoveryStore;
use super::store::ReplySurbStore;
use super::supply::{IssuedBatch, ReplySurbSupply};
use super::test_helpers::{
    BATCH_SIZE, HOLD_LIMIT, KNOWN_EPOCH, QUEUE_BOUND, ready_batch, store, supply,
};
use super::{ReadyBatch, ReplySurbStatus, SurbBatch};
use crate::client::lp::constants::PIPELINE_TICKING_DURATION;
use crate::client::lp::stages::payload_framing::{LpDestination, LpOutboundOptions};
use nym_lp_data::PipelinePayload;
use nym_lp_data::packet::frame::LpFrameHeader;
use nym_lp_data::packet::{FRAMES_PER_SPHINX_PACKET, MAX_FRAME_PAYLOAD_SIZE};
use nym_mixnet_contract_common::EpochId;
use nym_sphinx::addressing::clients::Recipient;
use nym_sphinx::anonymous_replies::LpReplySurb;
use nym_sphinx::anonymous_replies::requests::AnonymousSenderTag;
use nym_sphinx::{HEADER_SIZE, PAYLOAD_OVERHEAD_SIZE, SURBIdentifier};
use nym_test_utils::helpers::{DeterministicRng, u64_seeded_rng};
use rand::RngExt;
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::ops::RangeInclusive;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

mod flows;

/// How many ready batches the sender's buffer holds, refilled before every tick: more than one
/// tick ever issues, so no rule finds it short and the flows show the rules alone.
const READY_BATCH_BUFFER: usize = 128;

/// A link's one-way delay unless a flow sets another: the design's 2 s round trip on average.
const DEFAULT_ONE_WAY_DELAY: RangeInclusive<Duration> =
    Duration::from_millis(500)..=Duration::from_millis(1500);

/// How often a streaming receiver's application writes.
const WRITE_INTERVAL: Duration = Duration::from_millis(100);

/// A reply chunk's size, which is a forward chunk's: a sphinx packet's frames, less the sphinx
/// packet's overhead and the frame header naming its hop, less the payload frame's header, which
/// carries the status (design Decisions 13 and 28).
const REPLY_CHUNK_SIZE: usize = MAX_FRAME_PAYLOAD_SIZE * FRAMES_PER_SPHINX_PACKET
    - (HEADER_SIZE + PAYLOAD_OVERHEAD_SIZE + LpFrameHeader::SIZE)
    - LpFrameHeader::SIZE;

/// A sender and a receiver joined by a simulated link each way, on a clock only the test moves.
struct Harness {
    now: Instant,
    sender: Sender,
    receiver: Receiver,
    to_receiver: SimulatedLink<ToReceiver>,
    to_sender: SimulatedLink<ToSender>,
}

impl Harness {
    /// Both sides in `KNOWN_EPOCH`, a lossless link with the default delay each way, and every
    /// random draw following from `seed`.
    fn new(seed: u64) -> Self {
        let now = Instant::now();
        Harness {
            now,
            sender: Sender::new(seed, now),
            receiver: Receiver::new(now),
            to_receiver: SimulatedLink::new(seed + 1),
            to_sender: SimulatedLink::new(seed + 2),
        }
    }

    /// Sends data to `recipient` asking for `reply_packets` back, returning the sender tag it went
    /// out with.
    fn send_request(&mut self, recipient: Recipient, reply_packets: usize) -> AnonymousSenderTag {
        let tag = self.sender.supply.record_data_sent(recipient, self.now);
        self.to_receiver
            .send(ToReceiver::Data { tag, reply_packets }, self.now);
        tag
    }

    /// Runs one tick of each side and moves the clock on.
    fn step(&mut self) {
        self.tick_sender();
        self.tick_receiver();
        self.now += PIPELINE_TICKING_DURATION;
    }

    /// Hands the sender the replies that have arrived, runs its tick and puts its batches on the
    /// link.
    fn tick_sender(&mut self) {
        for reply in self.to_sender.deliver(self.now) {
            self.sender.receive(reply, self.now);
        }
        for message in self.sender.tick(self.now) {
            self.to_receiver.send(message, self.now);
        }
    }

    /// Hands the receiver what the sender's link has delivered, runs its tick and puts its replies
    /// on the link.
    fn tick_receiver(&mut self) {
        for message in self.to_receiver.deliver(self.now) {
            self.receiver.receive(message, self.now);
        }
        for reply in self.receiver.tick(self.now) {
            self.to_sender.send(reply, self.now);
        }
    }

    /// Steps through `duration` of simulated time.
    fn run_for(&mut self, duration: Duration) {
        let end = self.now + duration;
        while self.now < end {
            self.step();
        }
    }

    /// Runs for `duration`, returning how many replies the sender recovered meanwhile.
    fn replies_during(&mut self, duration: Duration) -> usize {
        let before = self.sender.replies_recovered;
        self.run_for(duration);
        self.sender.replies_recovered - before
    }

    /// Has the receiver write `packets` reply packets to `tag` every `WRITE_INTERVAL` for
    /// `duration`, returning how many replies the sender recovered meanwhile.
    fn stream(&mut self, tag: AnonymousSenderTag, packets: usize, duration: Duration) -> usize {
        let before = self.sender.replies_recovered;
        let end = self.now + duration;
        while self.now < end {
            self.receiver.write(tag, packets);
            self.run_for(WRITE_INTERVAL);
        }
        self.sender.replies_recovered - before
    }

    /// Sets both links to deliver after exactly `delay`, so nothing is reordered.
    fn fix_delay(&mut self, delay: Duration) {
        self.to_receiver.delay = delay..=delay;
        self.to_sender.delay = delay..=delay;
    }

    fn set_loss(&mut self, loss: f64) {
        self.to_receiver.loss = loss;
        self.to_sender.loss = loss;
    }
}

/// The side that sends data and supplies the SURBs its replies come back on: Alice in the design.
struct Sender {
    supply: ReplySurbSupply,

    recovery_store: ReplySurbRecoveryStore,

    /// The epoch the sender's topology shows.
    epoch: EpochId,

    /// Draws the top-up delays.
    rng: DeterministicRng,

    /// The buffer of ready batches the supply issues from, kept full as a builder would.
    ready_batch_tx: mpsc::Sender<ReadyBatch>,
    ready_batches: mpsc::Receiver<ReadyBatch>,

    /// The next stand-in SURB's identifier; zero marks a forward packet.
    next_identifier: u128,

    surbs_issued: usize,

    replies_recovered: usize,

    /// Replies whose SURB has no recovery entry: expired, or already used.
    replies_unknown: usize,

    /// Replies dropped unsealed because their conversation is closed.
    replies_dropped_closed: usize,
}

impl Sender {
    fn new(seed: u64, now: Instant) -> Self {
        let (ready_batch_tx, ready_batches) = mpsc::channel(READY_BATCH_BUFFER);
        Sender {
            supply: supply(now),
            recovery_store: ReplySurbRecoveryStore::default(),
            epoch: KNOWN_EPOCH,
            rng: u64_seeded_rng(seed),
            ready_batch_tx,
            ready_batches,
            next_identifier: 1,
            surbs_issued: 0,
            replies_recovered: 0,
            replies_unknown: 0,
            replies_dropped_closed: 0,
        }
    }

    /// Learns the epoch, expires recovery entries, has the buffer filled, and issues the batches
    /// due.
    fn tick(&mut self, now: Instant) -> Vec<ToReceiver> {
        self.supply
            .update_known_epoch(self.epoch, now, &mut self.rng);
        self.recovery_store
            .drop_expired(self.supply.first_recoverable_epoch(now));
        self.fill_ready_batches();
        self.supply
            .issue_batches(&mut self.ready_batches, now)
            .into_iter()
            .map(|issued| self.send_batch(issued))
            .collect()
    }

    /// Builds ready batches of stand-in SURBs, in the epoch the topology shows, until the buffer
    /// is full.
    fn fill_ready_batches(&mut self) {
        while self.ready_batch_tx.capacity() > 0 {
            let identifiers = (0..BATCH_SIZE).map(|_| self.take_identifier()).collect();
            self.ready_batch_tx
                .try_send(ready_batch(self.epoch, identifiers))
                .unwrap();
        }
    }

    /// Takes out the recovery entry of the reply's SURB and, unless its conversation is closed,
    /// applies the status the reply carries.
    fn receive(&mut self, reply: ToSender, now: Instant) {
        let Some(taken) = self.recovery_store.take(&reply.identifier) else {
            self.replies_unknown += 1;
            return;
        };
        if taken.conversation.is_closed() {
            self.replies_dropped_closed += 1;
            return;
        }
        taken
            .conversation
            .record_reply(reply.status, taken.epoch_id, now);
        self.replies_recovered += 1;
    }

    /// Enters the recovery material of an issued batch and puts the batch on its way.
    fn send_batch(&mut self, issued: IssuedBatch) -> ToReceiver {
        self.recovery_store.insert_batch(
            &issued.conversation,
            issued.batch.epoch_id,
            issued.recoveries,
        );
        self.surbs_issued += issued.batch.surbs.len();

        ToReceiver::Batch {
            tag: issued.conversation.sender_tag(),
            batch: issued.batch,
        }
    }

    fn take_identifier(&mut self) -> SURBIdentifier {
        let identifier = self.next_identifier.to_be_bytes();
        self.next_identifier += 1;
        identifier
    }
}

/// The side that receives the sender's data and replies to her sender tag: Bob in the design.
struct Receiver {
    store: ReplySurbStore,

    holding_queue: HoldingQueue,

    /// The epoch the receiver's topology shows.
    epoch: EpochId,

    /// Messages the application has written since the last tick.
    written: Vec<WrittenMessage>,

    /// Whether the receiver lies in every status: nothing held, everything wanted.
    lies: bool,
}

impl Receiver {
    fn new(now: Instant) -> Self {
        Receiver {
            store: store(now),
            holding_queue: HoldingQueue::new(HoldingQueueConfig {
                queue_bound: QUEUE_BOUND,
                hold_limit: HOLD_LIMIT,
                byte_cap: usize::MAX,
            }),
            epoch: KNOWN_EPOCH,
            written: Vec::new(),
            lies: false,
        }
    }

    /// Has the application write a message of `packets` reply packets to `tag`, chunked at once
    /// and handed over on the next tick.
    fn write(&mut self, tag: AnonymousSenderTag, packets: usize) {
        self.written.push(WrittenMessage { tag, packets });
    }

    /// Files a batch, or answers data with the reply packets its request asks for.
    fn receive(&mut self, message: ToReceiver, now: Instant) {
        match message {
            ToReceiver::Batch { tag, batch } => self.store.file_batch(tag, batch, now),
            ToReceiver::Data { tag, reply_packets } => self.write(tag, reply_packets),
        }
    }

    /// Learns the epoch, releases the packets SURBs have arrived for, then hands over what was
    /// written since the last tick.
    fn tick(&mut self, now: Instant) -> Vec<ToSender> {
        self.store.update_known_epoch(self.epoch, now);
        let mut replies = self.holding_queue.release(&mut self.store, now);
        replies.extend(self.hand_over_written(now));
        replies
            .into_iter()
            .map(|reply| ToSender {
                identifier: identifier_of(&reply.taken.surb),
                status: self.status_to_send(reply.taken.status),
            })
            .collect()
    }

    /// The store's status, or the lie: nothing held, `u16::MAX` wanted, and a batch number no
    /// batch of the sender's is above, so that she counts nothing on its way either.
    fn status_to_send(&self, status: ReplySurbStatus) -> ReplySurbStatus {
        if !self.lies {
            return status;
        }
        ReplySurbStatus {
            available: 0,
            wanted: u16::MAX,
            batch_number: u32::MAX,
        }
    }

    /// Takes a SURB for every packet written since the last tick, or holds it, each message's
    /// chunks in order.
    fn hand_over_written(&mut self, now: Instant) -> Vec<ReplyWithSurb> {
        let mut replies = Vec::new();
        for message in std::mem::take(&mut self.written) {
            for _ in 0..message.packets {
                replies.extend(self.holding_queue.take_or_hold(
                    &mut self.store,
                    message.tag,
                    reply_packet(message.tag, now),
                    now,
                ));
            }
        }
        replies
    }
}

/// One direction of the link: loses what crosses it with probability `loss` and delivers the rest
/// after a delay drawn uniformly from `delay`, so items sent close together can arrive reordered.
struct SimulatedLink<T> {
    loss: f64,

    /// How many of the next items sent are lost, whatever `loss` says.
    lose_next: usize,

    delay: RangeInclusive<Duration>,

    rng: DeterministicRng,

    /// What is on its way, by arrival time, each instant's in the order it was sent.
    in_flight: BTreeMap<Instant, Vec<T>>,
}

impl<T> SimulatedLink<T> {
    /// A lossless link with the default delay.
    fn new(seed: u64) -> Self {
        SimulatedLink {
            loss: 0.0,
            lose_next: 0,
            delay: DEFAULT_ONE_WAY_DELAY,
            rng: u64_seeded_rng(seed),
            in_flight: BTreeMap::new(),
        }
    }

    /// Puts `item` on the link at `now`, unless it is lost.
    fn send(&mut self, item: T, now: Instant) {
        if self.lose_next > 0 {
            self.lose_next -= 1;
            return;
        }
        if self.rng.random_bool(self.loss) {
            return;
        }
        let arrives = now + self.rng.random_range(self.delay.clone());
        self.in_flight.entry(arrives).or_default().push(item);
    }

    /// Takes what has arrived by `now`, in order of arrival.
    fn deliver(&mut self, now: Instant) -> Vec<T> {
        let mut arrived = Vec::new();
        while let Some(entry) = self.in_flight.first_entry()
            && *entry.key() <= now
        {
            arrived.extend(entry.remove());
        }
        arrived
    }
}

/// What crosses the link from the sender to the receiver.
enum ToReceiver {
    /// SURBs, filed under the sender tag they come with.
    Batch {
        tag: AnonymousSenderTag,
        batch: SurbBatch,
    },

    /// The sender's data, which the receiver's application answers with `reply_packets` reply
    /// packets.
    Data {
        tag: AnonymousSenderTag,
        reply_packets: usize,
    },
}

/// A reply packet crossing to the sender: its SURB's identifier and the status written when the
/// SURB was taken.
struct ToSender {
    identifier: SURBIdentifier,
    status: ReplySurbStatus,
}

/// A message of `packets` reply packets the receiver's application has written to `tag`.
struct WrittenMessage {
    tag: AnonymousSenderTag,
    packets: usize,
}

/// One chunk of a reply message the receiver's application has written to `tag`, of a reply chunk's
/// size.
fn reply_packet(tag: AnonymousSenderTag, now: Instant) -> ReplyPacket {
    let options = LpOutboundOptions {
        destination: LpDestination::SenderTag(tag),
    };
    let dst = SocketAddr::from(([127, 0, 0, 1], 1));
    PipelinePayload::new(now, vec![0; REPLY_CHUNK_SIZE], options, dst)
}

/// The identifier a stand-in SURB carries.
fn identifier_of(surb: &LpReplySurb) -> SURBIdentifier {
    *surb.payload_key_seed
}
