// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

use super::env::vars::*;
use crate::orchestrator::NetworkMonitorOrchestrator;
use crate::orchestrator::config::{
    AggregationWindows, Config, FiveHopLivenessConfig, LivenessConfig,
};
use anyhow::{Context, anyhow, bail};
use nym_crypto::asymmetric::ed25519;
use nym_validator_client::nyxd::{Coin, bip39};
use std::mem;
use std::net::SocketAddr;
use std::num::{NonZeroU32, NonZeroUsize};
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;
use tracing::info;
use url::Url;
use zeroize::Zeroizing;

/// Parses a CLI/env value like `1000000unym` into a [`Coin`], surfacing the parse error as a string
/// so clap can report it.
fn parse_minimum_balance(raw: &str) -> Result<Coin, String> {
    Coin::from_str(raw).map_err(|err| err.to_string())
}

#[derive(clap::Args, Debug)]
pub(crate) struct Args {
    /// Bearer token required by the agents requesting work assignments and submitting results.
    #[clap(long, env = NYM_NETWORK_MONITOR_ORCHESTRATOR_AGENTS_TOKEN_ARG)]
    agents_token: String,

    /// Bearer token used for accessing the metrics and results endpoints.
    #[clap(long, env = NYM_NETWORK_MONITOR_ORCHESTRATOR_METRICS_AND_RESULTS_TOKEN_ARG)]
    metrics_and_results_token: String,

    /// How often each node should be stress-tested (e.g. `30m`, `1h`).
    #[clap(long, env = NYM_NETWORK_MONITOR_TEST_INTERVAL_ARG, value_parser = humantime::parse_duration, default_value = "2h")]
    test_interval: Duration,

    /// Maximum time a single test run is allowed to run before being considered timed out
    /// (e.g. `5m`). Used as the lease budget of both stress kinds, so it has to cover the slower
    /// run, which is the gateway one.
    #[clap(long, env = NYM_NETWORK_MONITOR_TEST_TIMEOUT_ARG, value_parser = humantime::parse_duration, default_value = "5m")]
    test_timeout: Duration,

    /// Whether mixnode stress testing may be assigned to agents (e.g.
    /// `--mixnode-stress-enabled false`). Takes an explicit value rather than being a bare flag, so
    /// that a deployment can switch it off through the environment without a redeploy.
    #[clap(long, env = NYM_NETWORK_MONITOR_MIXNODE_STRESS_ENABLED_ARG, action = clap::ArgAction::Set, default_value_t = true)]
    mixnode_stress_enabled: bool,

    /// Whether gateway stress testing may be assigned to agents (e.g.
    /// `--gateway-stress-enabled false`). Takes an explicit value rather than being a bare flag, so
    /// that a deployment can switch it off through the environment without a redeploy.
    #[clap(long, env = NYM_NETWORK_MONITOR_GATEWAY_STRESS_ENABLED_ARG, action = clap::ArgAction::Set, default_value_t = true)]
    gateway_stress_enabled: bool,

    /// Whether liveness testing may be assigned to agents (e.g. `--liveness-enabled false`).
    /// Takes an explicit value rather than being a bare flag, so that a deployment can switch
    /// liveness off through the environment without a redeploy.
    #[clap(long, env = NYM_NETWORK_MONITOR_LIVENESS_ENABLED_ARG, action = clap::ArgAction::Set, default_value_t = true)]
    liveness_enabled: bool,

    /// How often each node should be liveness-tested, per role (e.g. `15m`).
    #[clap(long, env = NYM_NETWORK_MONITOR_LIVENESS_TEST_INTERVAL_ARG, value_parser = humantime::parse_duration, default_value = "15m")]
    liveness_test_interval: Duration,

    /// Maximum time a single liveness wave is allowed to run before its targets are released for
    /// reassignment (e.g. `1m`). Bounds ONE concurrent wave, not the sum over its targets, and has
    /// to cover the slower of the two probes, which is the gateway one.
    #[clap(long, env = NYM_NETWORK_MONITOR_LIVENESS_TEST_TIMEOUT_ARG, value_parser = humantime::parse_duration, default_value = "1m")]
    liveness_test_timeout: Duration,

    /// Maximum number of targets handed out in a single mixnode liveness assignment.
    #[clap(long, env = NYM_NETWORK_MONITOR_LIVENESS_MIXNODE_WAVE_SIZE_ARG, default_value = "100")]
    liveness_mixnode_wave_size: NonZeroUsize,

