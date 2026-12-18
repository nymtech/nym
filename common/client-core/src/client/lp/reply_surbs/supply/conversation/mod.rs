// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use super::{IssuedBatch, ReplySurbSupplyConfig};
use crate::client::lp::reply_surbs::{ReadyBatch, ReplySurbStatus, SurbBatch};
use activity::Activity;
use issue_window::IssueWindow;
use nym_mixnet_contract_common::EpochId;
use nym_sphinx::addressing::clients::Recipient;
use nym_sphinx::anonymous_replies::requests::AnonymousSenderTag;
use rand::{Rng, RngExt};
use silence_pushes::SilencePushes;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use stock::Stock;
use tokio::sync::mpsc;
use unredeemed::UnredeemedSurbs;

mod activity;
mod issue_window;
mod silence_pushes;
mod stock;
mod unredeemed;

/// A conversation shared by the outbound tick and the inbound workers.
#[derive(Clone)]
pub struct SharedConversation {
    inner: Arc<ConversationInner>,
}

impl SharedConversation {
    pub(super) fn new(
        recipient: Recipient,
        config: ReplySurbSupplyConfig,
        epoch_id: EpochId,
        now: Instant,
    ) -> Self {
        SharedConversation {
            inner: Arc::new(ConversationInner {
                recipient,
                sender_tag: AnonymousSenderTag::new_random(&mut rand::rng()),
                state: Mutex::new(Conversation::new(config, epoch_id, now)),
            }),
        }
    }

    pub fn recipient(&self) -> Recipient {
        self.inner.recipient
    }

    pub fn sender_tag(&self) -> AnonymousSenderTag {
        self.inner.sender_tag
    }

    pub fn is_closed(&self) -> bool {
        self.lock().activity.is_closed()
    }

    /// Records that Alice sent data in the conversation, returning its sender tag.
    pub(super) fn record_data_sent(&self, now: Instant) -> AnonymousSenderTag {
        self.lock().record_data_sent(now);
        self.sender_tag()
    }

    /// Records a reply recovered in the conversation: applies the status it carried, takes its
    /// SURB, of `surb_epoch`, off the unredeemed ones, rearms the silence pushes and counts as
    /// activity.
    pub fn record_reply(&self, status: ReplySurbStatus, surb_epoch: EpochId, now: Instant) {
        self.lock().record_reply(status, surb_epoch, now);
    }

    pub(super) fn close(&self) {
        self.lock().close();
    }

    /// Issues the batches the conversation is due now, each from one taken out of `ready_batches`.
    pub(super) fn issue_batches(
        &self,
        ready_batches: &mut mpsc::Receiver<ReadyBatch>,
        now: Instant,
    ) -> Vec<IssuedBatch> {
        let mut conversation = self.lock();
        let first_number = conversation.stock.next_batch_number();
        conversation
            .issue_due_batches(ready_batches, now)
            .into_iter()
            .zip(first_number..)
            .map(|(ready, batch_number)| self.issued_batch(ready, batch_number))
            .collect()
    }

    pub(super) fn start_epoch<R: Rng>(&self, epoch_id: EpochId, now: Instant, rng: &mut R) {
        self.lock().start_epoch(epoch_id, now, rng);
    }

    pub(super) fn cap_count_at_unredeemed(&self) {
        self.lock().cap_count_at_unredeemed();
    }

    fn issued_batch(&self, ready: ReadyBatch, batch_number: u32) -> IssuedBatch {
        IssuedBatch {
            conversation: self.clone(),
            batch: SurbBatch {
                epoch_id: ready.epoch_id,
                key_rotation_id: ready.key_rotation_id,
                batch_number,
                surbs: ready.surbs,
            },
            recoveries: ready.recoveries,
            gateway_address: ready.gateway_address,
        }
    }

    #[expect(clippy::unwrap_used)]
    fn lock(&self) -> MutexGuard<'_, Conversation> {
        // SAFETY: everything done under this lock is bookkeeping that cannot panic, so it cannot
        // be poisoned by our own code
        self.inner.state.lock().unwrap()
    }
}

/// What every handle of a conversation points at: who it is with, which never changes, and its
/// supply state, which does.
struct ConversationInner {
    recipient: Recipient,

