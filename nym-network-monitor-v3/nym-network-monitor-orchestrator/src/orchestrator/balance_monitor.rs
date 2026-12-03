// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

use crate::orchestrator::prometheus::{PROMETHEUS_METRICS, PrometheusMetric};
use crate::orchestrator::{BALANCE_ERROR_LEVEL, BALANCE_WARNING_LEVEL};
use nym_task::ShutdownToken;
use nym_validator_client::QueryHttpRpcNyxdClient;
use nym_validator_client::nyxd::{AccountId, TendermintRpcClientExt};
use std::time::Duration;
use tokio::time::{MissedTickBehavior, interval};
use tracing::{error, info, warn};

/// Reads the orchestrator's own balance on its interval, publishes it and logs while it is low.
pub(crate) struct BalanceMonitor {
    interval: Duration,
    client: QueryHttpRpcNyxdClient,

    /// The orchestrator's signing account, which pays its transaction fees.
    address: AccountId,
    shutdown_token: ShutdownToken,
}

impl BalanceMonitor {
    pub(crate) fn new(
        interval: Duration,
        client: QueryHttpRpcNyxdClient,
        address: AccountId,
        shutdown_token: ShutdownToken,
    ) -> Self {
        BalanceMonitor {
            interval,
            client,
            address,
            shutdown_token,
        }
    }

    /// Reads the balance, sets the gauge and logs against the warning and error levels.
    async fn check(&self) -> anyhow::Result<()> {
        let balance = self
            .client
            .get_balance(&self.address, "unym".to_string())
            .await?
            // an account holding no unym has no entry for it
            .map_or(0, |coin| coin.amount);

        PROMETHEUS_METRICS.set(
            PrometheusMetric::OrchestratorBalanceUnym,
            i64::try_from(balance).unwrap_or(i64::MAX),
        );
        if balance < BALANCE_ERROR_LEVEL {
            error!(
                "the orchestrator holds {balance}unym, below the error level of {BALANCE_ERROR_LEVEL}unym"
            );
        } else if balance < BALANCE_WARNING_LEVEL {
            warn!(
                "the orchestrator holds {balance}unym, below the warning level of {BALANCE_WARNING_LEVEL}unym"
            );
        }
        Ok(())
    }

    /// Checks on its interval until the shutdown token is cancelled. The first check is immediate,
    /// and a read that fails leaves the gauge as it was.
    pub(crate) async fn run(&self) {
        let mut check = interval(self.interval);
        check.set_missed_tick_behavior(MissedTickBehavior::Delay);

        loop {
            tokio::select! {
                biased;
                _ = self.shutdown_token.cancelled() => break,
                _ = check.tick() => {
                    if let Err(err) = self.check().await {
                        error!("failed to read the orchestrator's balance: {err:#}");
                    }
                }
            }
        }

        info!("balance monitor stopped");
    }
}
