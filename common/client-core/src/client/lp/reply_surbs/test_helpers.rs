// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use super::SurbBatch;
use super::store::{ReplySurbStore, ReplySurbStoreConfig};
use nym_mixnet_contract_common::EpochId;
use nym_sphinx::anonymous_replies::requests::AnonymousSenderTag;
use nym_sphinx::preparer::LpReplySurb;
use nym_sphinx::{HEADER_SIZE, SphinxHeader};
use std::time::Instant;
use zeroize::Zeroizing;

/// The epoch every test store starts out knowing.
pub(super) const KNOWN_EPOCH: EpochId = 5;
pub(super) const LOW_THRESHOLD: usize = 66;
pub(super) const PER_TAG_CAP: usize = 264;

/// A store with no byte cap to speak of.
pub(super) fn store(now: Instant) -> ReplySurbStore {
    store_with_byte_cap(usize::MAX, now)
}

pub(super) fn store_with_byte_cap(byte_cap: usize, now: Instant) -> ReplySurbStore {
    let mut store = store_without_an_epoch(byte_cap);
    store.update_known_epoch(KNOWN_EPOCH, now);
    store
}

pub(super) fn store_without_an_epoch(byte_cap: usize) -> ReplySurbStore {
    ReplySurbStore::new(ReplySurbStoreConfig {
        low_threshold: LOW_THRESHOLD,
        per_tag_cap: PER_TAG_CAP,
        byte_cap,
    })
}

pub(super) fn tag(byte: u8) -> AnonymousSenderTag {
    AnonymousSenderTag::from_bytes([byte; 16])
}

/// A batch whose key rotation is its epoch id, so that a test can tell which pile a SURB came from.
pub(super) fn batch(epoch_id: EpochId, batch_number: u32, surbs: usize) -> SurbBatch {
    SurbBatch {
        epoch_id,
        key_rotation_id: epoch_id,
        batch_number,
        surbs: (0..surbs).map(|_| surb()).collect(),
    }
}

fn surb() -> LpReplySurb {
    LpReplySurb {
        header: SphinxHeader::from_bytes(&[0u8; HEADER_SIZE]).unwrap(),
        payload_key_seed: Zeroizing::new([0u8; 16]),
        first_hop_id: 1,
    }
}
