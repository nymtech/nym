// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

use crate::aggregation::materialiser::{Materialiser, MaterialiserConfig};
use crate::http::api::{build_router, run_http_server};
use crate::http::state::AppState;
use crate::http::state::agents::KnownAgents;
use crate::http::state::summary::SummaryState;
use crate::orchestrator::audit_key_refresher::{AuditKeyRefresher, read_audit_keys};
use crate::orchestrator::balance_monitor::BalanceMonitor;
use crate::orchestrator::chain_capability_refresher::ChainCapabilityRefresher;
use crate::orchestrator::config::Config;
use crate::orchestrator::node_refresher::NodeRefresher;
use crate::orchestrator::result_submitter::ResultSubmitter;
use crate::orchestrator::scheduling_telemetry::SchedulingTelemetry;
use crate::orchestrator::stale_agent_sweep::StaleAgentSweep;
use crate::orchestrator::stale_results_eviction::StaleResultsEviction;
use crate::signing_client::SigningClient;
use crate::storage::NetworkMonitorStorage;
use crate::submission::PerformanceSubmitter;
use anyhow::{Context, bail};
use nym_crypto::asymmetric::ed25519;
use nym_http_api_common::middleware::bearer_auth::VerificationKeys;
use nym_task::ShutdownManager;
use nym_validator_client::client::NymApiClientExt;
use nym_validator_client::nyxd::contract_traits::{
    NetworkMonitorsQueryClient, NetworkMonitorsSigningClient, PagedNetworkMonitorsQueryClient,
    PerformanceQueryClient,
};
use nym_validator_client::nyxd::error::NyxdError;
use nym_validator_client::nyxd::nym_network_monitors_contract_common::AuthorisedNetworkMonitorOrchestrator;
use nym_validator_client::nyxd::{AccountId, bip39};
use nym_validator_client::rpc::TendermintRpcClientExt;
use std::sync::Arc;
use std::time::Duration;
use time::OffsetDateTime;
use tokio::time::{Instant, Interval, MissedTickBehavior, interval_at, sleep};
use tracing::{info, warn};
use zeroize::Zeroizing;

mod audit_key_refresher;
mod balance_monitor;
mod chain_capability_refresher;
pub(crate) mod config;
mod node_refresher;
pub(crate) mod prometheus;
mod result_submitter;
mod scheduling_telemetry;
mod stale_agent_sweep;
mod stale_results_eviction;

/// Balance, in unym, below which the orchestrator warns and refuses to start: about a week of
/// submission fees (100 NYM).
const BALANCE_WARNING_LEVEL: u128 = 100_000_000;

/// Balance, in unym, below which the orchestrator logs an error and keeps running: a day or two of
/// submission fees (20 NYM).
const BALANCE_ERROR_LEVEL: u128 = 20_000_000;

/// An interval whose first tick is one whole period away rather than immediate, and which delays
/// rather than bursts after a tick that ran long.
fn offset_interval(period: Duration) -> Interval {
    let mut interval = interval_at(Instant::now() + period, period);
    interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
    interval
}

pub(crate) struct NetworkMonitorOrchestrator {
    /// Runtime configuration for the orchestrator.
    pub(crate) config: Config,

    /// Validator client used to:
    /// - submit test results to the nym-api
    /// - query node information from the chain
    /// - send authorisation transactions to the network monitors contract
    /// - submit measurements to the performance contract
    pub(crate) client: SigningClient,

    /// Ed25519 key pair used to sign result submissions to the nym-api.
    pub(crate) identity_keys: Arc<ed25519::KeyPair>,

    /// Bearer token presented by agents when requesting work assignments and submitting results.
    pub(crate) agents_http_auth_token: Arc<Zeroizing<String>>,

    /// Bearer token required when attempting to access the metrics or results endpoints.
    pub(crate) metrics_and_results_http_auth_token: Arc<Zeroizing<String>>,

    /// Audit keys read from the network monitors contract, which audit tokens are verified against.
    pub(crate) audit_keys: VerificationKeys,

    /// Handle to the local SQLite database used to track nodes and test runs.
    pub(crate) storage: NetworkMonitorStorage,

    /// When the orchestrator started.
    pub(crate) started_at: OffsetDateTime,

