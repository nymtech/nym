// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use super::known_epoch::KnownEpoch;
use super::{ReplySurbStatus, SurbBatch};
use nym_mixnet_contract_common::{EpochId, KeyRotationId};
use nym_sphinx::anonymous_replies::LpReplySurb;
use nym_sphinx::anonymous_replies::requests::AnonymousSenderTag;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;
use tag::TagSurbs;
use tracing::debug;

mod tag;

#[derive(Clone, Copy)]
pub struct ReplySurbStoreConfig {
    /// While a tag's current pile holds fewer SURBs than this, its previous pile is kept as a
    /// fallback.
    pub low_threshold: usize,

    /// The most SURBs held for one tag; the excess is dropped from the previous pile first.
    pub per_tag_cap: usize,

    /// The most bytes of SURBs held over every tag; over it, the least recently active tag is
    /// evicted whole.
    pub byte_cap: usize,
}

/// A SURB taken for one reply packet, with what that packet carries and is framed with.
pub struct TakenReplySurb {
    pub surb: LpReplySurb,

    /// The key rotation the reply is framed with.
    pub key_rotation_id: KeyRotationId,

    pub status: ReplySurbStatus,
}

/// The reply SURBs held for the senders this side replies to, per sender tag.
pub struct ReplySurbStore {
    config: ReplySurbStoreConfig,

    /// `None` until the caller's topology has shown an epoch.
    known_epoch: Option<KnownEpoch>,

    tags: HashMap<AnonymousSenderTag, TagSurbs>,

    /// SURBs held over every tag.
    held_surbs: usize,
}

impl ReplySurbStore {
    pub fn new(config: ReplySurbStoreConfig) -> Self {
        ReplySurbStore {
            config,
            known_epoch: None,
            tags: HashMap::new(),
            held_surbs: 0,
        }
    }

    /// Records the epoch the caller's topology shows. A newer epoch drops every tag's unused
    /// piles and forgets the tags left with none.
    pub fn update_known_epoch(&mut self, epoch: EpochId, now: Instant) {
        let Some(known_epoch) = self.known_epoch.as_mut() else {
            self.known_epoch = Some(KnownEpoch::new(epoch, now));
            return;
        };
        if known_epoch.advance(epoch, now) {
            self.drop_unused_piles(now);
        }
    }

    /// Files `batch` under `tag`, refusing one whose epoch is more than one above the known epoch,
    /// and any batch while no epoch is known.
    pub fn file_batch(&mut self, tag: AnonymousSenderTag, batch: SurbBatch, now: Instant) {
        let Some(known_epoch) = self.known_epoch.as_ref() else {
            debug!(
                "refusing a reply SURB batch for epoch {} while no epoch is known",
                batch.epoch_id
            );
            return;
        };
        if known_epoch.is_too_far_ahead(batch.epoch_id) {
            debug!(
                "refusing a reply SURB batch for epoch {} while the known epoch is {}",
                batch.epoch_id,
                known_epoch.id()
            );
            return;
        }

        let tag_surbs = self
            .tags
            .entry(tag)
            .or_insert_with(|| TagSurbs::new(batch.batch_number, now));
        let held_before = tag_surbs.available();
        tag_surbs.file_batch(batch, now);
        tag_surbs.drop_unused_piles(known_epoch, self.config.low_threshold, now);
        tag_surbs.drop_over_per_tag_cap(self.config.per_tag_cap);
        self.held_surbs = self.held_surbs + tag_surbs.available() - held_before;

        self.evict_over_byte_cap();
    }

    /// Takes a SURB for one reply packet to `tag`, current pile first, with the status it carries.
    /// `waiting` is how many other reply packets still wait for the tag once this one leaves.
    pub fn take_surb(
        &mut self,
        tag: AnonymousSenderTag,
        waiting: usize,
        now: Instant,
    ) -> Option<TakenReplySurb> {
        let known_epoch = self.known_epoch.as_ref()?;
        let tag_surbs = self.tags.get_mut(&tag)?;
        let held_before = tag_surbs.available();
        tag_surbs.drop_unused_piles(known_epoch, self.config.low_threshold, now);
        let taken = tag_surbs.take_surb(&self.config, waiting, now);
        // pruning may have dropped a pile even when no SURB is taken
        self.held_surbs = self.held_surbs + tag_surbs.available() - held_before;
        taken
    }

