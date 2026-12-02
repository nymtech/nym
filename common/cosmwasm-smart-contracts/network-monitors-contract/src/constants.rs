// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

/// Longest public API URL, in bytes, that an orchestrator may announce.
pub const MAX_ORCHESTRATOR_API_URL_LENGTH: usize = 256;

pub mod storage_keys {
    pub const CONTRACT_ADMIN: &str = "contract-admin";
    pub const AUTHORISED_ORCHESTRATORS: &str = "authorised-orchestrators";
    pub const AUTHORISED_NETWORK_MONITORS: &str = "authorised-network-monitors";
    pub const AUDIT_KEYS: &str = "audit-keys";
}
