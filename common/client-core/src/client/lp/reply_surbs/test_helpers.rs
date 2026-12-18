// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use super::controller::ReplySurbController;
use super::holding_queue::HoldingQueueConfig;
use super::store::{ReplySurbStore, ReplySurbStoreConfig};
use super::supply::{ReplySurbSupply, ReplySurbSupplyConfig, SharedConversation};
use super::{ReadyBatch, ReplySurbStatus, SurbBatch};
use crate::client::topology_control::LpTopologyAccessor;
use nym_crypto::asymmetric::x25519;
use nym_lp::peer::LpRemotePeer;
use nym_mixnet_contract_common::EpochId;
use nym_sphinx::addressing::clients::Recipient;
use nym_sphinx::anonymous_replies::LpReplySurb;
use nym_sphinx::anonymous_replies::requests::AnonymousSenderTag;
use nym_sphinx::{HEADER_SIZE, SURBIdentifier, SphinxHeader, SurbReplyRecovery};
use nym_test_utils::helpers::{dummy_ed25519_keypair, u64_seeded_rng};
use nym_topology::lp::{LpRoutingNode, LpTopology};
use nym_topology::{CachedEpochRewardedSet, NymTopologyMetadata, SupportedRoles};
use std::net::SocketAddr;
use std::time::{Duration, Instant};
use time::OffsetDateTime;
use tokio::sync::mpsc;
use zeroize::Zeroizing;

/// The epoch every test store and supply starts out knowing.
pub(crate) const KNOWN_EPOCH: EpochId = 5;
pub(super) const LOW_THRESHOLD: usize = 66;
pub(super) const PER_TAG_CAP: usize = 264;
pub(super) const QUEUE_BOUND: usize = 264;
pub(super) const HOLD_LIMIT: Duration = Duration::from_secs(60);

pub(crate) const BATCH_SIZE: usize = 6;
pub(super) const CEILING: usize = 44 * BATCH_SIZE;
pub(crate) const OPENER: usize = 3 * BATCH_SIZE;
pub(crate) const TOP_UP_SIZE: usize = 11 * BATCH_SIZE;
pub(crate) const TOP_UP_MAX_DELAY: Duration = Duration::from_secs(5 * 60);
pub(super) const SILENCE_PUSH_FIRST_WAIT: Duration = Duration::from_secs(10);

/// A store with no byte cap to speak of.
pub(super) fn store(now: Instant) -> ReplySurbStore {
    store_with_byte_cap(usize::MAX, now)
}

pub(super) fn store_with_byte_cap(byte_cap: usize, now: Instant) -> ReplySurbStore {
    ReplySurbStore::new(store_config(byte_cap), KNOWN_EPOCH, now)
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

/// A ready batch of stand-in SURBs with `identifiers`, built in `epoch_id`, which is its key
/// rotation too.
pub(super) fn ready_batch(epoch_id: EpochId, identifiers: Vec<SURBIdentifier>) -> ReadyBatch {
    ReadyBatch {
        surbs: identifiers.iter().map(|id| surb(*id)).collect(),
        recoveries: identifiers.iter().map(|id| recovery(*id)).collect(),
        epoch_id,
        key_rotation_id: epoch_id,
        gateway_address: SocketAddr::from(([10, 0, 0, 1], 51264)),
    }
}

/// A buffer holding `batches` ready batches of `epoch_id`, which nothing refills.
pub(super) fn ready_batches(batches: usize, epoch_id: EpochId) -> mpsc::Receiver<ReadyBatch> {
    let (ready_batch_tx, ready_batches) = mpsc::channel(batches.max(1));
    for _ in 0..batches {
        ready_batch_tx
            .try_send(ready_batch(epoch_id, vec![[0; 16]; BATCH_SIZE]))
            .unwrap();
    }
    ready_batches
}

/// Alice's supply with the design's values, starting in `KNOWN_EPOCH`.
pub(crate) fn supply(now: Instant) -> ReplySurbSupply {
    ReplySurbSupply::new(supply_config(), KNOWN_EPOCH, now)
}

/// A supply whose silence pushes never fall due within a test.
pub(crate) fn supply_without_pushes(now: Instant) -> ReplySurbSupply {
    ReplySurbSupply::new(supply_config_without_pushes(), KNOWN_EPOCH, now)
}

/// The design's values, except that silence pushes never fall due within a test.
fn supply_config_without_pushes() -> ReplySurbSupplyConfig {
    ReplySurbSupplyConfig {
        silence_push_first_wait: Duration::from_secs(24 * 60 * 60),
        ..supply_config()
    }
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

/// A controller with the test store's and supply's values, in the epoch `topology_accessor` shows,
/// whose silence pushes never fall due within a test, and the sending end of its buffer of ready
/// batches.
pub(crate) fn controller(
    topology_accessor: LpTopologyAccessor,
    now: Instant,
) -> (ReplySurbController, mpsc::Sender<ReadyBatch>) {
    ReplySurbController::new(
        store_config(usize::MAX),
        supply_config_without_pushes(),
        topology_accessor,
        now,
    )
    .unwrap()
}

/// An LP view showing `epoch`.
pub(crate) fn topology_showing(epoch: EpochId) -> LpTopologyAccessor {
    let accessor = LpTopologyAccessor::new();
    show_epoch(&accessor, epoch);
    accessor
}

/// Have `accessor` show `epoch`, through a view of one mix: enough to read the epoch from, not to
/// route through.
pub(super) fn show_epoch(accessor: &LpTopologyAccessor, epoch: EpochId) {
    let identity = dummy_ed25519_keypair(1);
    let sphinx_keys = x25519::KeyPair::new(&mut u64_seeded_rng(1));
    let mix = LpRoutingNode {
        node_id: 1,
        data_host: "10.0.0.1:51264".parse().unwrap(),
        control_host: "10.0.0.1:41264".parse().unwrap(),
        ip_addresses: vec!["10.0.0.1".parse().unwrap()],
        identity_key: *identity.public_key(),
        sphinx_key: *sphinx_keys.public_key(),
        supported_roles: SupportedRoles {
            mixnode: true,
            mixnet_entry: false,
            mixnet_exit: false,
        },
        control_port: 41264,
        data_port: 51264,
        remote_peer: LpRemotePeer::new((*sphinx_keys.public_key()).into()),
        build_version: semver::Version::new(1, 39, 0),
    };

    // an empty view shows no epoch, so the mix has to be in a layer
    let mut rewarded_set = CachedEpochRewardedSet::default();
    rewarded_set.layer1.insert(mix.node_id);

    let metadata = NymTopologyMetadata::new(0, epoch, OffsetDateTime::now_utc());
    accessor.manually_change_topology(LpTopology::new(metadata, rewarded_set, vec![mix]));
}

/// The handle of a supply's only conversation, taken from the first batch of its opener.
pub(super) fn conversation(now: Instant) -> SharedConversation {
    let mut supply = supply(now);
    supply.record_data_sent(recipient(1), now);
    supply
        .issue_batches(&mut ready_batches(1, KNOWN_EPOCH), now)
        .remove(0)
        .conversation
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
