// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! Both sides' reply SURB state behind one handle, on a client and on a provider alike.

use super::SurbBatch;
use super::byte_size::ByteSize;
use super::holding_queue::{HoldingQueue, ReplyWithSurb};
use super::recovery::{ReplySurbRecoveryStore, TakenRecovery};
use super::store::{ReplySurbStore, ReplySurbStoreConfig};
use super::supply::{BatchOrder, ReplySurbSupply, ReplySurbSupplyConfig, SharedConversation};
use crate::client::topology_control::LpTopologyAccessor;
use crossbeam_channel::{Receiver, Sender};
use nym_mixnet_contract_common::EpochId;
use nym_sphinx::addressing::clients::Recipient;
use nym_sphinx::anonymous_replies::requests::AnonymousSenderTag;
use nym_sphinx::{SURBIdentifier, SurbReplyRecovery};
use nym_topology::NymTopologyError;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tracing::debug;

/// Batch orders waiting for the builder: a ramp from the opener (41) or a lying Bob's window (44)
/// fits.
const ORDER_QUEUE_BOUND: usize = 64;

/// Built batches waiting for the payload framing stage, as many as the orders' queue holds.
const FINISHED_BATCH_QUEUE_BOUND: usize = 64;

/// The longest the builder waits for an order before it looks at its shutdown token again.
const ORDER_WAIT_LIMIT: Duration = Duration::from_millis(500);

/// A batch the builder has built, ready to leave for its conversation's recipient.
pub struct FinishedBatch {
    pub conversation: SharedConversation,

    pub batch: SurbBatch,

    /// The data address of the main gateway, which every batch leaves through.
    pub gateway_address: SocketAddr,
}

/// Bob's store, Alice's supply and recovery material, and the queues between the outbound tick,
/// the builder and the payload framing stage. The one reader of the epoch; a provider's supply
/// stays empty.
#[derive(Clone)]
pub struct ReplySurbController {
    inner: Arc<ControllerInner>,
}

impl ReplySurbController {
    /// A controller in the epoch the LP view shows, failing when it shows none.
    pub fn new(
        store_config: ReplySurbStoreConfig,
        supply_config: ReplySurbSupplyConfig,
        topology_accessor: LpTopologyAccessor,
        now: Instant,
    ) -> Result<Self, NymTopologyError> {
        let epoch = topology_accessor
            .current_epoch_id()
            .ok_or(NymTopologyError::EmptyNetworkTopology)?;
        let (order_tx, order_rx) = crossbeam_channel::bounded(ORDER_QUEUE_BOUND);
        let (finished_batch_tx, finished_batch_rx) =
            crossbeam_channel::bounded(FINISHED_BATCH_QUEUE_BOUND);

        Ok(ReplySurbController {
            inner: Arc::new(ControllerInner {
                topology_accessor,
                store: Mutex::new(ReplySurbStore::new(store_config, epoch, now)),
                issuer: Mutex::new(ReplySurbIssuer {
                    supply: ReplySurbSupply::new(supply_config, epoch, now),
                    recovery_store: ReplySurbRecoveryStore::default(),
                }),
                order_tx,
                order_rx,
                finished_batch_tx,
                finished_batch_rx,
            }),
        })
    }

    /// The outbound tick's one call, made first in the tick: tells both sides the epoch the view
    /// shows, which an empty view leaves as they know it, and does Alice's upkeep.
    pub fn tick(&self, now: Instant) {
        let epoch = self.inner.topology_accessor.current_epoch_id();

        // 1. tell the store the epoch; a newer one drops the piles no longer used
        if let Some(epoch) = epoch {
            self.lock_store().update_known_epoch(epoch, now);
        }

        // 2. Alice's upkeep under her one lock, then queue the batches it orders for the builder
        let mut issuer = self.lock_issuer();
        for order in issuer.tick(epoch, now) {
            self.place_order(order);
        }
    }

    /// Takes a SURB for `packet` to `tag`, or holds the packet in `queue` until one arrives.
    pub fn take_or_hold<P: ByteSize>(
        &self,
        queue: &mut HoldingQueue<P>,
        tag: AnonymousSenderTag,
        packet: P,
        now: Instant,
    ) -> Option<ReplyWithSurb<P>> {
        queue.take_or_hold(&mut self.lock_store(), tag, packet, now)
    }

    /// The packets held in `queue` that SURBs have since arrived for; those held too long are
    /// dropped.
    pub fn release_held<P: ByteSize>(
        &self,
        queue: &mut HoldingQueue<P>,
        now: Instant,
    ) -> Vec<ReplyWithSurb<P>> {
        queue.release(&mut self.lock_store(), now)
    }

    /// Every batch the builder has handed back since the last call.
    pub fn take_finished_batches(&self) -> Vec<FinishedBatch> {
        self.inner.finished_batch_rx.try_iter().collect()
    }

    /// Records that data was sent to `recipient`, starting the conversation on the first call, and
    /// returns the sender tag the data goes out with.
    pub fn record_data_sent(&self, recipient: Recipient, now: Instant) -> AnonymousSenderTag {
        self.lock_issuer().supply.record_data_sent(recipient, now)
    }

    /// Files `batch` under `tag`, against the epoch the store was last told.
    pub fn file_batch(&self, tag: AnonymousSenderTag, batch: SurbBatch, now: Instant) {
        self.lock_store().file_batch(tag, batch, now);
    }

    /// Takes out the recovery entry of the SURB a reply came on, so that it is recovered at most
    /// once.
    pub fn take_reply_recovery(&self, identifier: &SURBIdentifier) -> Option<TakenRecovery> {
        self.lock_issuer().recovery_store.take(identifier)
    }