    /// Maximum number of targets handed out in a single gateway liveness assignment. Lower than
    /// the mixnode wave, since each target costs the agent a live client session.
    #[clap(long, env = NYM_NETWORK_MONITOR_LIVENESS_GATEWAY_WAVE_SIZE_ARG, default_value = "50")]
    liveness_gateway_wave_size: NonZeroUsize,

    /// Whether five-hop mixnet runs are handed out and five-hop liveness applied (e.g. `false`).
    /// It needs liveness enabled, so it has to be switched off with it.
    #[clap(long, env = NYM_NETWORK_MONITOR_FIVE_HOP_LIVENESS_ENABLED_ARG, action = clap::ArgAction::Set, default_value_t = true)]
    five_hop_liveness_enabled: bool,

    /// Minimum time between the starts of two submitted five-hop mixnet runs (e.g. `5m`).
    #[clap(long, env = NYM_NETWORK_MONITOR_FIVE_HOP_LIVENESS_INTERVAL_ARG, value_parser = humantime::parse_duration, default_value = "5m")]
    five_hop_liveness_interval: Duration,

    /// Maximum number of gateways a five-hop mixnet run carries.
    #[clap(long, env = NYM_NETWORK_MONITOR_FIVE_HOP_LIVENESS_GATEWAYS_PER_RUN_ARG, default_value = "2")]
    five_hop_liveness_gateways_per_run: NonZeroUsize,

    /// How long a five-hop mixnet run stays in flight without a submission (e.g. `3m`).
    #[clap(long, env = NYM_NETWORK_MONITOR_FIVE_HOP_LIVENESS_RUN_TIMEOUT_ARG, value_parser = humantime::parse_duration, default_value = "3m")]
    five_hop_liveness_run_timeout: Duration,

    /// Bar for a gateway's latest gateway liveness and gateway stress scores while enough candidates reach it.
    #[clap(long, env = NYM_NETWORK_MONITOR_FIVE_HOP_LIVENESS_MIN_GATEWAY_SCORE_ARG, default_value_t = 1.0)]
    five_hop_liveness_min_gateway_score: f64,

    /// Share of candidate gateways, in [0, 1], that must reach the minimum for it to be the bar.
    #[clap(long, env = NYM_NETWORK_MONITOR_FIVE_HOP_LIVENESS_MIN_GATEWAY_SHARE_ARG, default_value_t = 0.4)]
    five_hop_liveness_min_gateway_share: f64,

    /// Bar for a gateway's latest gateway liveness and gateway stress scores when too few candidates reach the minimum.
    #[clap(long, env = NYM_NETWORK_MONITOR_FIVE_HOP_LIVENESS_FALLBACK_MIN_GATEWAY_SCORE_ARG, default_value_t = 0.98)]
    five_hop_liveness_fallback_min_gateway_score: f64,

    /// Margin, in [0, 1], by which a session's loss rate may exceed its run's other session's.
    #[clap(long, env = NYM_NETWORK_MONITOR_FIVE_HOP_LIVENESS_SESSION_LOSS_MARGIN_ARG, default_value_t = 0.05)]
    five_hop_liveness_session_loss_margin: f64,

    /// Rate per epoch at which a carried five-hop liveness fades towards full liveness.
    #[clap(long, env = NYM_NETWORK_MONITOR_FIVE_HOP_LIVENESS_DECAY_PER_EPOCH_ARG, default_value_t = 0.1)]
    five_hop_liveness_decay_per_epoch: f64,

    /// HTTP address to bind the HTTP server to (e.g. `0.0.0.0:8080`).
    #[clap(long, env = NYM_NETWORK_MONITOR_HTTP_SERVER_BIND_ADDRESS_ARG, default_value = "0.0.0.0:8080")]
    http_server_bind_address: SocketAddr,

    /// Public URL of this orchestrator's HTTP API, announced on chain (e.g.
    /// `https://monitor.example.com`). What the outside reaches, not the bind address.
    #[clap(long, env = NYM_NETWORK_MONITOR_PUBLIC_API_URL_ARG)]
    public_api_url: Url,

