// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

use crate::aggregation::materialiser::five_hop_liveness::FiveHopLivenessMaterialiserConfig;
use crate::http::state::work::FiveHopMixnetRunConfig;
use crate::orchestrator::chain_capability_refresher::ChainCapabilityConfig;
use crate::orchestrator::scheduling_telemetry::TelemetryConfig;
use crate::orchestrator::stale_agent_sweep::StaleAgentSweepConfig;
use crate::orchestrator::stale_results_eviction::EvictionConfig;
use crate::storage::models::{KindSchedule, TestKind};
use anyhow::{Context, bail};
use nym_network_defaults::{NymNetworkDetails, env_configured};
use nym_validator_client::nyxd::{AccountId, Coin};
use nym_validator_client::{client, nyxd};
use std::net::SocketAddr;
use std::num::{NonZeroU32, NonZeroUsize};
use std::path::PathBuf;
use std::time::Duration;
use strum::IntoEnumIterator;
use tracing::info;
use url::Url;

/// The liveness kinds' scheduling knobs. Grouped rather than flattened into [`Config`] because
/// every one of them is per-kind: the stress kinds keep `test_interval` and `test_timeout`, and
/// this is the same set of decisions taken for liveness, shared by both of its kinds except for
/// the wave size.
///
/// Every value is provisional and deployment-tunable by design - no behaviour may depend on a
/// specific one.
#[derive(Debug, Copy, Clone)]
pub(crate) struct LivenessConfig {
    /// Whether liveness work may be assigned at all. On by default, so switching it off is a
    /// deployment-time decision; an agent that predates wave support cannot deserialise a liveness
    /// assignment, so a fleet mid-upgrade is a reason to set it.
    pub(crate) enabled: bool,

    /// How often each node should be tested by each liveness kind (e.g. `15m`). Well below the
    /// stress `test_interval`, since liveness is the low-volume probe.
    pub(crate) test_interval: Duration,

    /// Lease stamped on a liveness assignment's in-progress rows. Bounds ONE concurrent wave rather
    /// than the sum over its targets, because the agent probes the whole wave at once, so it does
    /// not scale with the wave size. It does have to cover the SLOWER of the two probes: a gateway
    /// wave pays session setup and measures two interfaces where a mixnode wave measures one.
    pub(crate) test_timeout: Duration,

    /// Maximum number of targets in a mixnode liveness wave.
    pub(crate) mixnode_wave_size: usize,

    /// Maximum number of targets in a gateway liveness wave. Lower than the mixnode wave: since a
    /// wave is one concurrent batch, this is what an agent holds open at once, and a gateway target
    /// costs a full client session where a mixnode target costs a Noise connection. v1 ran a
    /// 50-client window over its whole gateway population per cycle.
    pub(crate) gateway_wave_size: usize,
}

/// Five-hop liveness: the five-hop mixnet runs' cadence, the gateway bar, the session discard margin
/// and how fast a carried value fades.
#[derive(Debug, Copy, Clone)]
pub(crate) struct FiveHopLivenessConfig {
    /// Whether five-hop mixnet runs are handed out and five-hop liveness is materialised and applied.
    pub(crate) enabled: bool,

    /// Minimum time between the starts of two submitted five-hop mixnet runs.
    pub(crate) interval: Duration,

    /// Maximum number of gateways a five-hop mixnet run carries.
    pub(crate) gateways_per_run: usize,

    /// How long a five-hop mixnet run stays in flight without a submission.
    pub(crate) run_timeout: Duration,

    /// Bar for a gateway's latest gateway liveness and gateway stress scores while enough
    /// candidates reach it.
    pub(crate) min_gateway_score: f64,

    /// Share of candidate gateways, in `[0, 1]`, that must reach the minimum for it to be the bar.
    pub(crate) min_gateway_share: f64,

