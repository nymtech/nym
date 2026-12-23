// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! Both sides' reply SURB state behind one handle, on a client and on a provider alike.

use super::holding_queue::{HoldingQueue, ReplyPacket, ReplyWithSurb};
use super::recovery::{ReplySurbRecoveryStore, TakenRecovery};
use super::store::{ReplySurbStore, ReplySurbStoreConfig};
use super::supply::{ReplySurbSupply, ReplySurbSupplyConfig, SharedConversation};
use super::{ReadyBatch, SurbBatch};
use crate::client::lp::constants::REPLY_SURB_UPKEEP_INTERVAL;
use crate::client::topology_control::LpTopologyAccessor;
use nym_mixnet_contract_common::EpochId;
use nym_sphinx::SURBIdentifier;
use nym_sphinx::addressing::clients::Recipient;
use nym_sphinx::anonymous_replies::requests::AnonymousSenderTag;
use nym_topology::NymTopologyError;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;
use tokio::sync::mpsc;
use tokio::time::{MissedTickBehavior, interval};

/// A batch issued to a conversation, its recovery material entered, ready to leave for the
/// conversation's recipient.
pub struct FinishedBatch {
    pub conversation: SharedConversation,

    pub batch: SurbBatch,

    /// The data address of the main gateway, which every batch leaves through, as it was when
    /// the batch's SURBs were built.
    pub gateway_address: SocketAddr,
}

/// Bob's store, and Alice's supply and recovery material with the buffer of ready batches she
/// issues from. The one reader of the epoch; a provider's supply stays empty.
#[derive(Clone)]
pub struct ReplySurbController {
    inner: Arc<ControllerInner>,
}

impl ReplySurbController {
    /// A controller in the epoch the LP view shows, failing when it shows none, with the sending
    /// end of its buffer of ready batches: the builder's on a client, dropped on a provider. The
    /// buffer closes once every handle to the controller is gone.
    pub fn new(
        store_config: ReplySurbStoreConfig,
        supply_config: ReplySurbSupplyConfig,
        topology_accessor: LpTopologyAccessor,
        now: Instant,
    ) -> Result<(Self, mpsc::Sender<ReadyBatch>), NymTopologyError> {
        let epoch = topology_accessor
            .current_epoch_id()
            .ok_or(NymTopologyError::EmptyNetworkTopology)?;
        let (ready_batch_tx, ready_batches) = mpsc::channel(supply_config.top_up_batches());

        let controller = ReplySurbController {
            inner: Arc::new(ControllerInner {
                topology_accessor,
                store: Mutex::new(ReplySurbStore::new(store_config, epoch, now)),
                issuer: Mutex::new(ReplySurbIssuer {
                    supply: ReplySurbSupply::new(supply_config, epoch, now),
                    recovery_store: ReplySurbRecoveryStore::default(),
                    ready_batches,
                }),
            }),
        };
        Ok((controller, ready_batch_tx))
    }

    /// Does the upkeep every [`REPLY_SURB_UPKEEP_INTERVAL`], for as long as the task running it
    /// lives; that task's handle keeps the buffer of ready batches open like any other.
    pub async fn run_upkeep(self) {
        let mut upkeep_interval = interval(REPLY_SURB_UPKEEP_INTERVAL);
        upkeep_interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            let now: Instant = upkeep_interval.tick().await.into();
            self.tick(now);
        }
    }

    /// The upkeep: tells both sides the epoch the view shows, which an empty view leaves as they
    /// know it, and does Alice's.
    pub fn tick(&self, now: Instant) {
        let epoch = self.inner.topology_accessor.current_epoch_id();

        // 1. tell the store the epoch; a newer one drops the piles no longer used
        if let Some(epoch) = epoch {
            self.lock_store().update_known_epoch(epoch, now);
        }

        // 2. Alice's upkeep under her one lock
        self.lock_issuer().tick(epoch, now);
    }

    /// The call the payload framing stage makes on its first call of a tick: issues the batches
    /// due now, each from a ready one, with their recovery material entered before they are
    /// returned, so no reply arrives ahead of its entry. A provider's supply issues none.
    pub fn issue_batches(&self, now: Instant) -> Vec<FinishedBatch> {
        self.lock_issuer().issue_batches(now)
    }

    /// Takes a SURB for `packet` to `tag`, or holds the packet in `queue` until one arrives.
    pub fn take_or_hold(
        &self,
        queue: &mut HoldingQueue,
        tag: AnonymousSenderTag,
        packet: ReplyPacket,
        now: Instant,
    ) -> Option<ReplyWithSurb> {
        queue.take_or_hold(&mut self.lock_store(), tag, packet, now)
    }

    /// The packets held in `queue` that SURBs have since arrived for; those held too long are
    /// dropped.
    pub fn release_held(&self, queue: &mut HoldingQueue, now: Instant) -> Vec<ReplyWithSurb> {
        queue.release(&mut self.lock_store(), now)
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
}