    /// Alice's sender tag in the conversation, kept for the life of the process; it also names the
    /// conversation in the recovery store.
    sender_tag: AnonymousSenderTag,

    /// Each operation on the conversation runs wholly under this one lock.
    state: Mutex<Conversation>,
}

/// Alice's supply state for one recipient.
struct Conversation {
    config: ReplySurbSupplyConfig,

    stock: Stock,

    issue_window: IssueWindow,

    unredeemed: UnredeemedSurbs,

    /// When this epoch's top-up falls due; `None` once it has.
    top_up_due: Option<Instant>,

    /// The batches still to be issued of a top-up that fell due.
    top_up_batches_owed: usize,

    silence_pushes: SilencePushes,

    activity: Activity,
}

impl Conversation {
    fn new(config: ReplySurbSupplyConfig, epoch_id: EpochId, now: Instant) -> Self {
        Conversation {
            config,
            stock: Stock::default(),
            issue_window: IssueWindow::new(now),
            unredeemed: UnredeemedSurbs::new(epoch_id),
            top_up_due: None,
            top_up_batches_owed: 0,
            silence_pushes: SilencePushes::default(),
            activity: Activity::default(),
        }
    }

    /// Records data Alice sent, which first makes the conversation active if it was not: her first
    /// data, or her first after an idle timeout or a close.
    fn record_data_sent(&mut self, now: Instant) {
        if !self.is_active(now) {
            self.activate();
        }
        self.activity.record_data_sent(now);
        self.silence_pushes
            .record_data_sent(now, self.config.silence_push_first_wait);
    }

    fn record_reply(&mut self, status: ReplySurbStatus, surb_epoch: EpochId, now: Instant) {
        self.stock
            .apply_status(status, self.config.batch_size, self.config.ceiling);
        self.unredeemed.record_redeemed(surb_epoch);
        self.silence_pushes.record_reply(
            now,
            self.config.silence_push_first_wait,
            self.config.silence_push_run,
        );
        self.activity.record_reply(now);
    }

    /// Starts afresh as the conversation becomes active: the level raised to at least the opener,
    /// and no silence push left over from before.
    fn activate(&mut self) {
        self.raise_level_to_opener();
        self.silence_pushes = SilencePushes::default();
    }

    /// Raises the level to at least the opener; the level rule then issues what the count lacks.
    fn raise_level_to_opener(&mut self) {
        self.stock
            .raise_level(self.config.opener, self.config.ceiling);
    }

    /// Ends supply at once, dropping a pending top-up and what is still owed of one, until Alice
    /// next sends data; a pending push is held back while closed and cleared as she reopens.
    fn close(&mut self) {
        self.activity.close();
        self.top_up_due = None;
        self.top_up_batches_owed = 0;
    }

    fn is_active(&self, now: Instant) -> bool {
        self.activity.is_active(now, self.config.idle_timeout)
    }

    /// Restarts the level at the top-up size, counts the new epoch's unredeemed SURBs from zero and,
    /// if the conversation is active, draws from `rng` when its top-up falls due; what is still
    /// owed of the previous epoch's top-up is dropped.
    fn start_epoch<R: Rng>(&mut self, epoch_id: EpochId, now: Instant, rng: &mut R) {
        self.stock.restart_level(self.config.top_up_size);
        self.unredeemed.start_epoch(epoch_id);
        self.top_up_due = self.is_active(now).then(|| now + self.top_up_delay(rng));
        self.top_up_batches_owed = 0;
    }

    /// A delay drawn uniformly between zero and the top-up's maximum delay.
    fn top_up_delay<R: Rng>(&self, rng: &mut R) -> Duration {
        rng.random_range(Duration::ZERO..=self.config.top_up_max_delay)
    }

    /// Caps the count at the current epoch's unredeemed SURBs, the only ones left alive once the
    /// previous epoch's overlap has ended.
    fn cap_count_at_unredeemed(&mut self) {
        self.stock.cap_count(self.unredeemed.surbs());
    }