    /// Drops every tag's unused piles and forgets the tags left with none.
    fn drop_unused_piles(&mut self, now: Instant) {
        let Some(known_epoch) = self.known_epoch.as_ref() else {
            return;
        };
        self.tags.retain(|_, tag_surbs| {
            tag_surbs.drop_unused_piles(known_epoch, self.config.low_threshold, now);
            tag_surbs.has_pile()
        });
        self.held_surbs = self.tags.values().map(TagSurbs::available).sum();
    }

    /// Evicts the least recently active tag, whole, while the SURBs held exceed the byte cap.
    fn evict_over_byte_cap(&mut self) {
        while self.is_over_byte_cap() {
            let Some(tag) = self.least_recently_active_tag() else {
                return;
            };
            self.evict(tag);
        }
    }

    fn is_over_byte_cap(&self) -> bool {
        self.held_surbs * LpReplySurb::SIZE > self.config.byte_cap
    }

    /// The least recently active tag among those holding SURBs.
    fn least_recently_active_tag(&self) -> Option<AnonymousSenderTag> {
        self.tags
            .iter()
            .filter(|(_, tag_surbs)| tag_surbs.available() > 0)
            .min_by_key(|(_, tag_surbs)| tag_surbs.last_active)
            .map(|(tag, _)| *tag)
    }

    /// Forgets `tag` and what is held for it.
    fn evict(&mut self, tag: AnonymousSenderTag) {
        if let Some(evicted) = self.tags.remove(&tag) {
            self.held_surbs -= evicted.available();
        }
    }
}

/// The store, shared by the outbound side that takes SURBs and the inbound workers that file them.
#[derive(Clone)]
pub struct SharedReplySurbStore {
    inner: Arc<Mutex<ReplySurbStore>>,
}

impl SharedReplySurbStore {
    pub fn new(config: ReplySurbStoreConfig) -> Self {
        SharedReplySurbStore {
            inner: Arc::new(Mutex::new(ReplySurbStore::new(config))),
        }
    }

    /// Files `batch` under `tag`, against the epoch the store was last told.
    pub fn file_batch(&self, tag: AnonymousSenderTag, batch: SurbBatch, now: Instant) {
        self.lock().file_batch(tag, batch, now);
    }

    #[expect(clippy::unwrap_used)]
    pub(crate) fn lock(&self) -> MutexGuard<'_, ReplySurbStore> {
        // SAFETY: everything done under this lock is bookkeeping that cannot panic, so it cannot
        // be poisoned by our own code
        self.inner.lock().unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::lp::constants::REPLY_SURB_EPOCH_OVERLAP;
    use crate::client::lp::reply_surbs::test_helpers::{
        KNOWN_EPOCH, LOW_THRESHOLD, PER_TAG_CAP, batch, store, store_with_byte_cap,
        store_without_an_epoch, tag,
    };
    use std::time::Duration;
    use tag::NEWER_EPOCH_CUTOFF;

    #[test]
    fn surbs_are_filed_under_their_tag_and_epoch() {
        let now = Instant::now();
        let mut store = store(now);
        store.file_batch(tag(1), batch(4, 1, 2), now);
        store.file_batch(tag(1), batch(5, 2, 3), now);

        assert_eq!(vec![4, 5], epochs(&store, tag(1)));
        assert_eq!(2, held(&store, tag(1), 4));
        assert_eq!(3, held(&store, tag(1), 5));
    }

    #[test]
    fn the_highest_batch_number_is_remembered() {
        let now = Instant::now();
        let mut store = store(now);
        store.file_batch(tag(1), batch(5, 9, 2), now);
        store.file_batch(tag(1), batch(5, 8, 3), now);

        assert_eq!(9, store.tags[&tag(1)].highest_batch_number);
        assert_eq!(5, held(&store, tag(1), 5));
    }