/// Alice's part: the supply, the recovery material of the SURBs it issued and the buffer of ready
/// batches it issues from, under one lock.
struct ReplySurbIssuer {
    supply: ReplySurbSupply,

    recovery_store: ReplySurbRecoveryStore,

    /// The buffer's only receiving end; the builder keeps the buffer full, and nothing fills a
    /// provider's.
    ready_batches: mpsc::Receiver<ReadyBatch>,
}

impl ReplySurbIssuer {
    /// Alice's upkeep on a tick: follows the epoch and drops expired recovery material.
    fn tick(&mut self, epoch: Option<EpochId>, now: Instant) {
        // 1. tell the supply the epoch; a newer one restarts the levels and schedules the top-ups
        if let Some(epoch) = epoch {
            self.supply.update_known_epoch(epoch, now, &mut rand::rng());
        }

        // 2. drop the recovery material of the epochs whose replies can no longer arrive
        self.recovery_store
            .drop_expired(self.supply.first_recoverable_epoch(now));
    }

    /// Issues the batches the supply is due now, from the buffer, and enters the recovery material
    /// of each, under the epoch it was built in.
    fn issue_batches(&mut self, now: Instant) -> Vec<FinishedBatch> {
        let mut finished = Vec::new();
        for issued in self.supply.issue_batches(&mut self.ready_batches, now) {
            self.recovery_store.insert_batch(
                &issued.conversation,
                issued.batch.epoch_id,
                issued.recoveries,
            );
            finished.push(FinishedBatch {
                conversation: issued.conversation,
                batch: issued.batch,
                gateway_address: issued.gateway_address,
            });
        }
        finished
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::lp::reply_surbs::test_helpers::{
        KNOWN_EPOCH, controller, ready_batch, recipient, show_epoch, topology_showing,
    };

    #[test]
    fn a_new_epoch_reaches_the_store_and_the_supply_on_one_tick() {
        let now = Instant::now();
        let topology = topology_showing(KNOWN_EPOCH);
        let (controller, _ready_batch_tx) = controller(topology.clone(), now);

        show_epoch(&topology, KNOWN_EPOCH + 1);
        controller.tick(now);

        assert_eq!(KNOWN_EPOCH + 1, controller.lock_store().known_epoch_id());
        assert_eq!(
            KNOWN_EPOCH + 1,
            controller.lock_issuer().supply.known_epoch_id()
        );
    }

    #[test]
    fn an_issued_batch_is_returned_with_its_recoveries_entered() {
        let now = Instant::now();
        let (controller, ready_batch_tx) = controller(topology_showing(KNOWN_EPOCH), now);
        let sender_tag = controller.record_data_sent(recipient(1), now);

        // the one batch ready was built in the epoch after the one the controller knows, as when
        // the builder's topology is newer than the last tick's
        let ready = ready_batch(KNOWN_EPOCH + 1, vec![[1; 16], [2; 16]]);
        let gateway_address = ready.gateway_address;
        ready_batch_tx.try_send(ready).unwrap();

        let finished = controller.issue_batches(now);
        assert_eq!(1, finished.len());
        assert_eq!(0, finished[0].batch.batch_number);
        assert_eq!(sender_tag, finished[0].conversation.sender_tag());
        assert_eq!(gateway_address, finished[0].gateway_address);

        // entered under the epoch the batch was built in, for the conversation it was issued to
        let taken = controller.take_reply_recovery(&[2; 16]).unwrap();
        assert_eq!(sender_tag, taken.conversation.sender_tag());
        assert_eq!(KNOWN_EPOCH + 1, taken.epoch_id);
    }
}
