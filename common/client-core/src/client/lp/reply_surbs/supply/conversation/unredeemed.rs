// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use nym_mixnet_contract_common::EpochId;

/// The SURBs issued in the current epoch whose replies have not been recovered: all a count can
/// still be backed by once the previous epoch's overlap has ended.
pub(super) struct UnredeemedSurbs {
    /// The epoch whose issued SURBs are counted: the one the supply knows.
    epoch_id: EpochId,

    surbs: usize,
}

impl UnredeemedSurbs {
    pub(super) fn new(epoch_id: EpochId) -> Self {
        UnredeemedSurbs { epoch_id, surbs: 0 }
    }

    pub(super) fn epoch_id(&self) -> EpochId {
        self.epoch_id
    }

    pub(super) fn surbs(&self) -> usize {
        self.surbs
    }

    /// Starts counting `epoch_id`'s SURBs from zero.
    pub(super) fn start_epoch(&mut self, epoch_id: EpochId) {
        self.epoch_id = epoch_id;
        self.surbs = 0;
    }

    pub(super) fn record_issued(&mut self, surbs: usize) {
        self.surbs += surbs;
    }

    /// Takes a recovered reply's SURB off, if it is of the counted epoch.
    pub(super) fn record_redeemed(&mut self, surb_epoch: EpochId) {
        if surb_epoch == self.epoch_id {
            self.surbs = self.surbs.saturating_sub(1);
        }
    }
}
