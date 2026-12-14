// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

//! The buffer and batch sizes of the node's LP data plane, in one place.
//!
//! Wire sizes and protocol versions are not here: they are part of the format and live with the
//! types in `nym-lp` and `nym-lp-data`. Nor are the knobs an operator sets, which are defaults in
//! [`config::lp`](crate::config::lp).

/// Capacity of the channels between the data plane's stages.
pub(crate) const PACKET_BUFFER_SIZE: usize = 200;

/// Per worker queue size, the total buffer before them is WORKER_COUNT * WORKER_QUEUE_DEPTH; keeps
/// memory bounded under bursty load and provides drop-based backpressure.
pub(crate) const WORKER_QUEUE_DEPTH: usize = 128;

/// Most worker outputs taken in one go. Batching saves a pass through the event loop per output;
/// the cap keeps a backlog from delaying the release of frames already due by more than one batch.
pub(crate) const WORKER_OUTPUT_BATCH: usize = 32;

/// Most wire packets, or provider frames, handed to the workers in one go. Same trade as
/// [`WORKER_OUTPUT_BATCH`]: one pass through the event loop per batch rather than per packet, and
/// frames already due wait for at most one batch of dispatches.
pub(crate) const INPUT_BATCH: usize = 32;

/// Per-peer ceiling on frames waiting for a session, matching the legacy mixnet client's
/// `maximum_connection_buffer_size` - the buffer that holds packets for a peer whose connection is
/// still coming up, already tuned in production.
pub(crate) const MAX_WAITING_PER_PEER: usize = 192;
