// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use super::known_epoch::KnownEpoch;
use super::{ReadyBatch, SurbBatch};
use nym_mixnet_contract_common::EpochId;
use nym_sphinx::SurbReplyRecovery;
use nym_sphinx::addressing::clients::Recipient;
use nym_sphinx::anonymous_replies::requests::AnonymousSenderTag;
use rand::Rng;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

pub use conversation::SharedConversation;

mod conversation;

/// Alice's supply values, the same for every conversation.
#[derive(Clone, Copy)]
pub struct ReplySurbSupplyConfig {
    /// SURBs in every batch.
    pub batch_size: usize,

    /// The highest a status can raise a conversation's level to.
    pub ceiling: usize,

    /// The most SURBs the level rule issues to one conversation in a second.
    pub issue_rate_cap: usize,

    /// The level a conversation is raised to at least when it becomes active, in SURBs.
    pub opener: usize,

    /// The SURBs each conversation is sent once per epoch, whatever its count says; also the level
    /// it restarts at.
    pub top_up_size: usize,

    /// The top-up goes out after a delay drawn uniformly between zero and this.
    pub top_up_max_delay: Duration,

    /// How long Bob's silence lasts before the first push.
    pub silence_push_first_wait: Duration,

    /// The wait between pushes doubles up to this.
    pub silence_push_max_wait: Duration,

    /// The pushes made once replies have stopped, before giving up.
    pub silence_push_run: usize,

    /// How long a conversation stays supplied after either side last used it.
    pub idle_timeout: Duration,
}

impl ReplySurbSupplyConfig {
    /// About 256 reply packets a round trip plus one batch in transit, rounded up to whole
    /// batches when the configs are built. Once KCP is wired in, its windows are sized to match.
    pub const DEFAULT_CEILING: usize = 264;

    pub const DEFAULT_OPENER_BATCHES: usize = 3;

    pub const DEFAULT_TOP_UP_MAX_DELAY: Duration = Duration::from_secs(5 * 60);

    pub const DEFAULT_SILENCE_PUSH_FIRST_WAIT: Duration = Duration::from_secs(10);

    pub const DEFAULT_SILENCE_PUSH_MAX_WAIT: Duration = Duration::from_secs(60);

    pub const DEFAULT_SILENCE_PUSH_RUN: usize = 5;

    /// One epoch.
    pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(60 * 60);

    /// The batches one epoch top-up takes.
    pub fn top_up_batches(&self) -> usize {
        self.top_up_size.div_ceil(self.batch_size)
    }
}

/// A batch the supply has issued, numbered and counted, with the conversation it is for, which
/// names its recipient and the sender tag the batch travels with.
pub struct IssuedBatch {
    pub conversation: SharedConversation,

    pub batch: SurbBatch,

    /// The recovery material of the batch's SURBs.
    pub recoveries: Vec<SurbReplyRecovery>,

    /// The gateway address its ready batch named.
    pub gateway_address: SocketAddr,
}

/// The SURBs Alice supplies to the recipients she writes to, one conversation per recipient.
pub struct ReplySurbSupply {
    config: ReplySurbSupplyConfig,

    known_epoch: KnownEpoch,

    /// Whether an epoch change is still to be followed by the cap on the counts.
    count_cap_pending: bool,

    conversations: HashMap<Recipient, SharedConversation>,
}

impl ReplySurbSupply {
    pub fn new(config: ReplySurbSupplyConfig, epoch: EpochId, now: Instant) -> Self {
        ReplySurbSupply {
            config,
            known_epoch: KnownEpoch::new(epoch, now),
            count_cap_pending: false,
            conversations: HashMap::new(),
        }
    }

    /// Records that Alice sent data to `recipient`, starting the conversation on the first call,
    /// and returns the sender tag the data goes out with.
    pub fn record_data_sent(&mut self, recipient: Recipient, now: Instant) -> AnonymousSenderTag {
        self.conversations
            .entry(recipient)
            .or_insert_with(|| {
                SharedConversation::new(recipient, self.config, self.known_epoch.id(), now)
            })
            .record_data_sent(now)
    }

