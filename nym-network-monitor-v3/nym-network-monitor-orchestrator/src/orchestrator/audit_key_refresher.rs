// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

use anyhow::Context;
use nym_crypto::asymmetric::ed25519;
use nym_validator_client::QueryHttpRpcNyxdClient;
use nym_validator_client::nyxd::contract_traits::NetworkMonitorsQueryClient;
use tracing::warn;

/// Reads the audit keys from the network monitors contract, skipping any that is not an Ed25519
/// public key.
pub(crate) async fn read_audit_keys(
    client: &QueryHttpRpcNyxdClient,
) -> anyhow::Result<Vec<ed25519::PublicKey>> {
    let response = client.get_audit_keys().await.context(
        "failed to read the audit keys with the network monitors contract's `AuditKeys {}` query",
    )?;

    let mut keys = Vec::with_capacity(response.keys.len());
    for audit_key in response.keys {
        // the contract checks a key's shape alone, and one unusable key must not stop every
        // orchestrator from starting
        match ed25519::PublicKey::from_base58_string(&audit_key.key) {
            Ok(key) => keys.push(key),
            Err(err) => warn!(
                "ignoring audit key {} held by the network monitors contract: {err}",
                audit_key.key
            ),
        }
    }
    Ok(keys)
}
