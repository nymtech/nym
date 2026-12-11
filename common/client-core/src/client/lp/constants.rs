// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! The tuning knobs of the client's LP path, in one place.
//!
//! Wire sizes and protocol versions are not here: they are part of the format and live with the
//! types in `nym-lp` and `nym-lp-data`. Reply SURB defaults are associated constants of their
//! config structs.

use std::time::Duration;

/// The largest message the LP path takes in one piece, in bytes.
///
/// LP neither acknowledges nor retransmits, so a message arrives only if every one of its packets
/// does, and the odds of that fall with every packet it takes. Bigger data belongs on a stream.
pub const MAX_LP_MESSAGE_SIZE: usize = 64 * 1024;

/// The most bytes of reply SURBs a client holds for the sender tags it replies to, and, separately,
/// the most bytes of replies waiting for them.
pub(crate) const REPLY_SURB_BYTE_CAP: usize = 64 * 1024 * 1024;

/// How long an epoch's reply SURBs stay usable once the newer epoch is first seen: the client's
/// topology refresh plus nym-api's lag. Both ends of a conversation must use the same value.
pub(crate) const REPLY_SURB_EPOCH_OVERLAP: Duration = Duration::from_secs(10 * 60);

/// How often the data plane ticks its pipelines.
pub(crate) const PIPELINE_TICKING_DURATION: Duration = Duration::from_millis(1);

/// Capacity of the channels between the data plane's stages.
pub(crate) const PACKET_BUFFER_SIZE: usize = 100;

/// Queue depth per worker for jobs of normal priority; the shared queue holds `worker_count *
/// WORKER_QUEUE_DEPTH` of them, which keeps memory bounded under bursty load and provides
/// drop-based backpressure.
pub(crate) const WORKER_QUEUE_DEPTH: usize = 128;

/// Queue depth per worker for jobs of high priority, which are taken ahead of the rest: in the
/// outbound pool, SURB batches. One tick's batches for a conversation (a ramp, a top-up and a
/// silence push) fit.
pub(crate) const HIGH_PRIORITY_WORKER_QUEUE_DEPTH: usize = 64;
