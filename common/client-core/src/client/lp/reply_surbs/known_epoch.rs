// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use crate::client::lp::constants::REPLY_SURB_EPOCH_OVERLAP;
use nym_mixnet_contract_common::EpochId;
use std::time::{Duration, Instant};

/// How long a reply built with an old-epoch SURB can still be in transit once the overlap ends.
const REPLY_TRANSIT_MARGIN: Duration = Duration::from_secs(60);

/// The newest epoch the caller's topology has shown, and when it first showed it.
pub(super) struct KnownEpoch {
    id: EpochId,
    since: Instant,
}

impl KnownEpoch {
    pub(super) fn new(id: EpochId, now: Instant) -> Self {
        KnownEpoch { id, since: now }
    }

    pub(super) fn id(&self) -> EpochId {
        self.id
    }

    /// Moves to `id` if it is newer than the known epoch, returning whether it moved.
    pub(super) fn advance(&mut self, id: EpochId, now: Instant) -> bool {
        if id <= self.id {
            return false;
        }
        self.id = id;
        self.since = now;
        true
    }

    /// Whether `epoch_id` is more than one above the known epoch.
    pub(super) fn is_too_far_ahead(&self, epoch_id: EpochId) -> bool {
        epoch_id > self.id.saturating_add(1)
    }

    /// The oldest epoch whose SURBs are still used: the one before the known epoch until one
    /// overlap after the known epoch was first seen, the known epoch after that.
    pub(super) fn first_live(&self, now: Instant) -> EpochId {
        if now < self.since + REPLY_SURB_EPOCH_OVERLAP {
            self.id.saturating_sub(1)
        } else {
            self.id
        }
    }

    /// The oldest epoch whose replies can still arrive: the one before the known epoch until one
    /// overlap and the transit margin after the known epoch was first seen, the known epoch after.
    pub(super) fn first_recoverable(&self, now: Instant) -> EpochId {
        if now < self.since + REPLY_SURB_EPOCH_OVERLAP + REPLY_TRANSIT_MARGIN {
            self.id.saturating_sub(1)
        } else {
            self.id
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn an_older_epoch_does_not_move_it() {
        let start = Instant::now();
        let mut known_epoch = KnownEpoch::new(5, start);
        assert!(!known_epoch.advance(4, start + Duration::from_secs(1)));
        assert_eq!(5, known_epoch.id);
        assert_eq!(start, known_epoch.since);
    }
}