    /// Manages graceful shutdown signalling across all orchestrator tasks.
    pub(crate) shutdown_manager: ShutdownManager,
}

impl NetworkMonitorOrchestrator {
    /// Initialises the orchestrator: connects to the database, builds the validator client and runs
    /// the start-up gates in order: the balance, the authorisations, the announced identity key and
    /// API URL, the audit keys, and nym-api's recognition while nym-api submission is enabled.
    pub(crate) async fn new(
        config: Config,
        identity_keys: Arc<ed25519::KeyPair>,
        agents_http_auth_token: Zeroizing<String>,
        metrics_and_results_http_auth_token: Zeroizing<String>,
        mnemonic: bip39::Mnemonic,
    ) -> anyhow::Result<Self> {
        let storage = NetworkMonitorStorage::init(&config.database_path).await?;

        let client_config = config.try_build_validator_client_config()?;
        let client = SigningClient::new(client_config, mnemonic)?;

        let this = NetworkMonitorOrchestrator {
            config,
            client,
            identity_keys,
            agents_http_auth_token: Arc::new(agents_http_auth_token),
            metrics_and_results_http_auth_token: Arc::new(metrics_and_results_http_auth_token),
            // filled by the start-up read below, before anything serves
            audit_keys: VerificationKeys::new(Vec::new()),
            storage,
            started_at: OffsetDateTime::now_utc(),
            shutdown_manager: ShutdownManager::build_new_default()?,
        };
        this.verify_on_chain_balance().await?;

        let announced = this.verify_orchestrator_chain_authorisation().await?;
        if this.config.performance_submission_enabled {
            this.verify_orchestrator_performance_authorisation().await?;
        } else {
            info!("submission to the performance contract is disabled");
        }
        this.reconcile_announced_identity_key(announced.identity_key)
            .await?;
        this.reconcile_announced_api_url(announced.api_url).await?;

        let query_client = this.client.read().await.nyxd.clone_query_client();
        this.audit_keys.store(read_audit_keys(&query_client).await?);

        this.maybe_verify_orchestrator_nym_api_authorisation()
            .await?;

        Ok(this)
    }

    /// Returns the on-chain bech32 address of the orchestrator's signing account.
    async fn address(&self) -> AccountId {
        self.client.read().await.nyxd.address()
    }

    /// Ensures the orchestrator holds at least the balance warning level, so it never starts in a
    /// state it would warn about.
    async fn verify_on_chain_balance(&self) -> anyhow::Result<()> {
        let address = self.address().await;
        let Some(balance) = self
            .client
            .read()
            .await
            .nyxd
            .get_balance(&address, "unym".to_string())
            .await?
        else {
            bail!("the orchestrator does not hold any unym balance");
        };
        if balance.amount < BALANCE_WARNING_LEVEL {
            bail!(
                "the orchestrator holds {balance}, less than the {BALANCE_WARNING_LEVEL}unym it needs to start"
            )
        }
        Ok(())
    }

    /// Waits for `contract` to confirm the orchestrator's account as authorised, returning what
    /// `check` found for it. `check` answers `None` while the account is not listed.
    ///
    /// Retries both on query failures (RPC flakiness) and on successful queries that don't list
    /// this orchestrator - the latter happens routinely when the admin has scheduled an
    /// authorisation transaction that hasn't landed yet, so giving it a bounded window to appear
    /// avoids crash-looping the process in that race. The total budget is
    /// `chain_authorisation_check_max_attempts` attempts spaced by
    /// `chain_authorisation_check_retry_delay`; once exhausted the function returns an error and
    /// `new()` aborts before any background tasks are spawned. A contract address missing from the
    /// network details fails at once.
    async fn await_chain_authorisation<T>(
        &self,
        contract: &str,
        check: impl AsyncFn(&AccountId) -> Result<Option<T>, NyxdError>,
    ) -> anyhow::Result<T> {
        let address = self.address().await;
        let max_attempts = self.config.chain_authorisation_check_max_attempts.get();
        let retry_delay = self.config.chain_authorisation_check_retry_delay;

        for attempt in 1..=max_attempts {
            match check(&address).await {
                Ok(Some(found)) => {
                    info!("orchestrator {address} is authorised in the {contract}");
                    return Ok(found);
                }
                Ok(None) => {
                    warn!(
                        attempt,
                        max_attempts,
                        "orchestrator {address} is not (yet) listed in the {contract}"
                    );
                }
                // a misconfiguration no retry can fix
                Err(err @ NyxdError::NoContractAddressAvailable(_)) => {
                    return Err(err).with_context(|| {
                        format!("cannot check the orchestrator's authorisation in the {contract}")
                    });
                }
                Err(err) => {
                    warn!(
                        attempt,
                        max_attempts,
                        "failed to query the {contract} for orchestrator authorisation: {err}"
                    );
                }
            }

            if attempt < max_attempts {
                sleep(retry_delay).await;
            }
        }

        bail!(
            "orchestrator {address} failed to confirm its authorisation in the {contract} after {max_attempts} attempts"
        )
    }

