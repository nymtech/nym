// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! Reply SURBs on LP, shared by a client's and a service provider's pipelines.

use nym_mixnet_contract_common::{EpochId, KeyRotationId};
use nym_sphinx::preparer::LpReplySurb;

pub mod byte_size;
pub mod holding_queue;
mod known_epoch;
pub mod store;
#[cfg(test)]
mod test_helpers;

/// Reply SURBs built in one epoch and sent together.
pub struct SurbBatch {
    pub epoch_id: EpochId,

    /// The key rotation a reply built with these SURBs is framed with.
    pub key_rotation_id: KeyRotationId,

    /// Counts up per conversation.
    pub batch_number: u32,

    pub surbs: Vec<LpReplySurb>,
}

/// What a reply packet tells its sender about the SURBs held for its tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplySurbStatus {
    /// SURBs still held for the tag, over the piles still in use.
    pub available: u16,

    /// The shortfall: packets waiting for the tag plus what restores the low threshold.
    pub wanted: u16,

    /// The highest batch number received for the tag.
    pub batch_number: u32,
}
