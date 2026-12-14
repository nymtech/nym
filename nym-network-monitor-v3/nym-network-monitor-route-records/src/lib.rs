// Copyright 2026 Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

pub mod batch;
pub mod scoring;
pub mod test_message;

/// A node's id as the mixnet contract assigns it.
pub(crate) type NodeId = u32;
