// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use super::store::{ReplySurbStore, TakenReplySurb};
use crate::client::lp::stages::payload_framing::LpOutboundOptions;
use nym_lp_data::PipelinePayload;
use nym_sphinx::anonymous_replies::requests::AnonymousSenderTag;
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};
use tracing::debug;

#[derive(Clone, Copy)]
pub struct HoldingQueueConfig {
    /// The most reply packets waiting for one tag; a new packet is dropped when it is full.
    pub queue_bound: usize,

    /// How long a reply packet may wait for a SURB before it is dropped.
    pub hold_limit: Duration,

    /// The most bytes of packets waiting over every tag; over it, the oldest packet of the tag
    /// holding the most is dropped.
    pub byte_cap: usize,
}

impl HoldingQueueConfig {
    pub const DEFAULT_HOLD_LIMIT: Duration = Duration::from_secs(60);
}

/// A reply packet: one chunk for a sender tag, as the payload framing stage holds it.
pub type ReplyPacket = PipelinePayload<LpOutboundOptions>;

/// A reply packet with the SURB it is sent with.
pub struct ReplyWithSurb {
    pub packet: ReplyPacket,
    pub taken: TakenReplySurb,
}

/// A reply packet waiting for a SURB.
struct WaitingPacket {
    packet: ReplyPacket,
    held_since: Instant,
}

/// One tag's reply packets waiting for SURBs, oldest first.
#[derive(Default)]
struct TagQueue {
    packets: VecDeque<WaitingPacket>,

    /// Bytes of the packets waiting.
    bytes: usize,
}

impl TagQueue {
    fn is_full(&self, queue_bound: usize) -> bool {
        self.packets.len() >= queue_bound
    }

    /// Queues `packet` last.
    fn hold(&mut self, packet: ReplyPacket, now: Instant) {
        self.bytes += packet.data.data.len();
        self.packets.push_back(WaitingPacket {
            packet,
            held_since: now,
        });
    }

    /// Drops the packets held for `hold_limit`.
    fn drop_expired(&mut self, hold_limit: Duration, now: Instant) {
        while self
            .packets
            .front()
            .is_some_and(|held| now >= held.held_since + hold_limit)
        {
            self.drop_oldest();
        }
    }

    /// Drops the packet held longest, returning its bytes.
    fn drop_oldest(&mut self) -> usize {
        let Some(held) = self.packets.pop_front() else {
            return 0;
        };
        let dropped = held.packet.data.data.len();
        self.bytes -= dropped;
        dropped
    }

    /// Pairs waiting packets with SURBs from `store`, in order, while SURBs last.
    fn release(
        &mut self,
        store: &mut ReplySurbStore,
        tag: AnonymousSenderTag,
        now: Instant,
    ) -> Vec<ReplyWithSurb> {
        let mut released = Vec::new();
        while let Some(held) = self.packets.pop_front() {
            let Some(taken) = store.take_surb(tag, self.packets.len(), now) else {
                self.packets.push_front(held);
                break;
            };
            released.push(ReplyWithSurb {
                packet: held.packet,
                taken,
            });
        }
        self.bytes -= released
            .iter()
            .map(|reply| reply.packet.data.data.len())
            .sum::<usize>();
        released
    }
}

/// Reply packets waiting for SURBs, per sender tag, each tag's in the order they were held.
pub struct HoldingQueue {
    config: HoldingQueueConfig,

    /// Only the tags with packets waiting.
    tags: HashMap<AnonymousSenderTag, TagQueue>,

    /// Bytes of the packets waiting over every tag.
    held_bytes: usize,
}

impl HoldingQueue {
    pub fn new(config: HoldingQueueConfig) -> Self {
        HoldingQueue {
            config,
            tags: HashMap::new(),
            held_bytes: 0,
        }
    }

    /// Takes a SURB for `packet` from `store`, or holds the packet until one arrives. A packet
    /// never overtakes those already waiting for its tag.
    pub fn take_or_hold(
        &mut self,
        store: &mut ReplySurbStore,
        tag: AnonymousSenderTag,
        packet: ReplyPacket,
        now: Instant,
    ) -> Option<ReplyWithSurb> {
        if !self.tags.contains_key(&tag)
            && let Some(taken) = store.take_surb(tag, 0, now)
        {
            return Some(ReplyWithSurb { packet, taken });
        }

        self.hold(tag, packet, now);
        None
    }