    /// HTTP endpoint of the nym-api to which test results are submitted.
    /// If not provided, the network's default is used.
    #[clap(long, env = NYM_NETWORK_MONITOR_NYM_API_ENDPOINT_ARG)]
    nym_api_endpoint: Option<Url>,

    /// Whether test results are posted to the nym-api, which then has to recognise this
    /// orchestrator at start-up (e.g. `--nym-api-submission-enabled true`). Takes an explicit
    /// value, like `--performance-submission-enabled`.
    #[clap(long, env = NYM_NETWORK_MONITOR_NYM_API_SUBMISSION_ENABLED_ARG, action = clap::ArgAction::Set, default_value_t = false)]
    nym_api_submission_enabled: bool,

    /// Mnemonic of the account used to authorise network monitor agents in the
    /// network monitors contract.
    #[clap(long, env = NYM_NETWORK_MONITOR_MNEMONIC_ARG)]
    mnemonic: bip39::Mnemonic,

    /// HTTPS RPC URL of a Nyx node (e.g. `https://rpc.nymtech.net`).
    /// If not provided, the default value from the environment will be retrieved (if available).
    #[clap(long, env = NYM_NETWORK_MONITOR_RPC_URL_ARG)]
    rpc_url: Option<Url>,

    /// Path to the SQLite database file.
    #[clap(long, env = NYM_NETWORK_MONITOR_DATABASE_PATH_ARG)]
    database_path: PathBuf,

    /// Base58-encoded Ed25519 private key used to authorise result submissions to the nym-api.
    #[clap(long, env = NYM_NETWORK_MONITOR_PRIVATE_KEY_ARG)]
    private_key: String,

    /// How often the list of bonded nym-nodes is refreshed from the mixnet contract
    /// (e.g. `10m`, `1h`).
    #[clap(long, env = NYM_NETWORK_MONITOR_NODE_REFRESH_RATE_ARG, value_parser = humantime::parse_duration, default_value = "2h")]
    node_refresh_rate: Duration,

    /// Timeout for querying a single node for its detailed information (sphinx key, noise key,
    /// etc.). A node that exceeds this budget keeps whatever an earlier cycle learned about it
    /// (e.g. `10s`).
    #[clap(long, env = NYM_NETWORK_MONITOR_NODE_INFO_QUERY_TIMEOUT_ARG, value_parser = humantime::parse_duration, default_value = "10s")]
    node_info_query_timeout: Duration,

    /// Bech32 address of the networks monitors contract used to authorise agents
    /// If not provided, the default value from the environment will be retrieved (if available).
    #[clap(long, env = NYM_NETWORK_MONITOR_NETWORK_MONITORS_CONTRACT_ADDRESS_ARG)]
    network_monitors_contract_address: Option<String>,

    /// Bech32 address of the mixnet contract used to retrieve the list of bonded nodes.
    /// If not provided, the default value from the environment will be retrieved (if available).
    #[clap(long, env = NYM_NETWORK_MONITOR_MIXNET_CONTRACT_ADDRESS_ARG)]
    mixnet_contract_address: Option<String>,

    /// Maximum age of a completed test run row, or of a five-hop mixnet run with its sessions,
    /// before it is evicted from the local database. Rows older than this are assumed to have
    /// already been submitted to the nym-api
    /// (e.g. `7d`, `24h`). Must exceed the longest aggregation window, since aggregates are
    /// computed from these rows.
    #[clap(long, env = NYM_NETWORK_MONITOR_TESTRUN_EVICTION_AGE_ARG, value_parser = humantime::parse_duration, default_value = "7d",)]
    testrun_eviction_age: Duration,

    /// Maximum number of nodes queried concurrently during a node refresh cycle.
    #[clap(long, env = NYM_NETWORK_MONITOR_CONCURRENT_NODE_QUERIES_ARG, default_value_t = 32)]
    number_of_concurrent_node_queries: usize,

    /// Maximum number of attempts (including the initial one) made to verify that this
    /// orchestrator's account is authorised in the network monitors contract before start-up.
    /// The process exits with an error once the budget is exhausted.
    #[clap(long, env = NYM_NETWORK_MONITOR_CHAIN_AUTH_CHECK_MAX_ATTEMPTS_ARG, default_value = "10")]
    chain_authorisation_check_max_attempts: NonZeroU32,

