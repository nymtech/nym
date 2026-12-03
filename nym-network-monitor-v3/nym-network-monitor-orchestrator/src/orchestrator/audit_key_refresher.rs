// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

use crate::orchestrator::offset_interval;
use anyhow::Context;
use nym_crypto::asymmetric::ed25519;
use nym_http_api_common::middleware::bearer_auth::VerificationKeys;
use nym_task::ShutdownToken;
use nym_validator_client::QueryHttpRpcNyxdClient;
use nym_validator_client::nyxd::contract_traits::NetworkMonitorsQueryClient;
use std::time::Duration;
use tracing::{error, info, warn};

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

/// Reads the audit keys again on its interval into the handle the bearer layer verifies against.
pub(crate) struct AuditKeyRefresher {
    interval: Duration,
    client: QueryHttpRpcNyxdClient,
    audit_keys: VerificationKeys,
    shutdown_token: ShutdownToken,
}

impl AuditKeyRefresher {
    pub(crate) fn new(
        interval: Duration,
        client: QueryHttpRpcNyxdClient,
        audit_keys: VerificationKeys,
        shutdown_token: ShutdownToken,
    ) -> Self {
        AuditKeyRefresher {
            interval,
            client,
            audit_keys,
            shutdown_token,
        }
    }

    /// Refreshes on its interval until the shutdown token is cancelled. The first read is one
    /// interval after start, and a read that fails keeps the keys already held.
    pub(crate) async fn run(&self) {
        let mut refresh = offset_interval(self.interval);

        loop {
            tokio::select! {
                biased;
                _ = self.shutdown_token.cancelled() => break,
                _ = refresh.tick() => match read_audit_keys(&self.client).await {
                    Ok(keys) => self.audit_keys.store(keys),
                    Err(err) => error!("failed to refresh the audit keys: {err:#}"),
                },
            }
        }

        info!("audit key refresher stopped");
    }
}