    /// Closes the conversation with `recipient`: nothing more is issued to it until Alice next sends
    /// data to it.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the explicit close is a follow-up (design.md, Follow-ups); only the tests close a conversation today"
        )
    )]
    pub fn close_conversation(&self, recipient: Recipient) {
        if let Some(conversation) = self.conversations.get(&recipient) {
            conversation.close();
        }
    }

    /// The oldest epoch whose replies can still arrive; recovery entries of older epochs are
    /// expired.
    pub fn first_recoverable_epoch(&self, now: Instant) -> EpochId {
        self.known_epoch.first_recoverable(now)
    }

    /// Records the epoch the caller's topology shows. A newer epoch restarts every conversation's
    /// level and schedules its top-up after a delay drawn from `rng`; once the previous epoch's
    /// replies can no longer arrive, every count is capped at what the current epoch can back.
    pub fn update_known_epoch<R: Rng>(&mut self, epoch: EpochId, now: Instant, rng: &mut R) {
        if self.known_epoch.advance(epoch, now) {
            self.start_epoch(epoch, now, rng);
        }
        if self.is_count_cap_due(now) {
            self.cap_counts_at_unredeemed();
        }
    }

    /// Issues the batches every conversation is due now, each from one taken out of
    /// `ready_batches`; a batch that finds none ready is due again on the next call.
    pub fn issue_batches(
        &self,
        ready_batches: &mut mpsc::Receiver<ReadyBatch>,
        now: Instant,
    ) -> Vec<IssuedBatch> {
        self.conversations
            .values()
            .flat_map(|conversation| conversation.issue_batches(ready_batches, now))
            .collect()
    }

    fn start_epoch<R: Rng>(&mut self, epoch: EpochId, now: Instant, rng: &mut R) {
        self.count_cap_pending = true;
        for conversation in self.conversations.values() {
            conversation.start_epoch(epoch, now, rng);
        }
    }

    fn is_count_cap_due(&self, now: Instant) -> bool {
        self.count_cap_pending && self.known_epoch.first_recoverable(now) == self.known_epoch.id()
    }

    fn cap_counts_at_unredeemed(&mut self) {
        for conversation in self.conversations.values() {
            conversation.cap_count_at_unredeemed();
        }
        self.count_cap_pending = false;
    }
}