    /// Delay between consecutive chain authorisation checks during start-up (e.g. `1m`, `30s`).
    /// Applied both when the query itself fails and when it succeeds but the orchestrator is not
    /// (yet) listed.
    #[clap(long, env = NYM_NETWORK_MONITOR_CHAIN_AUTH_CHECK_RETRY_DELAY_ARG, value_parser = humantime::parse_duration, default_value = "1m")]
    chain_authorisation_check_retry_delay: Duration,

    /// How often the orchestrator flushes accumulated test results to the nym-api as a signed
    /// batch submission (e.g. `15m`, `1h`).
    #[clap(long, env = NYM_NETWORK_MONITOR_RESULT_SUBMISSION_INTERVAL_ARG, value_parser = humantime::parse_duration, default_value = "15m")]
    result_submission_interval: Duration,

    /// Maximum number of results to submit in a single POST request, applied per stream
    #[clap(long, env = NYM_NETWORK_MONITOR_RESULT_SUBMISSION_BATCH_SIZE_ARG, default_value = "50")]
    result_submission_batch_size: NonZeroUsize,

    /// How often the scheduling-telemetry task recomputes the per-kind capacity picture
    /// (e.g. `15s`). Should sit at or below the Prometheus scrape interval: a tick faster than the
    /// scrape costs only query load, while a slower one leaves the sampled series stale.
    #[clap(long, env = NYM_NETWORK_MONITOR_METRICS_REFRESH_INTERVAL_ARG, value_parser = humantime::parse_duration, default_value = "15s")]
    metrics_refresh_interval: Duration,

    /// How often in-flight leases past their deadline are released, freeing their nodes for
    /// reassignment (e.g. `30s`). Must not exceed the shortest configured lease budget, since a
    /// lease still held past its deadline keeps its node out of every assignment.
    #[clap(long, env = NYM_NETWORK_MONITOR_LEASE_RELEASE_INTERVAL_ARG, value_parser = humantime::parse_duration, default_value = "30s")]
    lease_release_interval: Duration,

    /// How often results and aggregates past their retention are deleted (e.g. `1h`). Independent
    /// of the lease cadence: these deletions are expensive and get more so as the tables grow, so
    /// they want to run rarely rather than promptly.
    #[clap(long, env = NYM_NETWORK_MONITOR_RETENTION_SWEEP_INTERVAL_ARG, value_parser = humantime::parse_duration, default_value = "1h")]
    retention_sweep_interval: Duration,

    /// How far back a stress aggregate reaches from the start of the epoch it is filed under
    /// (e.g. `24h`). Longer than the liveness window because the stress cadence is an order of
    /// magnitude slower, so it needs the span to collect comparable evidence.
    #[clap(long, env = NYM_NETWORK_MONITOR_STRESS_AGGREGATION_WINDOW_ARG, value_parser = humantime::parse_duration, default_value = "24h")]
    stress_aggregation_window: Duration,

    /// How far back a liveness aggregate reaches from the start of the epoch it is filed under
    /// (e.g. `6h`). Shorter than the stress window, which keeps the figure responsive to a node
    /// that has just broken.
    #[clap(long, env = NYM_NETWORK_MONITOR_LIVENESS_AGGREGATION_WINDOW_ARG, value_parser = humantime::parse_duration, default_value = "6h")]
    liveness_aggregation_window: Duration,

    /// Maximum age of a materialised epoch aggregate, config score or five-hop liveness value before
    /// it is evicted from the local database (e.g. `30d`).
    #[clap(long, env = NYM_NETWORK_MONITOR_AGGREGATE_RETENTION_ARG, value_parser = humantime::parse_duration, default_value = "30d")]
    aggregate_retention: Duration,

    /// How long a node's cached on-chain standing (balance + feegrant) stays valid before it is due
    /// to be re-queried, before jitter (e.g. `24h`).
    #[clap(long, env = NYM_NETWORK_MONITOR_CHAIN_CAPABILITY_REFRESH_INTERVAL_ARG, value_parser = humantime::parse_duration, default_value = "24h")]
    chain_capability_refresh_interval: Duration,

    /// Upper bound on the random jitter added to each node's capability re-query time, so a population
    /// cached together does not all fall due at once (e.g. `1h`).
    #[clap(long, env = NYM_NETWORK_MONITOR_CHAIN_CAPABILITY_REFRESH_JITTER_ARG, value_parser = humantime::parse_duration, default_value = "1h")]
    chain_capability_refresh_jitter: Duration,