    /// Verifies that the orchestrator's account is authorised to send transactions to the network
    /// monitors contract (i.e. to authorise agents on-chain) and returns its entry there, with the
    /// identity key and API URL it has previously announced.
    async fn verify_orchestrator_chain_authorisation(
        &self,
    ) -> anyhow::Result<AuthorisedNetworkMonitorOrchestrator> {
        let query_client = self.client.read().await.nyxd.clone_query_client();
        self.await_chain_authorisation("network monitors contract", async |address| {
            let orchestrators = query_client.get_network_monitor_orchestrators().await?;
            Ok(orchestrators
                .authorised
                .into_iter()
                .find(|o| o.address.as_str() == address.as_ref()))
        })
        .await
    }

    /// Verifies that the orchestrator's account is an authorised network monitor in the performance
    /// contract, so a missing authorisation fails the deploy rather than an epoch of submissions.
    async fn verify_orchestrator_performance_authorisation(&self) -> anyhow::Result<()> {
        self.await_chain_authorisation("performance contract", async |address| {
            let monitor = self.client.get_network_monitor(address).await?;
            Ok(monitor.info.map(|_| ()))
        })
        .await
    }

    /// Ensures the identity key announced on-chain matches the key the orchestrator is running
    /// with. If the on-chain key is missing or stale, an update transaction is submitted so that
    /// agents and the nym-api can verify signatures against the correct key.
    async fn reconcile_announced_identity_key(
        &self,
        announced: Option<String>,
    ) -> anyhow::Result<()> {
        let current = self.identity_keys.public_key().to_base58_string();

        if announced.as_deref() == Some(current.as_str()) {
            info!("on-chain announced identity key matches the local identity key");
            return Ok(());
        }

        match &announced {
            Some(stale) => info!(
                "on-chain announced identity key ({stale}) does not match the local identity key ({current}); submitting an update"
            ),
            None => info!(
                "no identity key currently announced on-chain for this orchestrator; submitting the local one ({current})"
            ),
        }

        self.client
            .write()
            .await
            .nyxd
            .update_orchestrator_identity_key(current, None)
            .await
            .context(
                "failed to announce the orchestrator identity key to the network monitors contract",
            )?;

        info!("waiting for the key information to propagate");
        sleep(Duration::from_secs(30)).await;

        Ok(())
    }

    /// Ensures the API URL announced on-chain is the configured public URL, announcing it when the
    /// on-chain one is missing or differs.
    async fn reconcile_announced_api_url(&self, announced: Option<String>) -> anyhow::Result<()> {
        let configured = self.config.public_api_url.as_str();

        if announced.as_deref() == Some(configured) {
            info!("on-chain announced API URL matches the configured public URL");
            return Ok(());
        }

        match &announced {
            Some(stale) => info!(
                "on-chain announced API URL ({stale}) does not match the configured public URL ({configured}); submitting an update"
            ),
            None => info!(
                "no API URL currently announced on-chain for this orchestrator; submitting the configured one ({configured})"
            ),
        }

        self.client
            .write()
            .await
            .nyxd
            .update_orchestrator_api_url(configured.to_string(), None)
            .await
            .context(
                "failed to announce the orchestrator API URL to the network monitors contract",
            )?;

        Ok(())
    }