    /// Issues what is owed of the epoch top-up and a silence push once it is due, then what the
    /// level rule calls for, returning the ready batches taken for them in the order they were
    /// numbered; nothing while the conversation is not active.
    fn issue_due_batches(
        &mut self,
        ready_batches: &mut mpsc::Receiver<ReadyBatch>,
        now: Instant,
    ) -> Vec<ReadyBatch> {
        if !self.is_active(now) {
            return Vec::new();
        }
        self.owe_top_up_if_due(now);

        let mut issued = self.issue_owed_top_up_batches(ready_batches);
        issued.extend(self.issue_silence_push_if_due(ready_batches, now));
        issued.extend(self.issue_level_batches(ready_batches, now));
        issued
    }

    /// Owes the batches of the epoch top-up once it is due.
    fn owe_top_up_if_due(&mut self, now: Instant) {
        if !self.is_top_up_due(now) {
            return;
        }
        self.top_up_due = None;
        self.top_up_batches_owed = self.config.top_up_batches();
    }

    fn is_top_up_due(&self, now: Instant) -> bool {
        self.top_up_due.is_some_and(|due| now >= due)
    }

    /// Issues the batches still owed of the epoch top-up while one is ready, whatever the count
    /// says and outside the issue-rate cap; the rest stay owed.
    fn issue_owed_top_up_batches(
        &mut self,
        ready_batches: &mut mpsc::Receiver<ReadyBatch>,
    ) -> Vec<ReadyBatch> {
        let mut issued = Vec::new();
        while self.top_up_batches_owed > 0
            && let Some(batch) = self.issue_batch(ready_batches)
        {
            self.top_up_batches_owed -= 1;
            issued.push(batch);
        }
        issued
    }

    /// Issues a single batch once a silence push is due, whatever the count says and outside the
    /// issue-rate cap; with no batch ready the push stays due and its schedule does not move on.
    fn issue_silence_push_if_due(
        &mut self,
        ready_batches: &mut mpsc::Receiver<ReadyBatch>,
        now: Instant,
    ) -> Option<ReadyBatch> {
        if !self.silence_pushes.is_push_due(now) {
            return None;
        }
        let batch = self.issue_batch(ready_batches)?;
        self.silence_pushes
            .record_push(now, self.config.silence_push_max_wait);
        Some(batch)
    }

    /// Issues whole batches while the count is a batch below the level, the issue-rate cap allows
    /// and one is ready, each counting against the cap; what is held back is issued on a later
    /// call.
    fn issue_level_batches(
        &mut self,
        ready_batches: &mut mpsc::Receiver<ReadyBatch>,
        now: Instant,
    ) -> Vec<ReadyBatch> {
        self.issue_window.start_new_if_due(now);

        let mut issued = Vec::new();
        while self.level_calls_for_a_batch()
            && let Some(batch) = self.issue_batch(ready_batches)
        {
            self.issue_window.record(self.config.batch_size);
            issued.push(batch);
        }
        issued
    }

    /// Whether the count is a batch below the level and the issue-rate cap has room for one.
    fn level_calls_for_a_batch(&self) -> bool {
        let batch_size = self.config.batch_size;
        self.stock.is_a_batch_below_level(batch_size)
            && self
                .issue_window
                .has_room_for(batch_size, self.config.issue_rate_cap)
    }

    /// Takes a ready batch, gives it the next number and counts its SURBs, as on their way to Bob
    /// and as unredeemed; with none ready nothing is numbered or counted.
    fn issue_batch(
        &mut self,
        ready_batches: &mut mpsc::Receiver<ReadyBatch>,
    ) -> Option<ReadyBatch> {
        let ready = self.take_ready_batch(ready_batches)?;
        self.unredeemed.record_issued(self.config.batch_size);
        self.stock.issue_batch(self.config.batch_size);
        Some(ready)
    }

    /// Takes the next ready batch that is not of an epoch older than the one the supply knows,
    /// discarding the older ones before it.
    fn take_ready_batch(
        &self,
        ready_batches: &mut mpsc::Receiver<ReadyBatch>,
    ) -> Option<ReadyBatch> {
        loop {
            let ready = ready_batches.try_recv().ok()?;
            if ready.epoch_id >= self.unredeemed.epoch_id() {
                return Some(ready);
            }
        }
    }
}