    /// Maximum number of nodes whose on-chain standing is queried concurrently by the capability
    /// sweep.
    #[clap(long, env = NYM_NETWORK_MONITOR_CHAIN_CAPABILITY_QUERY_CONCURRENCY_ARG, default_value = "8")]
    chain_capability_query_concurrency: NonZeroUsize,

    /// Minimum on-chain balance a node must hold to count as able to transact for config scoring
    /// (e.g. `1000000unym`). Its denom is also the denom the capability sweep queries balances in.
    #[clap(long, env = NYM_NETWORK_MONITOR_MINIMUM_ON_CHAIN_BALANCE_ARG, value_parser = parse_minimum_balance, default_value = "1000000unym")]
    minimum_on_chain_balance: Coin,

    /// Config-score penalty for a node that cannot transact on chain (balance below the minimum and
    /// no feegrant), as a fraction in [0, 1]. Default 0.2 keeps 80% of the score.
    #[clap(long, env = NYM_NETWORK_MONITOR_CHAIN_INTERACTIONS_PENALTY_ARG, default_value_t = 0.2)]
    chain_interactions_penalty: f64,

    /// Whether each epoch's measurements are submitted to the performance contract
    /// (e.g. `--performance-submission-enabled true`). Takes an explicit value, like
    /// `--liveness-enabled`, so a deployment can switch it through the environment.
    #[clap(long, env = NYM_NETWORK_MONITOR_PERFORMANCE_SUBMISSION_ENABLED_ARG, action = clap::ArgAction::Set, default_value_t = false)]
    performance_submission_enabled: bool,

    /// Maximum number of nodes sent to the performance contract in one transaction, which bounds
    /// each transaction's gas.
    #[clap(long, env = NYM_NETWORK_MONITOR_PERFORMANCE_SUBMISSION_BATCH_SIZE_ARG, default_value = "200")]
    performance_submission_batch_size: NonZeroUsize,

    /// Share of a test kind's eligible nodes, in [0, 1], that must have an aggregate above zero for
    /// that test kind to be submitted to the performance contract; below it the test kind is
    /// omitted for every node, so a measuring fault reads as missing data rather than as zeros.
    #[clap(long, env = NYM_NETWORK_MONITOR_PERFORMANCE_SUBMISSION_COVERAGE_THRESHOLD_ARG, default_value_t = 0.5)]
    performance_submission_coverage_threshold: f64,

    /// How often the audit keys are read again from the network monitors contract (e.g. `10m`).
    #[clap(long, env = NYM_NETWORK_MONITOR_AUDIT_KEY_REFRESH_INTERVAL_ARG, value_parser = humantime::parse_duration, default_value = "10m")]
    audit_key_refresh_interval: Duration,

    /// How often this orchestrator's agents that have gone are revoked on chain (e.g. `24h`).
    #[clap(long, env = NYM_NETWORK_MONITOR_STALE_AGENT_SWEEP_INTERVAL_ARG, value_parser = humantime::parse_duration, default_value = "24h")]
    stale_agent_sweep_interval: Duration,

    /// How long an agent may go without being alive before the sweep revokes it (e.g. `24h`).
    #[clap(long, env = NYM_NETWORK_MONITOR_STALE_AGENT_AGE_ARG, value_parser = humantime::parse_duration, default_value = "24h")]
    stale_agent_age: Duration,

    /// How often the balance of the orchestrator's own account is read (e.g. `10m`).
    #[clap(long, env = NYM_NETWORK_MONITOR_BALANCE_CHECK_INTERVAL_ARG, value_parser = humantime::parse_duration, default_value = "10m")]
    balance_check_interval: Duration,
}