    #[test]
    fn a_far_future_epoch_is_refused() {
        let now = Instant::now();
        let mut store = store(now);
        store.file_batch(tag(1), batch(KNOWN_EPOCH + 2, 1, 2), now);
        assert!(!store.tags.contains_key(&tag(1)));

        store.file_batch(tag(1), batch(KNOWN_EPOCH + 1, 1, 2), now);
        assert_eq!(2, held(&store, tag(1), KNOWN_EPOCH + 1));
    }

    #[test]
    fn a_batch_is_refused_until_an_epoch_is_known() {
        let now = Instant::now();
        let mut store = store_without_an_epoch(usize::MAX);
        store.file_batch(tag(1), batch(KNOWN_EPOCH, 1, 2), now);
        assert!(store.tags.is_empty());

        store.update_known_epoch(KNOWN_EPOCH, now);
        store.file_batch(tag(1), batch(KNOWN_EPOCH, 1, 2), now);
        assert_eq!(2, held(&store, tag(1), KNOWN_EPOCH));
    }

    #[test]
    fn the_old_pile_goes_once_the_new_one_is_at_the_threshold() {
        let now = Instant::now();
        let mut store = store(now);
        store.file_batch(tag(1), batch(5, 1, 30), now);
        store.file_batch(tag(1), batch(6, 2, LOW_THRESHOLD - 1), now);
        assert_eq!(vec![5, 6], epochs(&store, tag(1)));

        store.file_batch(tag(1), batch(6, 3, 1), now);
        assert_eq!(vec![6], epochs(&store, tag(1)));
    }

    #[test]
    fn late_old_epoch_surbs_are_filed_only_below_the_threshold() {
        let now = Instant::now();
        let mut store = store(now);
        store.file_batch(tag(1), batch(6, 1, 6), now);
        store.file_batch(tag(1), batch(5, 2, 6), now);
        assert_eq!(vec![5, 6], epochs(&store, tag(1)));

        store.file_batch(tag(2), batch(6, 1, LOW_THRESHOLD), now);
        store.file_batch(tag(2), batch(5, 2, 6), now);
        assert_eq!(vec![6], epochs(&store, tag(2)));
        assert_eq!(2, store.tags[&tag(2)].highest_batch_number);
    }

    #[test]
    fn the_cutoff_counts_from_the_newer_epochs_first_batch_not_from_the_tags_first() {
        let start = Instant::now();
        let mut store = store(start);
        store.file_batch(tag(1), batch(5, 1, 30), start);

        let newer = start + 2 * NEWER_EPOCH_CUTOFF;
        store.file_batch(tag(1), batch(6, 2, 6), newer);
        store.file_batch(tag(1), batch(6, 3, 6), newer + Duration::from_secs(1));
        assert_eq!(vec![5, 6], epochs(&store, tag(1)));
    }

    #[test]
    fn the_cutoff_follows_the_first_newer_batch() {
        let start = Instant::now();
        let mut store = store(start);
        store.file_batch(tag(1), batch(5, 1, 30), start);
        store.file_batch(tag(1), batch(6, 2, 6), start);

        // a later batch of the same newer epoch does not move the cutoff
        let before = start + NEWER_EPOCH_CUTOFF - Duration::from_secs(1);
        store.file_batch(tag(1), batch(6, 3, 6), before);
        assert_eq!(vec![5, 6], epochs(&store, tag(1)));

        // an older-epoch batch after the cutoff is dropped on arrival, with the old pile
        store.file_batch(tag(1), batch(5, 4, 6), start + NEWER_EPOCH_CUTOFF);
        assert_eq!(vec![6], epochs(&store, tag(1)));
        assert_eq!(12, held(&store, tag(1), 6));
    }

    #[test]
    fn the_cutoff_comes_anyway_one_overlap_after_the_known_epoch_changes() {
        let start = Instant::now();
        let mut store = store(start);
        store.file_batch(tag(1), batch(5, 1, 6), start);

        let changed = start + Duration::from_secs(60);
        store.update_known_epoch(6, changed);

        // within the overlap a late batch of the old epoch is still filed
        let before = changed + REPLY_SURB_EPOCH_OVERLAP - Duration::from_secs(1);
        store.file_batch(tag(1), batch(5, 2, 6), before);
        assert_eq!(12, held(&store, tag(1), 5));

        // after it, the old pile is gone and an old-epoch batch is dropped on arrival
        store.file_batch(tag(1), batch(5, 3, 6), changed + REPLY_SURB_EPOCH_OVERLAP);
        assert!(epochs(&store, tag(1)).is_empty());
    }