    /// The next batch order, or `None` after waiting [`ORDER_WAIT_LIMIT`] for one.
    pub fn wait_for_order(&self) -> Option<BatchOrder> {
        self.inner.order_rx.recv_timeout(ORDER_WAIT_LIMIT).ok()
    }

    /// Enters the recovery material of a built batch's SURBs, then queues the batch for the
    /// payload framing stage: entries before the batch, so no reply arrives ahead of its entry.
    pub fn hand_back_batch(&self, finished: FinishedBatch, recoveries: Vec<SurbReplyRecovery>) {
        // 1. enter the recovery material, under the epoch the batch was built in
        self.lock_issuer().recovery_store.insert_batch(
            &finished.conversation,
            finished.batch.epoch_id,
            recoveries,
        );

        // 2. queue the batch; one dropped here stays in its conversation's count until a later
        // status or a silence push repairs it
        if self.inner.finished_batch_tx.try_send(finished).is_err() {
            debug!("dropping a built reply SURB batch: the queue to the pipeline is full");
        }
    }

    /// Queues `order` for the builder; one dropped here stays in its conversation's count until a
    /// later status or a silence push repairs it.
    fn place_order(&self, order: BatchOrder) {
        if self.inner.order_tx.try_send(order).is_err() {
            debug!("dropping a reply SURB batch order: the builder's queue is full");
        }
    }

    #[expect(clippy::unwrap_used)]
    fn lock_store(&self) -> MutexGuard<'_, ReplySurbStore> {
        // SAFETY: everything done under this lock is bookkeeping that cannot panic, so it cannot
        // be poisoned by our own code
        self.inner.store.lock().unwrap()
    }

    #[expect(clippy::unwrap_used)]
    fn lock_issuer(&self) -> MutexGuard<'_, ReplySurbIssuer> {
        // SAFETY: everything done under this lock is bookkeeping that cannot panic, so it cannot
        // be poisoned by our own code
        self.inner.issuer.lock().unwrap()
    }
}

/// What every handle of the controller points at. No call takes both locks.
struct ControllerInner {
    topology_accessor: LpTopologyAccessor,

    store: Mutex<ReplySurbStore>,

    issuer: Mutex<ReplySurbIssuer>,

    order_tx: Sender<BatchOrder>,

    order_rx: Receiver<BatchOrder>,

    finished_batch_tx: Sender<FinishedBatch>,

    finished_batch_rx: Receiver<FinishedBatch>,
}

/// Alice's part: the supply and the recovery material of the SURBs it issued, under one lock.
struct ReplySurbIssuer {
    supply: ReplySurbSupply,

    recovery_store: ReplySurbRecoveryStore,
}

impl ReplySurbIssuer {
    /// Alice's upkeep on a tick: follows the epoch, drops expired recovery material, and returns
    /// the batches due now.
    fn tick(&mut self, epoch: Option<EpochId>, now: Instant) -> Vec<BatchOrder> {
        // 1. tell the supply the epoch; a newer one restarts the levels and schedules the top-ups
        if let Some(epoch) = epoch {
            self.supply.update_known_epoch(epoch, now, &mut rand::rng());
        }

        // 2. drop the recovery material of the epochs whose replies can no longer arrive
        self.recovery_store
            .drop_expired(self.supply.first_recoverable_epoch(now));

        // 3. the batches the supply orders now
        self.supply.issue_batches(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::lp::reply_surbs::test_helpers::{
        BATCH_SIZE, KNOWN_EPOCH, OPENER, batch, controller, conversation, recipient, recovery,
        show_epoch, topology_showing,
    };

    #[test]
    fn a_new_epoch_reaches_the_store_and_the_supply_on_one_tick() {
        let now = Instant::now();
        let topology = topology_showing(KNOWN_EPOCH);
        let controller = controller(topology.clone(), now);

        show_epoch(&topology, KNOWN_EPOCH + 1);
        controller.tick(now);

        assert_eq!(KNOWN_EPOCH + 1, controller.lock_store().known_epoch_id());
        assert_eq!(
            KNOWN_EPOCH + 1,
            controller.lock_issuer().supply.known_epoch_id()
        );
    }

    #[test]
    fn a_ticks_orders_reach_the_builder() {
        let now = Instant::now();
        let controller = controller(topology_showing(KNOWN_EPOCH), now);

        controller.record_data_sent(recipient(1), now);
        controller.tick(now);

        let opener_batches = (OPENER / BATCH_SIZE) as u32;
        let ordered: Vec<_> = (0..opener_batches)
            .map(|_| controller.wait_for_order().unwrap().batch_number)
            .collect();
        assert_eq!((0..opener_batches).collect::<Vec<_>>(), ordered);
    }

    #[test]
    fn a_handed_back_batch_is_taken_with_its_recoveries_entered() {
        let now = Instant::now();
        let controller = controller(topology_showing(KNOWN_EPOCH), now);
        let conversation = conversation(now);

        // built in the epoch after the one the controller knows, as when the builder's topology
        // is newer than the last tick's
        controller.hand_back_batch(
            FinishedBatch {
                conversation: conversation.clone(),
                batch: batch(KNOWN_EPOCH + 1, 7, 1),
                gateway_address: SocketAddr::from(([10, 0, 0, 1], 51264)),
            },
            vec![recovery([1; 16])],
        );

        let finished = controller.take_finished_batches();
        assert_eq!(1, finished.len());
        assert_eq!(7, finished[0].batch.batch_number);

        let taken = controller.take_reply_recovery(&[1; 16]).unwrap();
        assert_eq!(conversation.sender_tag(), taken.conversation.sender_tag());
        assert_eq!(KNOWN_EPOCH + 1, taken.epoch_id);
    }
}
