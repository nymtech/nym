// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! The tuning knobs of a provider's LP path, in one place.
//!
//! Wire sizes and protocol versions are not here: they are part of the format and live with the
//! types in `nym-lp` and `nym-lp-data`. Reply SURB defaults are associated constants of their config
//! structs, in client-core.

use std::time::Duration;

/// How many messages either direction may have outstanding towards the provider.
pub(crate) const PROVIDER_CHANNEL_BUFFER: usize = 100;

/// The most bytes of reply SURBs a provider holds for the sender tags it replies to, and,
/// separately, the most bytes of replies waiting for them.
pub(crate) const REPLY_SURB_BYTE_CAP: usize = 512 * 1024 * 1024;

/// How often the outbound direction is ticked.
///
/// The same millisecond the client's data handler uses. It bounds how late a scheduled packet can
/// be, so it is a privacy parameter once obfuscation is real, not merely a latency one.
pub(crate) const PIPELINE_TICKING_DURATION: Duration = Duration::from_millis(1);