    #[test]
    fn a_newer_epoch_drops_unused_piles_and_forgets_tags_left_with_none() {
        let start = Instant::now();
        let mut store = store(start);
        store.file_batch(tag(1), batch(4, 1, 6), start);
        store.file_batch(tag(2), batch(5, 1, 1), start);
        store.take_surb(tag(2), 0, start);

        // epoch 4 is no longer live; a spent pile of epoch 5 still is
        store.update_known_epoch(6, start + Duration::from_secs(60));
        assert!(!store.tags.contains_key(&tag(1)));
        assert!(store.tags.contains_key(&tag(2)));
        assert_eq!(0, store.held_surbs);

        store.update_known_epoch(7, start + Duration::from_secs(120));
        assert!(store.tags.is_empty());
    }

    #[test]
    fn the_newest_pile_is_spent_first() {
        let now = Instant::now();
        let mut store = store(now);
        store.file_batch(tag(1), batch(5, 1, 6), now);
        store.file_batch(tag(1), batch(6, 2, 6), now);

        let taken = store.take_surb(tag(1), 0, now).unwrap();
        assert_eq!(6, taken.key_rotation_id);
        assert_eq!(5, held(&store, tag(1), 6));
    }

    #[test]
    fn the_old_pile_is_the_fallback_below_the_threshold() {
        let now = Instant::now();
        let mut store = store(now);
        store.file_batch(tag(1), batch(5, 1, 6), now);
        store.file_batch(tag(1), batch(6, 2, 1), now);

        assert_eq!(6, store.take_surb(tag(1), 0, now).unwrap().key_rotation_id);
        assert_eq!(5, store.take_surb(tag(1), 0, now).unwrap().key_rotation_id);
    }

    #[test]
    fn the_rotation_comes_from_the_batch() {
        let now = Instant::now();
        let mut store = store(now);
        let rotation_41 = SurbBatch {
            key_rotation_id: 41,
            ..batch(5, 1, 1)
        };
        store.file_batch(tag(1), rotation_41, now);
        assert_eq!(41, store.take_surb(tag(1), 0, now).unwrap().key_rotation_id);
    }

    #[test]
    fn nothing_is_taken_without_a_surb() {
        let now = Instant::now();
        let mut store = store(now);
        assert!(store.take_surb(tag(1), 0, now).is_none());

        store.file_batch(tag(1), batch(5, 1, 1), now);
        assert!(store.take_surb(tag(1), 0, now).is_some());
        assert!(store.take_surb(tag(1), 0, now).is_none());
    }

    #[test]
    fn a_comfortable_stock_wants_nothing() {
        let now = Instant::now();
        let mut store = store(now);
        store.file_batch(tag(1), batch(5, 7, 200), now);

        let status = store.take_surb(tag(1), 0, now).unwrap().status;
        assert_eq!(
            ReplySurbStatus {
                available: 199,
                wanted: 0,
                batch_number: 7,
            },
            status
        );
    }

    #[test]
    fn a_stock_below_the_threshold_asks_for_the_shortfall() {
        let now = Instant::now();
        let mut store = store(now);
        store.file_batch(tag(1), batch(5, 1, 11), now);

        let status = store.take_surb(tag(1), 0, now).unwrap().status;
        assert_eq!(10, status.available);
        assert_eq!(LOW_THRESHOLD as u16 - 10, status.wanted);
    }

    #[test]
    fn what_is_asked_for_stops_at_the_cap() {
        let now = Instant::now();
        let mut store = store(now);
        store.file_batch(tag(1), batch(5, 1, 2), now);

        let status = store.take_surb(tag(1), PER_TAG_CAP, now).unwrap().status;
        assert_eq!(1, status.available);
        assert_eq!(PER_TAG_CAP as u16 - 1, status.wanted);
    }