impl Args {
    /// Converts the parsed CLI arguments into a [`Config`].
    ///
    /// Returns an error if `mixnet_contract_address` is not a valid bech32 account address.
    ///
    /// Note: `orchestrator_token`, `mnemonic`, and `private_key` are not part of [`Config`]
    /// and must be handled separately by the caller.
    pub(crate) fn build_orchestrator_config(&self) -> anyhow::Result<Config> {
        let config = Config {
            nyxd_rpc_endpoint: self.rpc_url.clone(),
            nym_api_endpoint: self.nym_api_endpoint.clone(),
            nym_api_submission_enabled: self.nym_api_submission_enabled,
            http_server_bind_address: self.http_server_bind_address,
            public_api_url: self.public_api_url.clone(),
            test_interval: self.test_interval,
            test_timeout: self.test_timeout,
            mixnode_stress_enabled: self.mixnode_stress_enabled,
            gateway_stress_enabled: self.gateway_stress_enabled,
            liveness: LivenessConfig {
                enabled: self.liveness_enabled,
                test_interval: self.liveness_test_interval,
                test_timeout: self.liveness_test_timeout,
                mixnode_wave_size: self.liveness_mixnode_wave_size.get(),
                gateway_wave_size: self.liveness_gateway_wave_size.get(),
            },
            five_hop_liveness: FiveHopLivenessConfig {
                enabled: self.five_hop_liveness_enabled,
                interval: self.five_hop_liveness_interval,
                gateways_per_run: self.five_hop_liveness_gateways_per_run.get(),
                run_timeout: self.five_hop_liveness_run_timeout,
                min_gateway_score: self.five_hop_liveness_min_gateway_score,
                min_gateway_share: self.five_hop_liveness_min_gateway_share,
                fallback_min_gateway_score: self.five_hop_liveness_fallback_min_gateway_score,
                session_loss_margin: self.five_hop_liveness_session_loss_margin,
                decay_per_epoch: self.five_hop_liveness_decay_per_epoch,
            },
            database_path: self.database_path.clone(),
            node_refresh_rate: self.node_refresh_rate,
            node_info_query_timeout: self.node_info_query_timeout,
            network_monitors_contract_address: self
                .network_monitors_contract_address
                .as_ref()
                .map(|addr| addr.parse())
                .transpose()
                .map_err(|err| anyhow!("invalid network monitors contract address: {err}"))?,
            mixnet_contract_address: self
                .mixnet_contract_address
                .as_ref()
                .map(|addr| addr.parse())
                .transpose()
                .map_err(|err| anyhow!("invalid mixnet contract address: {err}"))?,
            testrun_eviction_age: self.testrun_eviction_age,
            number_of_concurrent_node_queries: self.number_of_concurrent_node_queries,
            chain_authorisation_check_max_attempts: self.chain_authorisation_check_max_attempts,
            chain_authorisation_check_retry_delay: self.chain_authorisation_check_retry_delay,
            result_submission_interval: self.result_submission_interval,
            metrics_refresh_interval: self.metrics_refresh_interval,
            lease_release_interval: self.lease_release_interval,
            retention_sweep_interval: self.retention_sweep_interval,
            result_submission_batch_size: self.result_submission_batch_size.get(),
            aggregation_windows: AggregationWindows {
                stress: self.stress_aggregation_window,
                liveness: self.liveness_aggregation_window,
            },
            aggregate_retention: self.aggregate_retention,
            chain_capability_refresh_interval: self.chain_capability_refresh_interval,
            chain_capability_refresh_jitter: self.chain_capability_refresh_jitter,
            chain_capability_query_concurrency: self.chain_capability_query_concurrency,
            minimum_on_chain_balance: self.minimum_on_chain_balance.clone(),
            chain_interactions_penalty: self.chain_interactions_penalty,
            performance_submission_enabled: self.performance_submission_enabled,
            performance_submission_batch_size: self.performance_submission_batch_size,
            performance_submission_coverage_threshold: self
                .performance_submission_coverage_threshold,
            audit_key_refresh_interval: self.audit_key_refresh_interval,
            stale_agent_sweep_interval: self.stale_agent_sweep_interval,
            stale_agent_age: self.stale_agent_age,
            balance_check_interval: self.balance_check_interval,
        };

        // built, then checked: a config that cannot produce sound aggregates is rejected here rather
        // than discovered once the first materialisation truncates
        config.validate()?;
        Ok(config)
    }

    /// Moves the orchestrator agents token out of `self`, zeroizing the original.
    ///
    /// Returns an error if the token is empty.
    pub(crate) fn take_agents_orchestrator_token(&mut self) -> anyhow::Result<Zeroizing<String>> {
        // we must never accept empty tokens
        if self.agents_token.is_empty() {
            bail!("provided orchestrator token is empty, please provide a non-empty value")
        }
        let taken = mem::take(&mut self.agents_token);
        Ok(Zeroizing::new(taken))
    }