    /// Sends the waiting packets that SURBs have since arrived for, each tag's in order, and drops
    /// those held for the hold limit.
    pub fn release(&mut self, store: &mut ReplySurbStore, now: Instant) -> Vec<ReplyWithSurb> {
        let mut released = Vec::new();
        for (tag, queue) in &mut self.tags {
            queue.drop_expired(self.config.hold_limit, now);
            released.extend(queue.release(store, *tag, now));
        }
        self.tags.retain(|_, queue| !queue.packets.is_empty());
        self.held_bytes = self.tags.values().map(|queue| queue.bytes).sum();
        released
    }

    /// Queues `packet` behind those waiting for `tag`, dropping it if the tag's queue is full,
    /// then keeps the queues under their byte cap.
    fn hold(&mut self, tag: AnonymousSenderTag, packet: ReplyPacket, now: Instant) {
        let queue = self.tags.entry(tag).or_default();
        if queue.is_full(self.config.queue_bound) {
            debug!("dropping a reply packet: its sender tag's holding queue is full");
            return;
        }
        self.held_bytes += packet.data.data.len();
        queue.hold(packet, now);

        self.drop_over_byte_cap();
    }

    /// Drops the oldest packet of the tag holding the most bytes while the queues exceed their byte
    /// cap.
    fn drop_over_byte_cap(&mut self) {
        while self.held_bytes > self.config.byte_cap {
            let Some((&tag, largest)) = self.tags.iter_mut().max_by_key(|(_, queue)| queue.bytes)
            else {
                return;
            };
            self.held_bytes -= largest.drop_oldest();
            if largest.packets.is_empty() {
                self.tags.remove(&tag);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::lp::reply_surbs::test_helpers::{
        HOLD_LIMIT, KNOWN_EPOCH, QUEUE_BOUND, batch, store, tag,
    };
    use crate::client::lp::stages::payload_framing::LpDestination;
    use std::net::SocketAddr;

    #[test]
    fn a_packet_goes_at_once_when_a_surb_is_held() {
        let now = Instant::now();
        let mut store = store(now);
        let mut queue = queue(usize::MAX);
        store.file_batch(tag(1), batch(KNOWN_EPOCH, 1, 1), now);

        let sent = queue
            .take_or_hold(&mut store, tag(1), packet(7), now)
            .unwrap();
        assert_eq!(7, id(&sent.packet));
        assert!(queue.tags.is_empty());
    }

    #[test]
    fn held_packets_go_out_in_order_when_a_batch_lands() {
        let now = Instant::now();
        let mut store = store(now);
        let mut queue = queue(usize::MAX);
        for n in 1..=3 {
            assert!(
                queue
                    .take_or_hold(&mut store, tag(1), packet(n), now)
                    .is_none()
            );
        }

        store.file_batch(tag(1), batch(KNOWN_EPOCH, 1, 6), now);
        assert_eq!(vec![1, 2, 3], packets(&queue.release(&mut store, now)));
        assert!(queue.tags.is_empty());
    }

    #[test]
    fn a_new_packet_does_not_overtake_those_waiting() {
        let now = Instant::now();
        let mut store = store(now);
        let mut queue = queue(usize::MAX);
        queue.take_or_hold(&mut store, tag(1), packet(1), now);
        store.file_batch(tag(1), batch(KNOWN_EPOCH, 1, 6), now);

        assert!(
            queue
                .take_or_hold(&mut store, tag(1), packet(2), now)
                .is_none()
        );
        assert_eq!(vec![1, 2], packets(&queue.release(&mut store, now)));
    }

    #[test]
    fn packets_wait_while_surbs_run_out() {
        let now = Instant::now();
        let mut store = store(now);
        let mut queue = queue(usize::MAX);
        for n in 1..=3 {
            queue.take_or_hold(&mut store, tag(1), packet(n), now);
        }

        store.file_batch(tag(1), batch(KNOWN_EPOCH, 1, 2), now);
        assert_eq!(vec![1, 2], packets(&queue.release(&mut store, now)));
        assert_eq!(1, queue.tags[&tag(1)].packets.len());
    }

    #[test]
    fn a_released_packet_reports_those_still_waiting() {
        let now = Instant::now();
        let mut store = store(now);
        let mut queue = queue(usize::MAX);
        for n in 1..=41 {
            queue.take_or_hold(&mut store, tag(1), packet(n), now);
        }

        // the first packet leaves with 10 SURBs left and 40 packets still waiting
        store.file_batch(tag(1), batch(KNOWN_EPOCH, 1, 11), now);
        let released = queue.release(&mut store, now);
        let first = &released[0].taken.status;
        assert_eq!(10, first.available);
        assert_eq!(96, first.wanted);
    }

    #[test]
    fn a_full_queue_drops_and_other_tags_carry_on() {
        let now = Instant::now();
        let mut store = store(now);
        let mut queue = queue(usize::MAX);
        for n in 0..QUEUE_BOUND as u32 + 1 {
            queue.take_or_hold(&mut store, tag(1), packet(n), now);
        }
        assert_eq!(QUEUE_BOUND, queue.tags[&tag(1)].packets.len());

        store.file_batch(tag(2), batch(KNOWN_EPOCH, 1, 1), now);
        assert!(
            queue
                .take_or_hold(&mut store, tag(2), packet(7), now)
                .is_some()
        );
    }

    #[test]
    fn a_packet_is_not_held_for_more_than_the_hold_limit() {
        let start = Instant::now();
        let mut store = store(start);
        let mut queue = queue(usize::MAX);
        queue.take_or_hold(&mut store, tag(1), packet(1), start);
        queue.take_or_hold(
            &mut store,
            tag(1),
            packet(2),
            start + Duration::from_secs(1),
        );

        assert!(queue.release(&mut store, start + HOLD_LIMIT).is_empty());
        assert_eq!(size_of::<u32>(), queue.held_bytes);

        store.file_batch(tag(1), batch(KNOWN_EPOCH, 1, 6), start + HOLD_LIMIT);
        assert_eq!(
            vec![2],
            packets(&queue.release(&mut store, start + HOLD_LIMIT))
        );
    }

    #[test]
    fn over_the_byte_cap_the_largest_queue_loses_its_oldest_packet() {
        let now = Instant::now();
        let mut store = store(now);
        let mut queue = queue(10 * size_of::<u32>());
        for n in 1..=6 {
            queue.take_or_hold(&mut store, tag(1), packet(n), now);
        }
        for n in 11..=14 {
            queue.take_or_hold(&mut store, tag(2), packet(n), now);
        }
        assert_eq!(10 * size_of::<u32>(), queue.held_bytes);

        queue.take_or_hold(&mut store, tag(2), packet(15), now);
        assert_eq!(10 * size_of::<u32>(), queue.held_bytes);
        assert_eq!(5, queue.tags[&tag(1)].packets.len());
        assert_eq!(5, queue.tags[&tag(2)].packets.len());

        store.file_batch(tag(1), batch(KNOWN_EPOCH, 1, 6), now);
        assert_eq!(
            vec![2, 3, 4, 5, 6],
            packets(&queue.release(&mut store, now))
        );
        assert_eq!(5 * size_of::<u32>(), queue.held_bytes);
    }

    fn queue(byte_cap: usize) -> HoldingQueue {
        HoldingQueue::new(HoldingQueueConfig {
            queue_bound: QUEUE_BOUND,
            hold_limit: HOLD_LIMIT,
            byte_cap,
        })
    }

    fn packets(released: &[ReplyWithSurb]) -> Vec<u32> {
        released.iter().map(|reply| id(&reply.packet)).collect()
    }

    /// A packet whose four bytes are `id`, so that packets can be told apart and their bytes counted;
    /// the queue never reads its destination.
    fn packet(id: u32) -> ReplyPacket {
        let options = LpOutboundOptions {
            destination: LpDestination::SenderTag(tag(1)),
        };
        let dst = SocketAddr::from(([127, 0, 0, 1], 1));
        PipelinePayload::new(Instant::now(), id.to_be_bytes().to_vec(), options, dst)
    }

    fn id(packet: &ReplyPacket) -> u32 {
        u32::from_be_bytes(packet.data.data[..].try_into().unwrap())
    }
}
