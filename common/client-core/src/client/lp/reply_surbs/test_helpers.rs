// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use super::holding_queue::HoldingQueueConfig;
use super::store::{ReplySurbStore, ReplySurbStoreConfig, SharedReplySurbStore};
use super::supply::{ReplySurbSupply, ReplySurbSupplyConfig, SharedConversation};
use super::{ReplySurbStatus, SurbBatch};
use nym_crypto::asymmetric::x25519;
use nym_mixnet_contract_common::EpochId;
use nym_sphinx::addressing::clients::Recipient;
use nym_sphinx::anonymous_replies::LpReplySurb;
use nym_sphinx::anonymous_replies::requests::AnonymousSenderTag;
use nym_sphinx::{HEADER_SIZE, SURBIdentifier, SphinxHeader, SurbReplyRecovery};
use nym_test_utils::helpers::{dummy_ed25519_keypair, u64_seeded_rng};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

/// The epoch every test store and supply starts out knowing.
pub(super) const KNOWN_EPOCH: EpochId = 5;
pub(super) const LOW_THRESHOLD: usize = 66;
pub(super) const PER_TAG_CAP: usize = 264;
pub(super) const QUEUE_BOUND: usize = 264;
pub(super) const HOLD_LIMIT: Duration = Duration::from_secs(60);

pub(super) const BATCH_SIZE: usize = 6;
pub(super) const CEILING: usize = 44 * BATCH_SIZE;
pub(super) const OPENER: usize = 3 * BATCH_SIZE;
pub(super) const TOP_UP_SIZE: usize = 11 * BATCH_SIZE;
pub(super) const TOP_UP_MAX_DELAY: Duration = Duration::from_secs(5 * 60);
pub(super) const SILENCE_PUSH_FIRST_WAIT: Duration = Duration::from_secs(10);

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
    ReplySurbStore::new(store_config(byte_cap))
}

/// A store for pipelines to share, which knows no epoch until a tick tells it one, with no byte cap
/// to speak of.
pub(crate) fn shared_store() -> SharedReplySurbStore {
    SharedReplySurbStore::new(store_config(usize::MAX))
}

/// Holding queues with no byte cap to speak of.
pub(crate) fn holding_queue_config() -> HoldingQueueConfig {
    HoldingQueueConfig {
        queue_bound: QUEUE_BOUND,
        hold_limit: HOLD_LIMIT,
        byte_cap: usize::MAX,
    }
}

fn store_config(byte_cap: usize) -> ReplySurbStoreConfig {
    ReplySurbStoreConfig {
        low_threshold: LOW_THRESHOLD,
        per_tag_cap: PER_TAG_CAP,
        byte_cap,
    }
}

pub(crate) fn tag(byte: u8) -> AnonymousSenderTag {
    AnonymousSenderTag::from_bytes([byte; 16])
}

/// A batch whose key rotation is its epoch id, so that a test can tell which pile a SURB came from.
pub(crate) fn batch(epoch_id: EpochId, batch_number: u32, surbs: usize) -> SurbBatch {
    SurbBatch {
        epoch_id,
        key_rotation_id: epoch_id,
        batch_number,
        surbs: (0..surbs).map(|_| surb([0; 16])).collect(),
    }
}

/// A stand-in SURB: an all-zero header, with `identifier` carried in the payload key seed.
pub(crate) fn surb(identifier: SURBIdentifier) -> LpReplySurb {
    LpReplySurb {
        header: SphinxHeader::from_bytes(&[0u8; HEADER_SIZE]).unwrap(),
        payload_key_seed: Zeroizing::new(identifier),
        first_hop_id: 1,
    }
}

/// Alice's supply with the design's values, starting in `KNOWN_EPOCH`.
pub(super) fn supply(now: Instant) -> ReplySurbSupply {
    ReplySurbSupply::new(supply_config(), KNOWN_EPOCH, now)
}

/// A supply whose silence pushes never fall due within a test.
pub(super) fn supply_without_pushes(now: Instant) -> ReplySurbSupply {
    let config = ReplySurbSupplyConfig {
        silence_push_first_wait: Duration::from_secs(24 * 60 * 60),
        ..supply_config()
    };
    ReplySurbSupply::new(config, KNOWN_EPOCH, now)
}

fn supply_config() -> ReplySurbSupplyConfig {
    ReplySurbSupplyConfig {
        batch_size: BATCH_SIZE,
        ceiling: CEILING,
        issue_rate_cap: CEILING,
        opener: OPENER,
        top_up_size: TOP_UP_SIZE,
        top_up_max_delay: TOP_UP_MAX_DELAY,
        silence_push_first_wait: SILENCE_PUSH_FIRST_WAIT,
        silence_push_max_wait: Duration::from_secs(60),
        silence_push_run: 5,
        idle_timeout: Duration::from_secs(60 * 60),
    }
}

/// The handle of a supply's only conversation, taken from its opener.
pub(super) fn conversation(now: Instant) -> SharedConversation {
    let mut supply = supply(now);
    supply.record_data_sent(recipient(1), now);
    supply.issue_batches(now).remove(0).conversation
}

pub(super) fn recipient(seed: u64) -> Recipient {
    let identity = dummy_ed25519_keypair(seed);
    let encryption = x25519::KeyPair::new(&mut u64_seeded_rng(seed));
    Recipient::new(
        *identity.public_key(),
        *encryption.public_key(),
        *identity.public_key(),
    )
}

pub(super) fn status(available: u16, wanted: u16, batch_number: u32) -> ReplySurbStatus {
    ReplySurbStatus {
        available,
        wanted,
        batch_number,
    }
}

/// Recovery material for a one-hop SURB with `identifier`.
pub(super) fn recovery(identifier: SURBIdentifier) -> SurbReplyRecovery {
    let mut bytes = identifier.to_vec();
    bytes.extend([0u8; 16]);
    SurbReplyRecovery::from_bytes(&bytes).unwrap()
}
