// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

use crate::http::state::agents::KnownAgents;
use crate::orchestrator::offset_interval;
use crate::signing_client::SigningClient;
use anyhow::Context;
use nym_task::ShutdownToken;
use nym_validator_client::nyxd::contract_traits::{
    NymContractsProvider, PagedNetworkMonitorsQueryClient,
};
use nym_validator_client::nyxd::nym_network_monitors_contract_common::{
    AuthorisedNetworkMonitor, ExecuteMsg as NetworkMonitorsExecuteMsg,
};
use nym_validator_client::nyxd::{AccountId, Coin};
use std::net::SocketAddr;
use std::time::Duration;
use time::OffsetDateTime;
use tracing::{debug, error, info};

/// How often the stale-agent sweep runs and how long an agent may be gone before it is revoked.
#[derive(Debug, Copy, Clone)]
pub(crate) struct StaleAgentSweepConfig {
    /// How often the sweep runs.
    pub(crate) interval: Duration,

    /// How long an agent may go without being alive before the sweep revokes it.
    pub(crate) stale_agent_age: Duration,
}

/// Revokes the agent entries this orchestrator authorised that belong to no agent alive within
/// `stale_agent_age`.
pub(crate) struct StaleAgentSweep {
    config: StaleAgentSweepConfig,
    client: SigningClient,
    agents: KnownAgents,

    /// This orchestrator's account, the `authorised_by` of every entry it may revoke.
    address: AccountId,

    /// When the orchestrator started, which an agent not seen since counts as last alive at.
    started_at: OffsetDateTime,
    shutdown_token: ShutdownToken,
}

impl StaleAgentSweep {
    pub(crate) fn new(
        config: StaleAgentSweepConfig,
        client: SigningClient,
        agents: KnownAgents,
        address: AccountId,
        started_at: OffsetDateTime,
        shutdown_token: ShutdownToken,
    ) -> Self {
        StaleAgentSweep {
            config,
            client,
            agents,
            address,
            started_at,
            shutdown_token,
        }
    }

    /// The agent entries in the network monitors contract that this orchestrator authorised.
    async fn own_entries(&self) -> anyhow::Result<Vec<AuthorisedNetworkMonitor>> {
        let entries = self
            .client
            .read()
            .await
            .nyxd
            .get_all_network_monitor_agents()
            .await
            .context("failed to read the network monitor agents")?;

        Ok(entries
            .into_iter()
            .filter(|entry| entry.authorised_by.as_str() == self.address.as_ref())
            .collect())
    }

    /// Revokes every address in `addresses` in one transaction.
    async fn revoke(&self, addresses: &[SocketAddr]) -> anyhow::Result<()> {
        let msgs: Vec<(NetworkMonitorsExecuteMsg, Vec<Coin>)> = addresses
            .iter()
            .map(|&address| {
                (
                    NetworkMonitorsExecuteMsg::RevokeNetworkMonitor { address },
                    Vec::new(),
                )
            })
            .collect();

        // write access keeps any other transaction from taking this one's sequence number
        let client = self.client.write().await;
        let contract_address = client
            .nyxd
            .network_monitors_contract_address()
            .context("the network monitors contract address is not available")?
            .clone();
        client
            .nyxd
            .execute_multiple(
                &contract_address,
                msgs,
                Default::default(),
                format!(
                    "revoking {} stale network monitor agent addresses",
                    addresses.len()
                ),
            )
            .await
            .context("failed to revoke the stale agent addresses")?;

        Ok(())
    }

    /// Revokes every stale entry of this orchestrator in one transaction and drops their agents
    /// from the registry. Sends nothing when no entry is stale.
    async fn sweep(&self) -> anyhow::Result<()> {
        let cutoff = OffsetDateTime::now_utc() - self.config.stale_agent_age;
        // an agent not seen since the start counts as alive then, so nothing can be stale yet
        if cutoff < self.started_at {
            debug!("the orchestrator started within the stale agent age; nothing to revoke");
            return Ok(());
        }

        let entries = self.own_entries().await?;
        let stale = self.agents.stale_addresses(entries, cutoff).await;
        if stale.is_empty() {
            debug!("no stale agent addresses to revoke");
            return Ok(());
        }

        self.revoke(&stale).await?;
        info!("revoked {} stale agent addresses: {stale:?}", stale.len());
        self.agents.remove_revoked(&stale).await;
        Ok(())
    }

    /// Sweeps on its interval until the shutdown token is cancelled. The first sweep is one
    /// interval after start, and a sweep that fails is tried again at the next.
    pub(crate) async fn run(&self) {
        let mut sweep = offset_interval(self.config.interval);

        loop {
            tokio::select! {
                biased;
                _ = self.shutdown_token.cancelled() => break,
                _ = sweep.tick() => {
                    if let Err(err) = self.sweep().await {
                        error!("failed to sweep stale agents: {err:#}");
                    }
                }
            }
        }

        info!("stale agent sweep stopped");
    }
}