    /// Moves the orchestrator metrics-and-results token out of `self`, zeroizing the original.
    ///
    /// Returns an error if the token is empty.
    pub(crate) fn take_metrics_and_results_orchestrator_token(
        &mut self,
    ) -> anyhow::Result<Zeroizing<String>> {
        // we must never accept empty tokens
        if self.metrics_and_results_token.is_empty() {
            bail!("provided orchestrator token is empty, please provide a non-empty value")
        }
        let taken = mem::take(&mut self.metrics_and_results_token);
        Ok(Zeroizing::new(taken))
    }

    /// Moves the raw Base58-encoded private key out of `self`, parses it into an Ed25519 key pair,
    /// and zeroizes the original string.
    ///
    /// Returns an error if the value is not a valid Base58-encoded Ed25519 private key.
    pub(crate) fn take_identity_key(&mut self) -> anyhow::Result<Arc<ed25519::KeyPair>> {
        // whatever happens, we'll zeroize the value
        let taken = Zeroizing::new(mem::take(&mut self.private_key));

        let private_key = ed25519::PrivateKey::from_base58_string(&taken)
            .context("malformed identity key provided")?;
        Ok(Arc::new(private_key.into()))
    }

    /// Consumes `self` and returns the mnemonic.
    pub(crate) fn into_mnemonic(self) -> bip39::Mnemonic {
        self.mnemonic
    }
}