    /// Bar for a gateway's latest gateway liveness and gateway stress scores when too few
    /// candidates reach the minimum.
    pub(crate) fallback_min_gateway_score: f64,

    /// Margin, in `[0, 1]`, by which a session's loss rate may exceed its run's other session's.
    pub(crate) session_loss_margin: f64,

    /// Rate per epoch at which a carried five-hop liveness fades towards full liveness.
    pub(crate) decay_per_epoch: f64,
}

/// How far back each kind's aggregate reaches from the start of the epoch it is filed under.
///
/// The two liveness kinds share one window, as they share the rest of their scheduling, which is also
/// what keeps their combined figure exact; so do the two stress kinds. Nothing validates a window
/// against its kind's test interval: a cadence is a target rather than a guarantee, and the sample
/// count recorded with each aggregate is the ground truth.
#[derive(Debug, Copy, Clone)]
pub(crate) struct AggregationWindows {
    /// Longer than the liveness window because the stress cadence is an order of magnitude slower.
    pub(crate) stress: Duration,

    /// Shorter, which keeps the figure responsive to a node that has just broken.
    pub(crate) liveness: Duration,
}

impl AggregationWindows {
    /// The window that applies to `kind`.
    pub(crate) fn for_kind(&self, kind: TestKind) -> Duration {
        match kind {
            TestKind::MixnodeLiveness | TestKind::GatewayLiveness => self.liveness,
            TestKind::MixnodeStress | TestKind::GatewayStress => self.stress,
        }
    }