#[cfg(test)]
impl ReplySurbSupply {
    pub(super) fn known_epoch_id(&self) -> EpochId {
        self.known_epoch.id()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::lp::constants::REPLY_SURB_EPOCH_OVERLAP;
    use crate::client::lp::reply_surbs::test_helpers::{
        BATCH_SIZE, CEILING, KNOWN_EPOCH, OPENER, SILENCE_PUSH_FIRST_WAIT, TOP_UP_MAX_DELAY,
        TOP_UP_SIZE, ready_batch, ready_batches, recipient, status, supply, supply_without_pushes,
    };
    use nym_test_utils::helpers::deterministic_rng;

    /// More ready batches than any of these tests issues in one epoch.
    const PLENTY: usize = 3 * CEILING / BATCH_SIZE;

    #[test]
    fn a_bob_claiming_an_empty_stock_gets_one_ceiling_a_window_and_the_rest_later() {
        let start = Instant::now();
        let mut supply = supply(start);
        let mut ready = ready_batches(PLENTY, KNOWN_EPOCH);
        supply.record_data_sent(recipient(1), start);
        let opener = supply.issue_batches(&mut ready, start);
        let conversation = opener[0].conversation.clone();

        // every reply claims nothing held, more than the ceiling wanted, and the latest batch
        let mut issued = opener.len();
        for _ in 0..10 {
            let latest = issued as u32 - 1;
            conversation.record_reply(status(0, 300, latest), KNOWN_EPOCH, start);
            issued += supply.issue_batches(&mut ready, start).len();
        }
        assert_eq!(CEILING / BATCH_SIZE, issued);

        // the next window issues again without a new status, and only up to the ceiling
        let next_window = start + Duration::from_secs(1);
        assert_eq!(
            CEILING / BATCH_SIZE,
            supply.issue_batches(&mut ready, next_window).len()
        );
        assert!(
            supply
                .issue_batches(&mut ready, next_window + Duration::from_secs(1))
                .is_empty()
        );
    }

    #[test]
    fn the_count_is_capped_at_the_new_epochs_unredeemed_surbs_once_the_overlap_ends() {
        let start = Instant::now();
        let mut supply = supply_without_pushes(start);
        let mut ready = ready_batches(PLENTY, KNOWN_EPOCH);
        supply.record_data_sent(recipient(1), start);
        let opener = supply.issue_batches(&mut ready, start);
        let conversation = opener[0].conversation.clone();
        // ramp to the ceiling, all in the old epoch
        let latest = opener.last().unwrap().batch.batch_number;
        let wanted = (CEILING - OPENER) as u16;
        conversation.record_reply(status(OPENER as u16, wanted, latest), KNOWN_EPOCH, start);
        supply.issue_batches(&mut ready, start);

        let epoch_change = start + Duration::from_secs(60);
        supply.update_known_epoch(KNOWN_EPOCH + 1, epoch_change, &mut deterministic_rng());
        let mut ready = ready_batches(PLENTY, KNOWN_EPOCH + 1);
        let top_up = supply.issue_batches(&mut ready, epoch_change + TOP_UP_MAX_DELAY);

        // a batch's worth of replies on SURBs of each epoch: Bob holds 200 over both piles and asks
        // for more
        let reply = epoch_change + Duration::from_secs(6 * 60);
        let latest = top_up.last().unwrap().batch.batch_number;
        for surb_epoch in [KNOWN_EPOCH, KNOWN_EPOCH + 1] {
            for _ in 0..BATCH_SIZE {
                conversation.record_reply(status(200, 100, latest), surb_epoch, reply);
            }
        }
        let refill = supply.issue_batches(&mut ready, reply).len();
        // only the replies on new-epoch SURBs redeemed any of the new epoch's
        let new_epoch_unredeemed = TOP_UP_SIZE + refill * BATCH_SIZE - BATCH_SIZE;

        // within the overlap and its minute the old SURBs still count
        let overlap_end = epoch_change + REPLY_SURB_EPOCH_OVERLAP + Duration::from_secs(60);
        let just_before = overlap_end - Duration::from_secs(1);
        supply.update_known_epoch(KNOWN_EPOCH + 1, just_before, &mut deterministic_rng());
        assert!(supply.issue_batches(&mut ready, just_before).is_empty());

        // after it the count is what the new epoch backs, and the level rule refills the rest
        supply.update_known_epoch(KNOWN_EPOCH + 1, overlap_end, &mut deterministic_rng());
        assert_eq!(
            (CEILING - new_epoch_unredeemed) / BATCH_SIZE,
            supply.issue_batches(&mut ready, overlap_end).len()
        );
    }

    #[test]
    fn an_epoch_change_tops_up_an_active_conversation_at_a_full_count_but_not_an_idle_one() {
        let start = Instant::now();
        let mut supply = supply_without_pushes(start);
        let mut ready = ready_batches(PLENTY, KNOWN_EPOCH);
        // used once, then idle past the timeout
        supply.record_data_sent(recipient(2), start);
        supply.issue_batches(&mut ready, start);

        let later = start + Duration::from_secs(2 * 60 * 60);
        let active_tag = supply.record_data_sent(recipient(1), later);
        let opener = supply.issue_batches(&mut ready, later);
        let conversation = opener[0].conversation.clone();
        let latest = opener.last().unwrap().batch.batch_number;
        let wanted = (CEILING - OPENER) as u16;
        conversation.record_reply(status(OPENER as u16, wanted, latest), KNOWN_EPOCH, later);
        supply.issue_batches(&mut ready, later);

        let epoch_change = later + Duration::from_secs(60);
        supply.update_known_epoch(KNOWN_EPOCH + 1, epoch_change, &mut deterministic_rng());
        let mut ready = ready_batches(PLENTY, KNOWN_EPOCH + 1);
        let top_up = supply.issue_batches(&mut ready, epoch_change + TOP_UP_MAX_DELAY);
        assert_eq!(TOP_UP_SIZE / BATCH_SIZE, top_up.len());
        assert!(
            top_up
                .iter()
                .all(|issued| issued.conversation.sender_tag() == active_tag)
        );

        // the level restarted at the top-up size: a status reporting nothing held refills only that
        // far
        let reply = epoch_change + Duration::from_secs(6 * 60);
        let latest = top_up.last().unwrap().batch.batch_number;
        conversation.record_reply(status(0, 0, latest), KNOWN_EPOCH + 1, reply);
        assert_eq!(
            TOP_UP_SIZE / BATCH_SIZE,
            supply.issue_batches(&mut ready, reply).len()
        );
    }

    #[test]
    fn a_close_drops_what_is_pending_and_reopening_supplies_only_what_the_count_lacks() {
        let start = Instant::now();
        let mut supply = supply(start);
        let mut ready = ready_batches(PLENTY, KNOWN_EPOCH);
        let bob = recipient(1);
        supply.record_data_sent(bob, start);
        assert_eq!(
            OPENER / BATCH_SIZE,
            supply.issue_batches(&mut ready, start).len()
        );

        // reopening while the count still covers the opener issues nothing
        supply.close_conversation(bob);
        let reopened = start + Duration::from_secs(2);
        supply.record_data_sent(bob, reopened);
        assert!(supply.issue_batches(&mut ready, reopened).is_empty());

        // an epoch top-up and a silence push pending at a close are never sent
        let epoch_change = reopened + Duration::from_secs(1);
        supply.update_known_epoch(KNOWN_EPOCH + 1, epoch_change, &mut deterministic_rng());
        let mut ready = ready_batches(PLENTY, KNOWN_EPOCH + 1);
        supply.close_conversation(bob);
        let past_both = epoch_change + TOP_UP_MAX_DELAY + Duration::from_secs(60);
        assert!(supply.issue_batches(&mut ready, past_both).is_empty());

        // writing again refills only up to the level the epoch change restarted
        supply.record_data_sent(bob, past_both);
        assert_eq!(
            (TOP_UP_SIZE - OPENER) / BATCH_SIZE,
            supply.issue_batches(&mut ready, past_both).len()
        );

        // and the silence pushes count from that message: one batch after the first wait, though
        // the count is at the level
        let first_push = past_both + SILENCE_PUSH_FIRST_WAIT;
        assert_eq!(1, supply.issue_batches(&mut ready, first_push).len());
    }

    #[test]
    fn a_batch_with_none_ready_is_not_numbered_and_is_issued_once_one_is() {
        let start = Instant::now();
        let mut supply = supply_without_pushes(start);
        supply.record_data_sent(recipient(1), start);

        // the opener is due and nothing is ready
        let mut none_ready = ready_batches(0, KNOWN_EPOCH);
        assert!(supply.issue_batches(&mut none_ready, start).is_empty());

        // two become ready: they take the first two numbers, so none was given out meanwhile
        let later = start + Duration::from_millis(1);
        let numbers = |issued: Vec<IssuedBatch>| -> Vec<u32> {
            issued
                .into_iter()
                .map(|issued| issued.batch.batch_number)
                .collect()
        };
        let mut two_ready = ready_batches(2, KNOWN_EPOCH);
        assert_eq!(
            vec![0, 1],
            numbers(supply.issue_batches(&mut two_ready, later))
        );

        // and the rest of the opener follows once it is ready, with no new status
        let mut ready = ready_batches(PLENTY, KNOWN_EPOCH);
        assert_eq!(vec![2], numbers(supply.issue_batches(&mut ready, later)));
    }

    #[test]
    fn a_silence_push_with_none_ready_goes_out_once_one_is_and_counts_its_wait_from_then() {
        let start = Instant::now();
        let mut supply = supply(start);
        let mut ready = ready_batches(PLENTY, KNOWN_EPOCH);
        supply.record_data_sent(recipient(1), start);
        supply.issue_batches(&mut ready, start);

        // the push is due and nothing is ready, then and a second later
        let due = start + SILENCE_PUSH_FIRST_WAIT;
        let mut none_ready = ready_batches(0, KNOWN_EPOCH);
        assert!(supply.issue_batches(&mut none_ready, due).is_empty());
        let still_due = due + Duration::from_secs(1);
        assert!(supply.issue_batches(&mut none_ready, still_due).is_empty());

        // it goes out as soon as one is ready
        let sent = due + Duration::from_secs(2);
        assert_eq!(1, supply.issue_batches(&mut ready, sent).len());

        // and the doubled wait runs from when it went out, not from when it fell due
        let next = sent + 2 * SILENCE_PUSH_FIRST_WAIT;
        let just_before = next - Duration::from_secs(1);
        assert!(supply.issue_batches(&mut ready, just_before).is_empty());
        assert_eq!(1, supply.issue_batches(&mut ready, next).len());
    }

    #[test]
    fn a_top_up_that_finds_too_few_ready_is_finished_over_later_calls() {
        let start = Instant::now();
        let mut supply = supply_without_pushes(start);
        let mut ready = ready_batches(PLENTY, KNOWN_EPOCH);
        supply.record_data_sent(recipient(1), start);
        let opener = supply.issue_batches(&mut ready, start);
        let conversation = opener[0].conversation.clone();
        // ramp to the ceiling, so that after the epoch change only the top-up is due
        let latest = opener.last().unwrap().batch.batch_number;
        let wanted = (CEILING - OPENER) as u16;
        conversation.record_reply(status(OPENER as u16, wanted, latest), KNOWN_EPOCH, start);
        supply.issue_batches(&mut ready, start);

        let epoch_change = start + Duration::from_secs(60);
        supply.update_known_epoch(KNOWN_EPOCH + 1, epoch_change, &mut deterministic_rng());
        let top_up_due = epoch_change + TOP_UP_MAX_DELAY;

        // four are ready when it falls due, then none, then plenty
        let mut four_ready = ready_batches(4, KNOWN_EPOCH + 1);
        assert_eq!(4, supply.issue_batches(&mut four_ready, top_up_due).len());
        let later = top_up_due + Duration::from_millis(1);
        assert!(supply.issue_batches(&mut four_ready, later).is_empty());

        let mut ready = ready_batches(PLENTY, KNOWN_EPOCH + 1);
        let rest = TOP_UP_SIZE / BATCH_SIZE - 4;
        assert_eq!(rest, supply.issue_batches(&mut ready, later).len());

        // the whole top-up went out, once
        let after = later + Duration::from_millis(1);
        assert!(supply.issue_batches(&mut ready, after).is_empty());
    }

    #[test]
    fn what_a_top_up_still_owes_is_dropped_when_the_next_epoch_starts() {
        let start = Instant::now();
        let mut supply = supply_without_pushes(start);
        let mut ready = ready_batches(PLENTY, KNOWN_EPOCH);
        supply.record_data_sent(recipient(1), start);
        let opener = supply.issue_batches(&mut ready, start);
        let conversation = opener[0].conversation.clone();
        // ramp to the ceiling, so that after the epoch change only the top-up is due
        let latest = opener.last().unwrap().batch.batch_number;
        let wanted = (CEILING - OPENER) as u16;
        conversation.record_reply(status(OPENER as u16, wanted, latest), KNOWN_EPOCH, start);
        supply.issue_batches(&mut ready, start);

        let epoch_change = start + Duration::from_secs(60);
        supply.update_known_epoch(KNOWN_EPOCH + 1, epoch_change, &mut deterministic_rng());
        let top_up_due = epoch_change + TOP_UP_MAX_DELAY;

        // four are ready when it falls due
        let mut four_ready = ready_batches(4, KNOWN_EPOCH + 1);
        assert_eq!(4, supply.issue_batches(&mut four_ready, top_up_due).len());

        // the next epoch starts with seven still owed: they are dropped, and that epoch's own
        // top-up waits for its delay
        supply.update_known_epoch(KNOWN_EPOCH + 2, top_up_due, &mut deterministic_rng());
        let mut ready = ready_batches(PLENTY, KNOWN_EPOCH + 2);
        assert!(supply.issue_batches(&mut ready, top_up_due).is_empty());
    }

    #[test]
    fn a_ready_batch_of_an_older_epoch_is_discarded_and_not_issued() {
        let start = Instant::now();
        let mut supply = supply_without_pushes(start);
        supply.record_data_sent(recipient(1), start);
        supply.update_known_epoch(KNOWN_EPOCH + 1, start, &mut deterministic_rng());

        // two built before the change are ready ahead of one built after it
        let (ready_batch_tx, mut ready) = mpsc::channel(3);
        for epoch_id in [KNOWN_EPOCH, KNOWN_EPOCH, KNOWN_EPOCH + 1] {
            ready_batch_tx
                .try_send(ready_batch(epoch_id, vec![[0; 16]; BATCH_SIZE]))
                .unwrap();
        }

        let issued = supply.issue_batches(&mut ready, start);
        assert_eq!(1, issued.len());
        assert_eq!(KNOWN_EPOCH + 1, issued[0].batch.epoch_id);
        assert_eq!(0, issued[0].batch.batch_number);

        // the older two are gone from the buffer, not left for a later call
        assert!(ready.try_recv().is_err());
    }
}