pub(crate) async fn execute(mut args: Args) -> anyhow::Result<()> {
    info!("Starting network monitor orchestrator");
    let config = args.build_orchestrator_config()?;
    let identity_keys = args.take_identity_key()?;
    let agents_auth_token = args.take_agents_orchestrator_token()?;
    let metrics_and_results_auth_token = args.take_metrics_and_results_orchestrator_token()?;
    let mnemonic = args.into_mnemonic();

    let mut orchestrator = NetworkMonitorOrchestrator::new(
        config,
        identity_keys,
        agents_auth_token,
        metrics_and_results_auth_token,
        mnemonic,
    )
    .await?;
    orchestrator.run().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    // `Args` is a subcommand's argument group, so it needs a parser root to be exercised on its own
    #[derive(Parser)]
    struct TestCli {
        #[clap(flatten)]
        args: Args,
    }

    /// The arguments with no default, which every parse has to supply. The mnemonic is the
    /// all-zeros bip39 test vector - it still has to pass checksum validation to parse.
    const REQUIRED: &[&str] = &[
        "run-orchestrator",
        "--agents-token",
        "agents-token",
        "--metrics-and-results-token",
        "metrics-token",
        "--public-api-url",
        "https://monitor.example.com",
        "--mnemonic",
        "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        "--database-path",
        "/var/lib/nym-network-monitor/db.sqlite",
        "--private-key",
        "6HRy7XkUqDPr1JdKPKGdBnDaKvbNJhCTAqrnQNVJEmS7",
    ];

    /// Parses the arguments and builds the config, surfacing the build error rather than unwrapping
    /// it, for the cases that are about a config being rejected.
    fn try_build_config(overrides: &[&str]) -> anyhow::Result<Config> {
        let argv: Vec<&str> = REQUIRED.iter().chain(overrides.iter()).copied().collect();
        TestCli::try_parse_from(argv)
            .expect("failed to parse arguments")
            .args
            .build_orchestrator_config()
    }

    fn parse_config(overrides: &[&str]) -> Config {
        try_build_config(overrides).expect("failed to build the config")
    }

    fn parse(overrides: &[&str]) -> LivenessConfig {
        parse_config(overrides).liveness
    }

    #[test]
    fn liveness_knobs_carry_their_documented_defaults() {
        let liveness = parse(&[]);
        assert!(liveness.enabled);
        assert_eq!(liveness.test_interval, Duration::from_secs(15 * 60));
        assert_eq!(liveness.test_timeout, Duration::from_secs(60));

        // the two waves are sized independently, the gateway one lower because each of its targets
        // costs a live client session rather than a Noise connection
        assert_eq!(liveness.mixnode_wave_size, 100);
        assert_eq!(liveness.gateway_wave_size, 50);
    }

    // every one of these values is provisional, so being able to move it without a code change is
    // itself a requirement. the enable flag is the load-bearing case: as a bare presence flag it
    // would parse and then be impossible to switch off, which is the one thing it exists to do
    #[test]
    fn every_liveness_knob_is_overridable() {
        let liveness = parse(&[
            "--liveness-enabled",
            "false",
            // five-hop liveness needs liveness, so it is switched off with it
            "--five-hop-liveness-enabled",
            "false",
            "--liveness-test-interval",
            "3m",
            "--liveness-test-timeout",
            "30s",
            "--liveness-mixnode-wave-size",
            "7",
            "--liveness-gateway-wave-size",
            "3",
        ]);

        assert!(!liveness.enabled);
        assert_eq!(liveness.test_interval, Duration::from_secs(3 * 60));
        assert_eq!(liveness.test_timeout, Duration::from_secs(30));
        assert_eq!(liveness.mixnode_wave_size, 7);
        assert_eq!(liveness.gateway_wave_size, 3);
    }

    // the shipped defaults have to be a configuration that starts, or the binary is dead on arrival
    #[test]
    fn shipped_defaults_pass_validation() {
        assert!(try_build_config(&[]).is_ok());
    }

    // a lease still held past its deadline keeps its node out of every assignment, so a release
    // cadence longer than the lease it is meant to catch is a configuration that quietly loses
    // capacity rather than one that fails
    #[test]
    fn a_lease_release_interval_longer_than_the_shortest_lease_is_rejected() {
        // the shipped liveness lease is 1 minute
        let err = try_build_config(&["--lease-release-interval", "5m"])
            .expect_err("a release interval longer than the shortest lease was accepted");
        let message = err.to_string();
        assert!(
            message.contains("5m") && message.contains("1m"),
            "the error should name both values, got: {message}"
        );

        // with liveness switched off, and five-hop liveness with it, the stress lease is the one
        // that binds
        assert!(
            try_build_config(&[
                "--liveness-enabled",
                "false",
                "--five-hop-liveness-enabled",
                "false",
                "--lease-release-interval",
                "5m"
            ])
            .is_ok()
        );
    }

    // a window reaching further back than retention would be materialised over truncated evidence,
    // so the relationship is checked rather than left to surface as quietly wrong aggregates. the
    // boundary is equality: a margin of exactly zero leaves no room for the run at the window's far
    // edge to survive until materialisation reads it
    #[test]
    fn testrun_retention_not_exceeding_the_longest_window_is_rejected() {
        // below the 24h stress window
        let err = try_build_config(&["--testrun-eviction-age", "12h"])
            .expect_err("a retention below the longest window was accepted");
        // humantime renders 24h as "1day"
        let message = err.to_string();
        assert!(
            message.contains("12h") && message.contains("1day"),
            "the error should name both values, got: {message}"
        );

        // and equal to it, since the check is strict
        assert!(
            try_build_config(&["--testrun-eviction-age", "24h"]).is_err(),
            "a retention equal to the longest window was accepted"
        );
    }

    // a coverage is a share of nodes, so a threshold outside [0, 1] would either omit every test
    // kind or none, whatever was measured
    #[test]
    fn a_coverage_threshold_outside_zero_to_one_is_rejected() {
        for threshold in ["-0.1", "1.5"] {
            // joined with `=`, as a separate `-0.1` would parse as a flag
            let flag = format!("--performance-submission-coverage-threshold={threshold}");
            let err = try_build_config(&[&flag])
                .expect_err("a coverage threshold outside [0, 1] was accepted");
            let message = err.to_string();
            assert!(
                message.contains(threshold),
                "the error should name the value, got: {message}"
            );
        }

        // the bounds themselves are fractions
        for threshold in ["0", "1"] {
            assert!(
                try_build_config(&["--performance-submission-coverage-threshold", threshold])
                    .is_ok(),
                "the bound {threshold} was rejected"
            );
        }
    }

    // an assignment with no targets is not a valid assignment, so an empty wave is rejected at
    // parse time rather than producing one at dispatch. asserted per flag: the two waves are
    // separate knobs, so one of them keeping its NonZero parser proves nothing about the other
    #[test]
    fn a_zero_wave_size_is_rejected() {
        for flag in [
            "--liveness-mixnode-wave-size",
            "--liveness-gateway-wave-size",
        ] {
            let argv: Vec<&str> = REQUIRED.iter().copied().chain([flag, "0"]).collect();
            assert!(
                TestCli::try_parse_from(argv).is_err(),
                "{flag} accepted an empty wave"
            );
        }
    }
}