    #[test]
    fn a_pile_past_its_cutoff_is_not_reported() {
        let start = Instant::now();
        let mut store = store(start);
        store.file_batch(tag(1), batch(5, 1, 30), start);
        store.file_batch(tag(1), batch(6, 2, 13), start);

        let taken = store
            .take_surb(tag(1), 0, start + NEWER_EPOCH_CUTOFF)
            .unwrap();
        assert_eq!(6, taken.key_rotation_id);
        assert_eq!(12, taken.status.available);
        assert_eq!(12, store.held_surbs);
    }

    #[test]
    fn excess_is_dropped_from_the_oldest_pile() {
        let now = Instant::now();
        let mut store = store(now);
        store.file_batch(tag(1), batch(5, 1, 250), now);
        store.file_batch(tag(1), batch(6, 2, 30), now);

        assert_eq!(PER_TAG_CAP - 30, held(&store, tag(1), 5));
        assert_eq!(30, held(&store, tag(1), 6));
        assert_eq!(PER_TAG_CAP, store.held_surbs);
    }

    #[test]
    fn the_least_recently_active_tag_is_evicted_over_the_cap() {
        let start = Instant::now();
        let mut store = store_with_byte_cap(10 * LpReplySurb::SIZE, start);
        store.file_batch(tag(1), batch(5, 1, 6), start);
        store.file_batch(tag(2), batch(5, 1, 4), start + Duration::from_secs(1));
        assert_eq!(10, store.held_surbs);

        store.file_batch(tag(3), batch(5, 1, 1), start + Duration::from_secs(2));
        assert!(!store.tags.contains_key(&tag(1)));
        assert!(store.tags.contains_key(&tag(2)));
        assert!(store.tags.contains_key(&tag(3)));
        assert_eq!(5, store.held_surbs);
    }

    #[test]
    fn taking_a_surb_keeps_a_tag_from_eviction() {
        let start = Instant::now();
        let mut store = store_with_byte_cap(10 * LpReplySurb::SIZE, start);
        store.file_batch(tag(1), batch(5, 1, 6), start);
        store.file_batch(tag(2), batch(5, 1, 4), start + Duration::from_secs(1));
        store.take_surb(tag(1), 0, start + Duration::from_secs(2));
        assert_eq!(9, store.held_surbs);

        store.file_batch(tag(3), batch(5, 1, 2), start + Duration::from_secs(3));
        assert!(store.tags.contains_key(&tag(1)));
        assert!(!store.tags.contains_key(&tag(2)));
        assert_eq!(7, store.held_surbs);
    }

    #[test]
    fn a_tag_holding_nothing_is_passed_over_by_eviction() {
        let start = Instant::now();
        let mut store = store_with_byte_cap(10 * LpReplySurb::SIZE, start);
        store.file_batch(tag(1), batch(5, 1, 1), start);
        store.take_surb(tag(1), 0, start);
        store.file_batch(tag(2), batch(5, 1, 10), start + Duration::from_secs(1));

        store.file_batch(tag(3), batch(5, 1, 1), start + Duration::from_secs(2));
        assert!(store.tags.contains_key(&tag(1)));
        assert!(!store.tags.contains_key(&tag(2)));
        assert_eq!(1, store.held_surbs);
    }

    /// The epochs `tag` holds piles for, oldest first.
    fn epochs(store: &ReplySurbStore, tag: AnonymousSenderTag) -> Vec<EpochId> {
        let tag_surbs = &store.tags[&tag];
        [&tag_surbs.previous, &tag_surbs.current]
            .into_iter()
            .flatten()
            .map(|pile| pile.epoch_id)
            .collect()
    }

    /// The SURBs `tag` holds for `epoch_id`.
    fn held(store: &ReplySurbStore, tag: AnonymousSenderTag, epoch_id: EpochId) -> usize {
        let tag_surbs = &store.tags[&tag];
        [&tag_surbs.previous, &tag_surbs.current]
            .into_iter()
            .flatten()
            .find(|pile| pile.epoch_id == epoch_id)
            .map_or(0, |pile| pile.len())
    }
}