    /// The longest window configured, which completed-run retention has to outlast.
    pub(crate) fn longest(&self) -> Duration {
        Duration::max(self.stress, self.liveness)
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Config {
    /// HTTPS RPC URL of a Nyx node (e.g. `https://rpc.nymtech.net`).
    /// If not provided, the default value from the environment will be retrieved (if available).
    pub(crate) nyxd_rpc_endpoint: Option<Url>,

    /// HTTP endpoint of the nym-api to which test results are submitted.
    /// If not provided, the network's default is used.
    pub(crate) nym_api_endpoint: Option<Url>,

    /// Whether test results are posted to the nym-api, which then has to recognise this
    /// orchestrator at start-up.
    pub(crate) nym_api_submission_enabled: bool,

    /// HTTP address to bind the HTTP server to (e.g. `0.0.0.0:8080`).
    pub(crate) http_server_bind_address: SocketAddr,

    /// Public URL of the HTTP API, announced on chain.
    pub(crate) public_api_url: Url,

    /// How often each node should be stress-tested (e.g. `30m`, `1h`).
    pub(crate) test_interval: Duration,

    /// Maximum time a single test run is allowed to run before being considered timed out
    /// (e.g. `5m`). The lease budget of both stress kinds, so it has to cover the slower run, which
    /// is the gateway one.
    pub(crate) test_timeout: Duration,

    /// Whether mixnode stress work may be assigned at all. On by default, so switching it off is a
    /// deployment-time decision.
    pub(crate) mixnode_stress_enabled: bool,

    /// Whether gateway stress work may be assigned at all. On by default, so switching it off is a
    /// deployment-time decision, such as while its provisional pass mark is being corrected.
    pub(crate) gateway_stress_enabled: bool,

    /// Scheduling knobs of the liveness kind, whose cadence and lease are its own.
    pub(crate) liveness: LivenessConfig,

    /// Five-hop mixnet runs and five-hop liveness.
    pub(crate) five_hop_liveness: FiveHopLivenessConfig,

    /// How far back each kind's aggregate reaches.
    pub(crate) aggregation_windows: AggregationWindows,

    /// Path to the SQLite database file.
    pub(crate) database_path: PathBuf,

    /// How often the list of bonded nym-nodes is refreshed from the mixnet contract
    /// (e.g. `10m`, `1h`).
    pub(crate) node_refresh_rate: Duration,

    /// Timeout for querying a single node for its detailed information (sphinx key, noise key,
    /// etc.). A node that exceeds this budget keeps whatever an earlier cycle learned about it
    /// (e.g. `10s`).
    pub(crate) node_info_query_timeout: Duration,

    /// Bech32 address of the mixnet contract used to retrieve the list of bonded nodes.
    /// If not provided, the default value from the environment will be retrieved (if available).
    pub(crate) mixnet_contract_address: Option<AccountId>,

    /// Bech32 address of the networks monitors contract used to authorise agents
    /// If not provided, the default value from the environment will be retrieved (if available).
    pub(crate) network_monitors_contract_address: Option<AccountId>,

    /// Maximum age of a completed test run row, or of a five-hop mixnet run with its sessions,
    /// before it is evicted from the local database. Rows older than this are assumed to have
    /// already been submitted to the nym-api (e.g. `7d`, `24h`).
    pub(crate) testrun_eviction_age: Duration,

    /// Maximum age of a materialised epoch aggregate, config score or five-hop liveness value before
    /// it is evicted (e.g. `30d`).
    pub(crate) aggregate_retention: Duration,

    /// Maximum number of nodes queried concurrently during a node refresh cycle.
    pub(crate) number_of_concurrent_node_queries: usize,

    /// Maximum number of attempts (including the initial one) made to verify that the
    /// orchestrator's account is authorised in the network monitors contract before start-up.
    /// The process exits with an error once the budget is exhausted.
    pub(crate) chain_authorisation_check_max_attempts: NonZeroU32,

    /// Delay between consecutive chain authorisation checks during start-up. Applied both when
    /// the query itself fails and when it succeeds but the orchestrator is not (yet) listed.
    pub(crate) chain_authorisation_check_retry_delay: Duration,

    /// How often the orchestrator flushes accumulated test results to the nym-api as a signed
    /// batch submission (e.g. `15m`, `1h`).
    pub(crate) result_submission_interval: Duration,

    /// Maximum number of results to submit in a single POST request, applied per stream
    pub(crate) result_submission_batch_size: usize,

    /// How often the scheduling-telemetry task recomputes the per-kind capacity picture
    /// (e.g. `15s`). Must not exceed the deployment's Prometheus scrape interval, or the sampled
    /// series go stale between scrapes.
    pub(crate) metrics_refresh_interval: Duration,

    /// How often expired in-flight leases are released (e.g. `30s`). Must not exceed the shortest
    /// configured lease budget: every lease held past its deadline is a node excluded from
    /// assignment.
    pub(crate) lease_release_interval: Duration,

    /// How often rows past their retention are deleted (e.g. `1h`). Deliberately independent of the
    /// lease cadence, since deleting days-old rows is expensive and need happen only rarely.
    pub(crate) retention_sweep_interval: Duration,

    /// How long a node's cached on-chain standing (balance + feegrant) stays valid before it is due
    /// to be re-queried, before jitter (e.g. `24h`).
    pub(crate) chain_capability_refresh_interval: Duration,

    /// Upper bound on the random jitter added to each node's capability re-query time, spreading the
    /// sweep's load so a population cached together does not all fall due at once (e.g. `1h`).
    pub(crate) chain_capability_refresh_jitter: Duration,

    /// Maximum number of nodes whose on-chain standing is queried concurrently by the capability
    /// sweep.
    pub(crate) chain_capability_query_concurrency: NonZeroUsize,

    /// Minimum on-chain balance a node must hold to count as able to transact for config scoring.
    /// Its denom is also the denom the capability sweep queries balances in.
    pub(crate) minimum_on_chain_balance: Coin,

    /// Config-score penalty applied to a node that cannot transact on chain (balance below the
    /// minimum and no feegrant). A fraction in `[0, 1]`; 0.2 keeps 80% of the score.
    pub(crate) chain_interactions_penalty: f64,

    /// Whether each epoch's measurements are submitted to the performance contract.
    pub(crate) performance_submission_enabled: bool,

    /// Maximum number of nodes sent to the performance contract in one transaction.
    pub(crate) performance_submission_batch_size: NonZeroUsize,

    /// Share of a test kind's eligible nodes, in `[0, 1]`, that must have an aggregate above zero for
    /// that test kind to be submitted; below it the test kind is omitted for every node.
    pub(crate) performance_submission_coverage_threshold: f64,

    /// How often the audit keys are read again from the network monitors contract.
    pub(crate) audit_key_refresh_interval: Duration,

    /// How often this orchestrator's agents that have gone are revoked on chain.
    pub(crate) stale_agent_sweep_interval: Duration,

    /// How long an agent may go without being alive before the sweep revokes it.
    pub(crate) stale_agent_age: Duration,

    /// How often the balance of the orchestrator's own account is read.
    pub(crate) balance_check_interval: Duration,
}

impl Config {
    /// How `kind` is scheduled, or `None` while it is switched off.
    ///
    /// The two liveness kinds share one cadence, one lease and one switch, and differ only in wave
    /// size. The two stress kinds share the stress cadence and lease and have a switch each, and a
    /// stress assignment always carries a single target.
    fn schedule(&self, kind: TestKind) -> Option<KindSchedule> {
        let liveness = |wave_size| {
            self.liveness.enabled.then_some(KindSchedule {
                kind,
                staleness_age: self.liveness.test_interval,
                lease_budget: self.liveness.test_timeout,
                wave_size,
            })
        };

        let stress = KindSchedule {
            kind,
            staleness_age: self.test_interval,
            lease_budget: self.test_timeout,
            wave_size: 1,
        };

        match kind {
            TestKind::MixnodeLiveness => liveness(self.liveness.mixnode_wave_size),
            TestKind::GatewayLiveness => liveness(self.liveness.gateway_wave_size),
            TestKind::MixnodeStress => self.mixnode_stress_enabled.then_some(stress),
            TestKind::GatewayStress => self.gateway_stress_enabled.then_some(stress),
        }
    }

    /// The schedule of every kind that is switched on, in the kinds' declaration order, which is the
    /// order the scheduler breaks ties in.
    pub(crate) fn schedules(&self) -> Vec<KindSchedule> {
        TestKind::iter()
            .filter_map(|kind| self.schedule(kind))
            .collect()
    }

    /// Builds the validator client configuration from the orchestrator config.
    /// Falls back to environment-provided network details when RPC endpoint or
    /// contract addresses are not explicitly set.
    pub(crate) fn try_build_validator_client_config(&self) -> anyhow::Result<client::Config> {
        let mut base_network_details = if env_configured() {
            info!("using base NymNetworkDetails from env vars");
            NymNetworkDetails::new_from_env()
        } else {
            info!("using mainnet as base for NymNetworkDetails");
            NymNetworkDetails::new_mainnet()
        };

        let nyxd_endpoint = if let Some(provided) = &self.nyxd_rpc_endpoint {
            provided.clone()
        } else {
            base_network_details
                .endpoints
                .first()
                .context("no nyxd endpoints provided")?
                .nyxd_url
                .parse()?
        };

        if let Some(mixnet_contract_address) = &self.mixnet_contract_address {
            info!("overwriting mixnet contract address with {mixnet_contract_address}");
            base_network_details.contracts.mixnet_contract_address =
                Some(mixnet_contract_address.to_string());
        }

        if let Some(network_monitors_contract_address) = &self.network_monitors_contract_address {
            info!(
                "overwriting network monitors contract address with {network_monitors_contract_address}"
            );
            base_network_details
                .contracts
                .network_monitors_contract_address =
                Some(network_monitors_contract_address.to_string());
        }

        let nym_api_endpoint = if let Some(provided) = &self.nym_api_endpoint {
            provided.clone()
        } else {
            base_network_details
                .endpoints
                .first()
                .and_then(|endpoint| endpoint.api_url())
                .context("no nym-api endpoint provided")?
        };

        let nyxd_config = nyxd::Config::try_from_nym_network_details(&base_network_details)?;
        let client_config = client::Config::new(nyxd_endpoint, nym_api_endpoint, nyxd_config);

        info!("using the following config: {client_config:#?}");
        Ok(client_config)
    }

    /// How five-hop mixnet runs are handed out, or `None` while five-hop liveness is switched off.
    pub(crate) fn five_hop_mixnet_run_config(&self) -> Option<FiveHopMixnetRunConfig> {
        let five_hop = &self.five_hop_liveness;
        five_hop.enabled.then_some(FiveHopMixnetRunConfig {
            interval: five_hop.interval,
            run_timeout: five_hop.run_timeout,
            gateways_per_run: five_hop.gateways_per_run,
            min_gateway_score: five_hop.min_gateway_score,
            min_gateway_share: five_hop.min_gateway_share,
            fallback_min_gateway_score: five_hop.fallback_min_gateway_score,
            session_loss_margin: five_hop.session_loss_margin,
        })
    }

    /// How five-hop liveness is materialised, or `None` while it is switched off.
    pub(crate) fn five_hop_liveness_materialiser_config(
        &self,
    ) -> Option<FiveHopLivenessMaterialiserConfig> {
        let five_hop = &self.five_hop_liveness;
        five_hop
            .enabled
            .then_some(FiveHopLivenessMaterialiserConfig {
                decay_per_epoch: five_hop.decay_per_epoch,
            })
    }

    pub(crate) fn telemetry_config(&self) -> TelemetryConfig {
        TelemetryConfig {
            refresh_interval: self.metrics_refresh_interval,
            schedules: self.schedules(),
            liveness_test_interval: self.liveness.test_interval,
            stress_test_interval: self.test_interval,
            aggregation_windows: self.aggregation_windows,
            five_hop_liveness: self.five_hop_liveness,
            performance_submission_enabled: self.performance_submission_enabled,
            performance_submission_coverage_threshold: self
                .performance_submission_coverage_threshold,
            minimum_node_balance: self.minimum_on_chain_balance.clone(),
            chain_interactions_penalty: self.chain_interactions_penalty,
        }
    }

    pub(crate) fn stale_agent_sweep_config(&self) -> StaleAgentSweepConfig {
        StaleAgentSweepConfig {
            interval: self.stale_agent_sweep_interval,
            stale_agent_age: self.stale_agent_age,
        }
    }

    pub(crate) fn eviction_config(&self) -> EvictionConfig {
        EvictionConfig {
            testrun_eviction_age: self.testrun_eviction_age,
            aggregate_retention: self.aggregate_retention,
            lease_release_interval: self.lease_release_interval,
            retention_sweep_interval: self.retention_sweep_interval,
        }
    }

    /// The shortest lease any enabled kind hands out, which is what a lease-release cadence has to
    /// stay inside. Taken from the schedules rather than from the raw knobs, so a lease belonging
    /// to a kind that is switched off does not constrain anything.
    fn shortest_lease_budget(&self) -> Option<Duration> {
        self.schedules()
            .iter()
            .map(|schedule| schedule.lease_budget)
            .min()
    }

    pub(crate) fn chain_capability_config(&self) -> ChainCapabilityConfig {
        ChainCapabilityConfig {
            denom: self.minimum_on_chain_balance.denom.clone(),
            ttl: self.chain_capability_refresh_interval,
            jitter: self.chain_capability_refresh_jitter,
            concurrency: self.chain_capability_query_concurrency,
        }
    }

    /// Rejects a configuration whose completed-run retention does not outlast the longest
    /// aggregation window.
    ///
    /// Aggregates are computed from the stored runs, so a window reaching further back than
    /// retention would be materialised over whatever survived eviction: a plausible figure derived
    /// from part of the evidence. The excess of retention over the window is how far back a restart
    /// can still backfill epochs, and its sizing is left to the operator.
    ///
    /// Also rejects a chain interactions penalty, a coverage threshold or a five-hop liveness score,
    /// share or margin that is not a fraction, a five-hop liveness decay that is zero, negative or
    /// not finite, and five-hop liveness enabled while liveness or gateway stress is disabled.
    pub(crate) fn validate(&self) -> anyhow::Result<()> {
        let longest_window = self.aggregation_windows.longest();
        if self.testrun_eviction_age <= longest_window {
            bail!(
                "testrun eviction age ({}) must be greater than the longest aggregation window ({}); \
                 raise --testrun-eviction-age or lower the aggregation windows",
                humantime::format_duration(self.testrun_eviction_age),
                humantime::format_duration(longest_window),
            );
        }

        if let Some(shortest_lease) = self.shortest_lease_budget()
            && self.lease_release_interval > shortest_lease
        {
            bail!(
                "lease release interval ({}) must not exceed the shortest configured lease budget \
                 ({}); every lease held past its deadline excludes its node from assignment, so \
                 lower --lease-release-interval or raise the lease it is being measured against",
                humantime::format_duration(self.lease_release_interval),
                humantime::format_duration(shortest_lease),
            );
        }

        if !(0.0..=1.0).contains(&self.chain_interactions_penalty) {
            bail!(
                "chain interactions penalty ({}) must be within [0, 1]",
                self.chain_interactions_penalty
            );
        }

        if !(0.0..=1.0).contains(&self.performance_submission_coverage_threshold) {
            bail!(
                "performance submission coverage threshold ({}) must be within [0, 1]",
                self.performance_submission_coverage_threshold
            );
        }

        let five_hop = &self.five_hop_liveness;
        // a run's gateways are drawn among those with a gateway liveness run, and five-hop liveness
        // only multiplies a one-hop liveness, so without liveness it would silently do nothing
        if five_hop.enabled && !self.liveness.enabled {
            bail!(
                "five-hop liveness cannot be enabled while liveness is disabled; \
                 set --five-hop-liveness-enabled false or leave --liveness-enabled on"
            );
        }

        // a run's gateways also need a gateway stress run, so without gateway stress no gateway is
        // a candidate once the retained runs age out, and runs would quietly stop
        if five_hop.enabled && !self.gateway_stress_enabled {
            bail!(
                "five-hop liveness cannot be enabled while gateway stress is disabled; \
                 set --five-hop-liveness-enabled false or leave --gateway-stress-enabled on"
            );
        }

        if !(0.0..=1.0).contains(&five_hop.min_gateway_score) {
            bail!(
                "five-hop liveness minimum gateway score ({}) must be within [0, 1]",
                five_hop.min_gateway_score
            );
        }

        if !(0.0..=1.0).contains(&five_hop.min_gateway_share) {
            bail!(
                "five-hop liveness minimum gateway share ({}) must be within [0, 1]",
                five_hop.min_gateway_share
            );
        }

        if !(0.0..=1.0).contains(&five_hop.fallback_min_gateway_score) {
            bail!(
                "five-hop liveness fallback minimum gateway score ({}) must be within [0, 1]",
                five_hop.fallback_min_gateway_score
            );
        }

        if !(0.0..=1.0).contains(&five_hop.session_loss_margin) {
            bail!(
                "five-hop liveness session loss margin ({}) must be within [0, 1]",
                five_hop.session_loss_margin
            );
        }

        // a negative rate would push a carried value below what was measured, towards zero, and at
        // zero a value would never fade, so it would be carried forever
        if !(five_hop.decay_per_epoch.is_finite() && five_hop.decay_per_epoch > 0.0) {
            bail!(
                "five-hop liveness decay per epoch ({}) must be finite and above zero",
                five_hop.decay_per_epoch
            );
        }
        Ok(())
    }
}

/// A config carrying the shipped scheduling defaults, with liveness switched as given. Everything
/// unrelated to scheduling is a placeholder.
#[cfg(test)]
pub(crate) fn test_config(liveness_enabled: bool) -> Config {
    Config {
        nyxd_rpc_endpoint: None,
        nym_api_endpoint: None,
        nym_api_submission_enabled: false,
        http_server_bind_address: "127.0.0.1:0".parse().unwrap(),
        public_api_url: "http://localhost:8080".parse().unwrap(),
        test_interval: Duration::from_secs(2 * 60 * 60),
        test_timeout: Duration::from_secs(5 * 60),
        mixnode_stress_enabled: true,
        gateway_stress_enabled: true,
        liveness: LivenessConfig {
            enabled: liveness_enabled,
            test_interval: Duration::from_secs(15 * 60),
            test_timeout: Duration::from_secs(60),
            mixnode_wave_size: 100,
            gateway_wave_size: 50,
        },
        five_hop_liveness: FiveHopLivenessConfig {
            enabled: true,
            interval: Duration::from_secs(5 * 60),
            gateways_per_run: 2,
            run_timeout: Duration::from_secs(3 * 60),
            min_gateway_score: 1.0,
            min_gateway_share: 0.4,
            fallback_min_gateway_score: 0.98,
            session_loss_margin: 0.05,
            decay_per_epoch: 0.1,
        },
        aggregation_windows: AggregationWindows {
            stress: Duration::from_secs(24 * 60 * 60),
            liveness: Duration::from_secs(6 * 60 * 60),
        },
        database_path: PathBuf::from("unused.sqlite"),
        node_refresh_rate: Duration::from_secs(10 * 60),
        node_info_query_timeout: Duration::from_secs(10),
        mixnet_contract_address: None,
        network_monitors_contract_address: None,
        testrun_eviction_age: Duration::from_secs(7 * 24 * 60 * 60),
        aggregate_retention: Duration::from_secs(30 * 24 * 60 * 60),
        number_of_concurrent_node_queries: 10,
        chain_authorisation_check_max_attempts: NonZeroU32::MIN,
        chain_authorisation_check_retry_delay: Duration::from_secs(1),
        result_submission_interval: Duration::from_secs(15 * 60),
        metrics_refresh_interval: Duration::from_secs(15),
        lease_release_interval: Duration::from_secs(30),
        retention_sweep_interval: Duration::from_secs(60 * 60),
        result_submission_batch_size: 50,
        chain_capability_refresh_interval: Duration::from_secs(24 * 60 * 60),
        chain_capability_refresh_jitter: Duration::from_secs(60 * 60),
        chain_capability_query_concurrency: NonZeroUsize::new(8).unwrap(),
        minimum_on_chain_balance: Coin::new(1_000_000u128, "unym"),
        chain_interactions_penalty: 0.2,
        performance_submission_enabled: false,
        performance_submission_batch_size: NonZeroUsize::new(200).unwrap(),
        performance_submission_coverage_threshold: 0.5,
        audit_key_refresh_interval: Duration::from_secs(10 * 60),
        stale_agent_sweep_interval: Duration::from_secs(24 * 60 * 60),
        stale_agent_age: Duration::from_secs(24 * 60 * 60),
        balance_check_interval: Duration::from_secs(10 * 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // the two configs differ in the liveness switch alone, and both have five-hop liveness on
    #[test]
    fn five_hop_liveness_without_liveness_is_rejected() {
        assert!(test_config(true).validate().is_ok());
        assert!(test_config(false).validate().is_err());
    }

    // the config differs from an accepted one in the gateway stress switch alone
    #[test]
    fn five_hop_liveness_without_gateway_stress_is_rejected() {
        let config = Config {
            gateway_stress_enabled: false,
            ..test_config(true)
        };
        assert!(config.validate().is_err());
    }
}
