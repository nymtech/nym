// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use super::{ReplySurbStoreConfig, TakenReplySurb};
use crate::client::lp::reply_surbs::known_epoch::KnownEpoch;
use crate::client::lp::reply_surbs::{ReplySurbStatus, SurbBatch};
use nym_mixnet_contract_common::{EpochId, KeyRotationId};
use nym_sphinx::anonymous_replies::LpReplySurb;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How long a tag's previous pile stays usable after its first newer-epoch batch: the sender's
/// epoch top-up arrives within this of its switch. With the top-up's delay and two transits it
/// has to fit within the overlap and the minute the sender keeps recovering old-epoch replies.
pub(super) const NEWER_EPOCH_CUTOFF: Duration = Duration::from_secs(5 * 60);

/// One sender tag's SURBs: the newest epoch's pile, and the epoch before it as a fallback.
pub(super) struct TagSurbs {
    /// The newest epoch's pile.
    pub(super) current: Option<SurbPile>,

    /// The epoch before, kept while `current` holds fewer than the low threshold and the cutoffs
    /// have not passed. Never held without a `current` of a newer epoch.
    pub(super) previous: Option<SurbPile>,

    /// When the first batch of `current`'s epoch arrived.
    current_since: Instant,

    pub(super) highest_batch_number: u32,

    /// When a batch was last filed or a SURB last taken.
    pub(super) last_active: Instant,
}

impl TagSurbs {
    pub(super) fn new(batch_number: u32, now: Instant) -> Self {
        TagSurbs {
            current: None,
            previous: None,
            current_since: now,
            highest_batch_number: batch_number,
            last_active: now,
        }
    }

    pub(super) fn file_batch(&mut self, batch: SurbBatch, now: Instant) {
        self.last_active = now;
        self.highest_batch_number = self.highest_batch_number.max(batch.batch_number);

        match self.current.as_mut() {
            Some(current) if current.epoch_id == batch.epoch_id => {
                current.surbs.extend(batch.surbs)
            }
            Some(current) if current.epoch_id > batch.epoch_id => self.file_older(batch),
            _ => self.start_newer(batch, now),
        }
    }

    /// Files a batch older than `current`: into `previous` if it is that epoch, as `previous` if
    /// it is newer than it, and not at all if it is older.
    fn file_older(&mut self, batch: SurbBatch) {
        match self.previous.as_mut() {
            Some(previous) if previous.epoch_id == batch.epoch_id => {
                previous.surbs.extend(batch.surbs)
            }
            Some(previous) if previous.epoch_id > batch.epoch_id => {}
            _ => self.previous = Some(SurbPile::new_from_batch(batch)),
        }
    }

    /// Makes a batch of a newer epoch `current`, the pile it replaces becoming `previous`.
    fn start_newer(&mut self, batch: SurbBatch, now: Instant) {
        self.previous = self.current.take();
        self.current = Some(SurbPile::new_from_batch(batch));
        self.current_since = now;
    }

    /// Drops `current` once its epoch is no longer live, and `previous` once its epoch is not, or
    /// `current` holds `low_threshold`, or the newer-epoch cutoff has passed.
    pub(super) fn drop_unused_piles(
        &mut self,
        known_epoch: &KnownEpoch,
        low_threshold: usize,
        now: Instant,
    ) {
        self.drop_piles_older_than(known_epoch.first_live(now));
        if self.current_holds(low_threshold) || self.newer_epoch_cutoff_passed(now) {
            self.previous = None;
        }
    }

    fn drop_piles_older_than(&mut self, first_live_epoch: EpochId) {
        self.current
            .take_if(|current| current.epoch_id < first_live_epoch);
        self.previous
            .take_if(|previous| previous.epoch_id < first_live_epoch);
    }

    fn current_holds(&self, low_threshold: usize) -> bool {
        self.current
            .as_ref()
            .is_some_and(|current| current.len() >= low_threshold)
    }

    fn newer_epoch_cutoff_passed(&self, now: Instant) -> bool {
        now >= self.current_since + NEWER_EPOCH_CUTOFF
    }

    pub(super) fn has_pile(&self) -> bool {
        self.current.is_some() || self.previous.is_some()
    }

    /// Drops SURBs beyond `per_tag_cap`, from `previous` first.
    pub(super) fn drop_over_per_tag_cap(&mut self, per_tag_cap: usize) {
        let excess = self.available().saturating_sub(per_tag_cap);
        let dropped = self
            .previous
            .as_mut()
            .map_or(0, |previous| previous.drop_oldest(excess));
        if let Some(current) = self.current.as_mut() {
            current.drop_oldest(excess - dropped);
        }
    }

    /// Takes a SURB, from `current` while it holds one, with the status written after the take.
    pub(super) fn take_surb(
        &mut self,
        config: &ReplySurbStoreConfig,
        waiting: usize,
        now: Instant,
    ) -> Option<TakenReplySurb> {
        let pile = match self.current.as_mut() {
            Some(current) if !current.is_empty() => current,
            _ => self.previous.as_mut()?,
        };
        let key_rotation_id = pile.key_rotation_id;
        let surb = pile.surbs.pop_front()?;
        self.last_active = now;

        Some(TakenReplySurb {
            surb,
            key_rotation_id,
            status: self.status(config, waiting),
        })
    }

    fn status(&self, config: &ReplySurbStoreConfig, waiting: usize) -> ReplySurbStatus {
        let available = self.available();
        let wanted = (waiting + config.low_threshold.saturating_sub(available))
            .min(config.per_tag_cap.saturating_sub(available));

        ReplySurbStatus {
            available: u16::try_from(available).unwrap_or(u16::MAX),
            wanted: u16::try_from(wanted).unwrap_or(u16::MAX),
            batch_number: self.highest_batch_number,
        }
    }

    /// SURBs held over both piles.
    pub(super) fn available(&self) -> usize {
        self.current.as_ref().map_or(0, SurbPile::len)
            + self.previous.as_ref().map_or(0, SurbPile::len)
    }
}

/// One epoch's SURBs for a tag, as kept once their batches have been filed.
pub(super) struct SurbPile {
    pub(super) epoch_id: EpochId,

    /// The key rotation a reply built with these SURBs is framed with.
    key_rotation_id: KeyRotationId,

    surbs: VecDeque<LpReplySurb>,
}

impl SurbPile {
    fn new_from_batch(batch: SurbBatch) -> Self {
        SurbPile {
            epoch_id: batch.epoch_id,
            key_rotation_id: batch.key_rotation_id,
            surbs: batch.surbs.into(),
        }
    }

    pub(super) fn len(&self) -> usize {
        self.surbs.len()
    }

    fn is_empty(&self) -> bool {
        self.surbs.is_empty()
    }

    /// Drops up to `count` of the SURBs filed first, returning how many it dropped.
    fn drop_oldest(&mut self, count: usize) -> usize {
        let dropped = count.min(self.surbs.len());
        self.surbs.drain(..dropped);
        dropped
    }
}