    /// Verifies that the orchestrator's identity key is authorised to submit test results to the
    /// nym-api, while nym-api submission is enabled.
    async fn maybe_verify_orchestrator_nym_api_authorisation(&self) -> anyhow::Result<()> {
        if !self.config.nym_api_submission_enabled {
            info!("posting results to the nym-api is disabled");
            return Ok(());
        }

        // ensure our key is authorised to submit test results to the nym-api
        let auth_result = self
            .client
            .read()
            .await
            .nym_api
            .get_known_network_monitor(&self.identity_keys.public_key().to_base58_string())
            .await?;
        if !auth_result.authorised {
            bail!(
                "orchestrator identity key is not authorised to submit test results to the nym-api"
            );
        }
        Ok(())
    }

    /// Starts all orchestrator background tasks (HTTP server, node refresher, etc.)
    /// and blocks until a shutdown signal is received.
    pub(crate) async fn run(&mut self) -> anyhow::Result<()> {
        // this shouldn't fail as we have no tasks using this client yet
        let query_client = self
            .client
            .try_read()
            .context("failed to acquire read lock on client")?
            .nyxd
            .clone_query_client();

        // the materialiser reads epochs and config-score params from the same contract. cloned off
        // the handle above rather than taken from the shared client, so it needs no lock and neither
        // task's queries wait behind the other's
        let materialiser_query_client = query_client.clone_query_client();

        // 1. build the shared state
        // 1.1. retrieve all registered agents (by this orchestrator) from the contract
        // (we assume the orchestrator has restarted and the agents are still out there as authorised)
        let address = self.address().await;
        let agents = query_client
            .get_all_network_monitor_agents()
            .await?
            .into_iter()
            .filter(|a| a.authorised_by.as_str() == address.as_ref())
            .collect::<Vec<_>>();
        let agents_state = KnownAgents::try_from(agents)?;
        let summary_state = SummaryState::new(self.started_at);
        let app_state = AppState::new(
            &self.config,
            agents_state.clone(),
            self.storage.clone(),
            self.client.clone(),
            summary_state.clone(),
        );

        // 2. build node information refresher
        let node_refresher = NodeRefresher::new(
            &self.config,
            query_client.clone_query_client(),
            self.storage.clone(),
            self.shutdown_manager.clone_shutdown_token(),
        );

        // 3. build the http server
        let http_router = build_router(
            app_state,
            self.agents_http_auth_token.clone(),
            self.metrics_and_results_http_auth_token.clone(),
            self.audit_keys.clone(),
            *self.identity_keys.public_key(),
        );

        // 4. build task for evicting stale test run results
        let stale_results_eviction = StaleResultsEviction::new(
            self.config.eviction_config(),
            self.storage.clone(),
            self.shutdown_manager.clone_shutdown_token(),
        );

        // 5. build the materialiser, which drives both the windowed probe aggregates and the
        //    config-score snapshot off one interval reading per tick, and submits them to the
        //    performance contract when enabled
        let submitter = self.config.performance_submission_enabled.then(|| {
            PerformanceSubmitter::new(
                self.client.clone(),
                self.storage.clone(),
                address.clone(),
                self.config.performance_submission_batch_size,
                self.config.performance_submission_coverage_threshold,
            )
        });
        let materialiser = Materialiser::new(
            MaterialiserConfig {
                windows: self.config.aggregation_windows,
                testrun_retention: self.config.testrun_eviction_age,
                minimum_balance: self.config.minimum_on_chain_balance.clone(),
                chain_interactions_penalty: self.config.chain_interactions_penalty,
                five_hop_liveness: self.config.five_hop_liveness_materialiser_config(),
            },
            self.storage.clone(),
            materialiser_query_client.clone_query_client(),
            materialiser_query_client,
            submitter,
            self.shutdown_manager.clone_shutdown_token(),
        );

        // 6. build the chain-capability refresher: keeps each node's on-chain standing (balance +
        //    feegrant) warm in its own cache so config-score materialisation only ever reads it.
        //    Its balances are queried in the denom of the minimum-balance config.
        let chain_capability_refresher = ChainCapabilityRefresher::new(
            self.config.chain_capability_config(),
            query_client.clone_query_client(),
            self.storage.clone(),
            self.shutdown_manager.clone_shutdown_token(),
        );

        // 7. build task for submitting accumulated results to the nym-api, while that is enabled
        let result_submitter = if self.config.nym_api_submission_enabled {
            Some(ResultSubmitter::new(
                self.client.read().await.nym_api.clone(),
                self.storage.clone(),
                self.identity_keys.clone(),
                self.config.result_submission_interval,
                self.config.result_submission_batch_size,
                self.shutdown_manager.clone_shutdown_token(),
            ))
        } else {
            None
        };

        // 8. build the stale-agent sweep, which revokes this orchestrator's agents that have gone
        let stale_agent_sweep = StaleAgentSweep::new(
            self.config.stale_agent_sweep_config(),
            self.client.clone(),
            agents_state.clone(),
            address.clone(),
            self.started_at,
            self.shutdown_manager.clone_shutdown_token(),
        );

        // 9. build the scheduling-telemetry task: publishes the per-kind capacity picture on its
        //    own tick, which is short enough to resolve a liveness lease, and stores the summary
        //    the public routes serve. It owns the in-flight gauges too, which the eviction sweep
        //    used to publish at its own much coarser cadence.
        let scheduling_telemetry = SchedulingTelemetry::new(
            self.config.telemetry_config(),
            self.storage.clone(),
            agents_state,
            materialiser.status(),
            summary_state,
            self.shutdown_manager.clone_shutdown_token(),
        );

        // 10. build the audit-key refresher, the one writer of the keys audit tokens are verified
        //     against
        let audit_key_refresher = AuditKeyRefresher::new(
            self.config.audit_key_refresh_interval,
            query_client.clone_query_client(),
            self.audit_keys.clone(),
            self.shutdown_manager.clone_shutdown_token(),
        );

        // 11. build the balance monitor, which watches the account paying the transaction fees
        let balance_monitor = BalanceMonitor::new(
            self.config.balance_check_interval,
            query_client,
            address,
            self.shutdown_manager.clone_shutdown_token(),
        );

        // 12. release any leases left behind by a prior crashed/restarted orchestrator before
        //     starting anything else, so those nodes are assignable before agents start polling for
        //     work. Retention pruning is not part of this: nothing is waiting on it, and it is the
        //     expensive half. Note: this is a blocking call — a hung DB at start-up will prevent
        //     the orchestrator from serving, which is the desired fail-fast here.
        stale_results_eviction
            .release_expired_leases()
            .await
            .context("failed to release expired testrun leases")?;

        // 13. start all the tasks
        // http server
        let http_server_fut = run_http_server(
            http_router,
            self.config.http_server_bind_address,
            self.shutdown_manager.clone_shutdown_token(),
        );
        self.shutdown_manager
            .try_spawn_named(http_server_fut, "http-server");
        // node refresher
        self.shutdown_manager.try_spawn_named(
            async move {
                node_refresher.run().await;
            },
            "node-refresher",
        );
        // stale results eviction
        self.shutdown_manager.try_spawn_named(
            async move { stale_results_eviction.run().await },
            "stale-data-eviction",
        );
        // nym-api result submitter, while posting to the nym-api is enabled
        if let Some(result_submitter) = result_submitter {
            self.shutdown_manager.try_spawn_named(
                async move { result_submitter.run().await },
                "result-submitter",
            );
        }
        // chain-capability cache refresher
        self.shutdown_manager.try_spawn_named(
            async move { chain_capability_refresher.run().await },
            "chain-capability-refresher",
        );
        // per-epoch materialisation (probe aggregates + config-score snapshot) and submission
        self.shutdown_manager
            .try_spawn_named(async move { materialiser.run().await }, "materialiser");
        // per-kind scheduling telemetry
        self.shutdown_manager.try_spawn_named(
            async move { scheduling_telemetry.run().await },
            "scheduling-telemetry",
        );
        // revocation of this orchestrator's agents that have gone
        self.shutdown_manager.try_spawn_named(
            async move { stale_agent_sweep.run().await },
            "stale-agent-sweep",
        );
        // audit keys, read again from the contract
        self.shutdown_manager.try_spawn_named(
            async move { audit_key_refresher.run().await },
            "audit-key-refresher",
        );
        // the orchestrator's own balance
        self.shutdown_manager.try_spawn_named(
            async move { balance_monitor.run().await },
            "balance-monitor",
        );

        self.shutdown_manager.run_until_shutdown().await;
        Ok(())
    }
}
