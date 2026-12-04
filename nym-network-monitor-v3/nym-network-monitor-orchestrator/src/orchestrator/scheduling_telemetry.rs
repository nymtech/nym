// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

//! The scheduling-telemetry task: the per-kind capacity picture, recomputed from storage on its own
//! tick.
//!
//! The orchestrator hands out work only when an agent asks for it, so achieved throughput says
//! nothing about available capacity: the fleet does as much work as there is work to do and no
//! more. What does say something is the queue itself, and the gap between a kind's work draining
//! and becoming due again is its spare capacity. Everything here is read from the scheduler's own
//! tables, with the due count taken over the assignment's own predicate so the two can never
//! disagree.
//!
//! The task owns its tick rather than extending the eviction sweep, whose cadence is derived from a
//! lease measured in minutes and cannot resolve one measured in seconds.

use crate::aggregation::materialiser::status::{
    FiveHopSessionCounts, MaterialiserStatus, MaterialiserStatusState,
};
use crate::http::state::agents::KnownAgents;
use crate::http::state::summary::SummaryState;
use crate::orchestrator::config::{AggregationWindows, FiveHopLivenessConfig};
use crate::orchestrator::prometheus::{PROMETHEUS_METRICS, PrometheusMetric};
use crate::storage::NetworkMonitorStorage;
use crate::storage::models::{KindSchedule, TestKind};
use crate::submission::plan::Coverage;
use nym_network_monitor_orchestrator_requests::models::{
    AgentRecentResultsData, AgentsSummary, ChecksPassed, ConfigScoreSettings,
    FiveHopLivenessSummary, MonitorStatus, PerformanceSubmissionSummary, Summary, TestKindSummary,
    TestsSummary,
};
use nym_task::ShutdownToken;
use nym_validator_client::nyxd::Coin;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use time::OffsetDateTime;
use tokio::time::MissedTickBehavior;
use tracing::{info, warn};

/// How far back the summary's per-agent figures reach.
const RECENT_RESULTS_WINDOW: Duration = Duration::from_secs(60 * 60);

/// The value configuration the telemetry pass needs, grouped so construction takes one bundle
/// rather than a long argument list.
pub(crate) struct TelemetryConfig {
    /// How often the scheduling picture is recomputed. Should sit at or below the Prometheus scrape
    /// interval, so no sampled series is stale by the time it is read.
    pub(crate) refresh_interval: Duration,

    /// The schedule of every kind that is switched on. A kind that is off still has its population
    /// and never-tested count published, since those nodes exist and are unmeasured, but nothing
    /// derived from a cadence it does not have.
    pub(crate) schedules: Vec<KindSchedule>,

    /// How often each node is due for a liveness kind, published whether or not liveness is on.
    pub(crate) liveness_test_interval: Duration,

    /// How often each node is due for a stress kind, published whether or not it is on.
    pub(crate) stress_test_interval: Duration,

    pub(crate) aggregation_windows: AggregationWindows,

    pub(crate) five_hop_liveness: FiveHopLivenessConfig,

    /// Whether submission to the performance contract is on.
    pub(crate) performance_submission_enabled: bool,

    pub(crate) performance_submission_coverage_threshold: f64,

    /// Balance a node must hold for config scoring.
    pub(crate) minimum_node_balance: Coin,

    pub(crate) chain_interactions_penalty: f64,
}

impl TelemetryConfig {
    /// The verdict over one pass: every check that applies, with whether it passed.
    pub(crate) fn checks_passed(
        &self,
        figures: &PassFigures,
        materialiser: &MaterialiserStatus,
        now: OffsetDateTime,
    ) -> ChecksPassed {
        ChecksPassed {
            agents: figures.agents_alive > 0,
            cadence: figures.within_cadence(),
            materialisation: materialiser.materialisation_passed(now),
            submission: self
                .performance_submission_enabled
                .then(|| materialiser.submission_passed()),
            five_hop_sessions: self
                .five_hop_liveness
                .enabled
                .then(|| materialiser.five_hop_sessions_passed()),
        }
    }

    /// `kind`'s settings beside what one pass read for it, and whether the epoch last fully sent
    /// omitted it.
    fn kind_summary(
        &self,
        kind: TestKind,
        figures: KindFigures,
        coverage: Option<Coverage>,
    ) -> TestKindSummary {
        let scheduling = figures.scheduling;
        TestKindSummary {
            enabled: scheduling.is_some(),
            test_interval: self.test_interval(kind),
            aggregation_window: self.aggregation_windows.for_kind(kind),
            population: figures.population as u32,
            never_tested: figures.never_tested as u32,
            pending: scheduling.map(|scheduling| scheduling.pending as u32),
            in_flight: scheduling.map(|scheduling| scheduling.in_flight as u32),
            head_lateness: scheduling
                .map(|scheduling| scheduling.head_lateness.unwrap_or_default()),
            omitted_from_submission: coverage.map(|coverage| coverage.for_kind(kind).omitted),
        }
    }

    /// The configured test interval of `kind`, whether or not it is switched on.
    fn test_interval(&self, kind: TestKind) -> Duration {
        match kind {
            TestKind::MixnodeLiveness | TestKind::GatewayLiveness => self.liveness_test_interval,
            TestKind::MixnodeStress | TestKind::GatewayStress => self.stress_test_interval,
        }
    }

    /// The five-hop liveness settings beside the sessions of the epoch scored last.
    fn five_hop_liveness_summary(
        &self,
        sessions: Option<FiveHopSessionCounts>,
    ) -> FiveHopLivenessSummary {
        let five_hop = &self.five_hop_liveness;
        FiveHopLivenessSummary {
            enabled: five_hop.enabled,
            run_interval: five_hop.interval,
            gateways_per_run: five_hop.gateways_per_run as u32,
            min_gateway_score: five_hop.min_gateway_score,
            min_gateway_share: five_hop.min_gateway_share,
            fallback_min_gateway_score: five_hop.fallback_min_gateway_score,
            session_loss_margin: five_hop.session_loss_margin,
            decay_per_epoch: five_hop.decay_per_epoch,
            kept_sessions: sessions.map(|sessions| sessions.kept as u32),
            discarded_sessions: sessions.map(|sessions| sessions.discarded as u32),
        }
    }
}

/// Publishes the per-kind scheduling picture: what is due, what is in flight, how overdue the queue
/// head is, and how much of the time each kind has work at all. Judges it, with what the
/// materialiser recorded, into the summary the public routes serve.
pub(crate) struct SchedulingTelemetry {
    storage: NetworkMonitorStorage,
    agents: KnownAgents,
    config: TelemetryConfig,
    materialiser: MaterialiserStatusState,
    summary: SummaryState,
    shutdown_token: ShutdownToken,

    /// Pending time not yet carried into the counter, per kind.
    ///
    /// The counter is whole seconds, while a tick is whatever the configured interval and the
    /// runtime between them produce, so the sub-second part of every tick is carried here instead
    /// of being truncated away. Over an hour at a 15 second tick that is the difference between
    /// reporting utilisation and reporting about nine tenths of it.
    pending_remainders: HashMap<TestKind, Duration>,
}

impl SchedulingTelemetry {
    pub(crate) fn new(
        config: TelemetryConfig,
        storage: NetworkMonitorStorage,
        agents: KnownAgents,
        materialiser: MaterialiserStatusState,
        summary: SummaryState,
        shutdown_token: ShutdownToken,
    ) -> Self {
        SchedulingTelemetry {
            storage,
            agents,
            config,
            materialiser,
            summary,
            shutdown_token,
            pending_remainders: HashMap::new(),
        }
    }

    /// One pass: read the scheduling picture for every kind and publish it, then judge it and store
    /// the summary built from it.
    ///
    /// `elapsed` is the measured time since the previous pass, which is what the pending-time
    /// counter advances by. Measured rather than assumed to be the configured interval, so a
    /// retuned interval or a tick the runtime delayed stays correct instead of quietly rescaling
    /// every utilisation figure.
    ///
    /// Reads only, and SQLite runs in WAL mode, so none of this blocks the assignment path's write
    /// transactions.
    async fn refresh(&mut self, elapsed: Duration) -> anyhow::Result<()> {
        let now = OffsetDateTime::now_utc();
        let figures = self.read_figures(elapsed).await?;
        let recent_results = self.recent_results(now).await?;
        let materialiser = self.materialiser.latest().await;

        let summary = self.build_summary(now, figures, recent_results, materialiser);
        PROMETHEUS_METRICS.set(
            PrometheusMetric::RunningBehind,
            i64::from(summary.status.running_behind),
        );
        self.summary.store(summary).await;

        PROMETHEUS_METRICS.inc(PrometheusMetric::MetricsTaskTicksTotal);
        Ok(())
    }

    /// Reads what the pass judges and publishes, setting each figure's gauge on the way.
    async fn read_figures(&mut self, elapsed: Duration) -> anyhow::Result<PassFigures> {
        // the three reads that cover every kind at once
        let reads = InFlightReads {
            runs: self.storage.count_testruns_in_progress_by_kind().await?,
            expired: self
                .storage
                .count_expired_testruns_in_progress_by_kind()
                .await?,
            oldest_ages: self.storage.oldest_in_flight_ages().await?,
        };

        PROMETHEUS_METRICS.set(
            PrometheusMetric::ExcludedNodes,
            self.storage.count_excluded_nodes().await?,
        );
        let agents_alive = self.agents.alive_count().await;
        PROMETHEUS_METRICS.set(PrometheusMetric::AgentsSeenRecently, agents_alive);

        Ok(PassFigures {
            agents_alive,
            mixnode_liveness: self
                .kind_figures(TestKind::MixnodeLiveness, &reads, elapsed)
                .await?,
            gateway_liveness: self
                .kind_figures(TestKind::GatewayLiveness, &reads, elapsed)
                .await?,
            mixnode_stress: self
                .kind_figures(TestKind::MixnodeStress, &reads, elapsed)
                .await?,
            gateway_stress: self
                .kind_figures(TestKind::GatewayStress, &reads, elapsed)
                .await?,
        })
    }

    /// Reads `kind`'s figures, setting each one's gauge on the way.
    async fn kind_figures(
        &mut self,
        kind: TestKind,
        reads: &InFlightReads,
        elapsed: Duration,
    ) -> anyhow::Result<KindFigures> {
        let in_flight = reads.runs.get(&kind).copied().unwrap_or_default();
        let expired = reads.expired.get(&kind).copied().unwrap_or_default();

        // a kind holding nothing in flight reports zero rather than its last value, so an idle
        // kind is never mistaken for one sitting on a very old dispatch
        let oldest_age = reads.oldest_ages.get(&kind).copied().unwrap_or_default();

        PROMETHEUS_METRICS.set_for_kind(PrometheusMetric::TestrunsInFlight, kind, in_flight);
        PROMETHEUS_METRICS.set_for_kind(PrometheusMetric::InFlightExpired, kind, expired);
        PROMETHEUS_METRICS.set_for_kind(
            PrometheusMetric::OldestInFlightAgeSeconds,
            kind,
            oldest_age.as_secs() as i64,
        );

        let population = self.storage.count_testable_population(kind).await?;
        let never_tested = self.storage.count_never_tested(kind).await?;
        PROMETHEUS_METRICS.set_for_kind(PrometheusMetric::TestablePopulation, kind, population);
        PROMETHEUS_METRICS.set_for_kind(PrometheusMetric::NeverTested, kind, never_tested);

        let Some(schedule) = self.schedule(kind).copied() else {
            return Ok(KindFigures {
                population,
                never_tested,
                scheduling: None,
            });
        };

        let pending = self.storage.count_due_candidates(&schedule).await?;
        let head_lateness = self.storage.head_lateness(&schedule).await?;

        PROMETHEUS_METRICS.set_for_kind(PrometheusMetric::TestrunsPending, kind, pending);
        PROMETHEUS_METRICS.set_for_kind(
            PrometheusMetric::HeadLatenessSeconds,
            kind,
            head_lateness.unwrap_or_default().as_secs() as i64,
        );
        PROMETHEUS_METRICS.set_float_for_kind(
            PrometheusMetric::RequiredAssignmentRate,
            kind,
            required_assignment_rate(population, &schedule),
        );

        // pending and in-flight together: both zero is genuine idle, pending zero with work in
        // flight is saturation, and only the first of those is spare capacity
        if pending > 0 || in_flight > 0 {
            self.accumulate_pending_time(kind, elapsed);
        }

        Ok(KindFigures {
            population,
            never_tested,
            scheduling: Some(KindScheduling {
                test_interval: schedule.staleness_age,
                pending,
                in_flight,
                head_lateness,
            }),
        })
    }

    /// Each agent's one-hop results in the last hour, by the address it announced.
    async fn recent_results(
        &self,
        now: OffsetDateTime,
    ) -> anyhow::Result<Vec<AgentRecentResultsData>> {
        let recent = self
            .storage
            .get_recent_results_by_agent(now - RECENT_RESULTS_WINDOW)
            .await?;

        Ok(recent
            .into_iter()
            .filter_map(|agent| match agent.agent_address.parse() {
                Ok(address) => Some(AgentRecentResultsData {
                    agent: address,
                    results: agent.results as u32,
                    received_nothing: agent.received_nothing as u32,
                }),
                Err(err) => {
                    warn!(
                        "skipping the recent results of the unparsable agent address {}: {err}",
                        agent.agent_address
                    );
                    None
                }
            })
            .collect())
    }

    /// The summary of one pass: its figures and verdict, each beside the settings that govern it.
    fn build_summary(
        &self,
        now: OffsetDateTime,
        figures: PassFigures,
        recent_results: Vec<AgentRecentResultsData>,
        materialiser: MaterialiserStatus,
    ) -> Summary {
        let status = MonitorStatus::new(self.config.checks_passed(&figures, &materialiser, now));
        let coverage = materialiser
            .last_complete_submission
            .map(|submission| submission.coverage);

        Summary {
            snapshot_at: now,
            started_at: self.summary.started_at(),
            status,
            tests: TestsSummary {
                mixnode_liveness: self.config.kind_summary(
                    TestKind::MixnodeLiveness,
                    figures.mixnode_liveness,
                    coverage,
                ),
                gateway_liveness: self.config.kind_summary(
                    TestKind::GatewayLiveness,
                    figures.gateway_liveness,
                    coverage,
                ),
                mixnode_stress: self.config.kind_summary(
                    TestKind::MixnodeStress,
                    figures.mixnode_stress,
                    coverage,
                ),
                gateway_stress: self.config.kind_summary(
                    TestKind::GatewayStress,
                    figures.gateway_stress,
                    coverage,
                ),
                five_hop_liveness: self
                    .config
                    .five_hop_liveness_summary(materialiser.five_hop_sessions),
            },
            agents: AgentsSummary {
                alive: figures.agents_alive as u32,
                recent_results,
            },
            latest_materialised_epoch: materialiser.last_pass.map(|pass| pass.mixnet_epoch),
            performance_submission: PerformanceSubmissionSummary {
                enabled: self.config.performance_submission_enabled,
                coverage_threshold: self.config.performance_submission_coverage_threshold,
                last_complete_epoch: materialiser
                    .last_complete_submission
                    .map(|submission| submission.mixnet_epoch),
            },
            config_score: ConfigScoreSettings {
                minimum_node_balance: self.config.minimum_node_balance.to_string(),
                chain_interactions_penalty: self.config.chain_interactions_penalty,
            },
        }
    }

    /// How `kind` is scheduled, or `None` while it is switched off.
    fn schedule(&self, kind: TestKind) -> Option<&KindSchedule> {
        self.config
            .schedules
            .iter()
            .find(|schedule| schedule.kind == kind)
    }

    /// Advances `kind`'s pending-time counter by the whole seconds of `elapsed`, keeping what is
    /// left over for the next tick.
    fn accumulate_pending_time(&mut self, kind: TestKind, elapsed: Duration) {
        let carried = self.pending_remainders.entry(kind).or_default();
        *carried += elapsed;

        let whole_seconds = carried.as_secs();
        if whole_seconds > 0 {
            *carried -= Duration::from_secs(whole_seconds);
            PROMETHEUS_METRICS.inc_by_for_kind(
                PrometheusMetric::WorkPendingSecondsTotal,
                kind,
                whole_seconds as i64,
            );
        }
    }

    /// Publishes on startup and then every `refresh_interval`. A failed pass is logged and left for
    /// the next one rather than killing the task, which would freeze every series it owns while the
    /// orchestrator carried on serving.
    pub(crate) async fn run(mut self) {
        let mut interval = tokio::time::interval(self.config.refresh_interval);
        // catching up on missed ticks would publish the same picture several times over while
        // crediting each pass almost no elapsed time, so a late tick simply runs late
        interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut last_tick = Instant::now();

        loop {
            tokio::select! {
                biased;
                _ = self.shutdown_token.cancelled() => break,
                _ = interval.tick() => {
                    let elapsed = last_tick.elapsed();
                    last_tick = Instant::now();

                    if let Err(err) = self.refresh(elapsed).await {
                        warn!("scheduling telemetry refresh failed: {err}");
                    }
                }
            }
        }

        info!("scheduling telemetry stopped");
    }
}

/// The in-flight reads that cover every kind at once.
struct InFlightReads {
    runs: HashMap<TestKind, i64>,

    expired: HashMap<TestKind, i64>,

    oldest_ages: HashMap<TestKind, Duration>,
}

/// What one telemetry pass read, judged by the verdict and published in the summary.
pub(crate) struct PassFigures {
    pub(crate) agents_alive: i64,

    pub(crate) mixnode_liveness: KindFigures,

    pub(crate) gateway_liveness: KindFigures,

    pub(crate) mixnode_stress: KindFigures,

    pub(crate) gateway_stress: KindFigures,
}

impl PassFigures {
    /// Whether every switched-on kind is within its cadence.
    pub(crate) fn within_cadence(&self) -> bool {
        [
            &self.mixnode_liveness,
            &self.gateway_liveness,
            &self.mixnode_stress,
            &self.gateway_stress,
        ]
        .into_iter()
        .filter_map(|kind| kind.scheduling.as_ref())
        .all(KindScheduling::within_cadence)
    }
}

/// What one telemetry pass read for one test kind.
#[derive(Debug, Copy, Clone)]
pub(crate) struct KindFigures {
    pub(crate) population: i64,

    pub(crate) never_tested: i64,

    /// `None` while the kind is switched off.
    pub(crate) scheduling: Option<KindScheduling>,
}

/// A switched-on kind's scheduling figures.
#[derive(Debug, Copy, Clone)]
pub(crate) struct KindScheduling {
    pub(crate) test_interval: Duration,

    pub(crate) pending: i64,

    pub(crate) in_flight: i64,

    /// `None` when no node the kind measured is overdue.
    pub(crate) head_lateness: Option<Duration>,
}

impl KindScheduling {
    /// Whether the most overdue measured node is within one test interval.
    pub(crate) fn within_cadence(&self) -> bool {
        self.head_lateness
            .is_none_or(|late| late <= self.test_interval)
    }
}

/// The assignments per second `kind` must sustain to hold its cadence: its testable population over
/// its staleness interval, divided by how many targets one assignment carries.
///
/// The configured wave size rather than the observed one, which collapses towards a handful of
/// targets exactly when a kind's queue has drained and capacity is most plentiful, and so would
/// overstate the requirement precisely when there is the most slack.
fn required_assignment_rate(population: i64, schedule: &KindSchedule) -> f64 {
    population as f64 / schedule.staleness_age.as_secs_f64() / schedule.wave_size as f64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aggregation::materialiser::status::{CompleteSubmission, CompletedPass};
    use crate::orchestrator::config::{Config, test_config};
    use crate::storage::models::{FIXTURE_SEEN_AT, mixnode};
    use crate::submission::plan::TestKindCoverage;
    use nym_validator_client::nyxd::nym_mixnet_contract_common::EpochId;

    fn telemetry(storage: NetworkMonitorStorage) -> SchedulingTelemetry {
        SchedulingTelemetry::new(
            test_config(true).telemetry_config(),
            storage,
            KnownAgents::default(),
            MaterialiserStatusState::default(),
            SummaryState::new(OffsetDateTime::now_utc()),
            ShutdownToken::new(),
        )
    }

    /// The counter's current value for `kind`, read back out of the exposition the scrape endpoint
    /// renders. The registry is process-wide and has no reset, so tests assert on deltas.
    fn pending_seconds(kind: TestKind) -> u64 {
        let series = format!(
            "nym_network_monitor_work_pending_seconds_total{{kind=\"{}\"}} ",
            <&'static str>::from(kind)
        );

        PROMETHEUS_METRICS
            .metrics()
            .lines()
            .find_map(|line| line.strip_prefix(&series))
            .expect("the counter is pre-created by initialise")
            .parse()
            .expect("a counter renders as a number")
    }

    // The idle gap is the whole measurement: a kind with nothing due and nothing in flight must
    // leave the counter alone, or every utilisation figure reads 100% and headroom vanishes.
    #[tokio::test]
    async fn the_pending_time_counter_advances_only_while_a_kind_has_work() {
        let storage = NetworkMonitorStorage::in_memory().await;
        let mut telemetry = telemetry(storage.clone());
        let before = pending_seconds(TestKind::MixnodeLiveness);

        // nothing is bonded, so every kind is idle
        telemetry.refresh(Duration::from_secs(5)).await.unwrap();
        assert_eq!(before, pending_seconds(TestKind::MixnodeLiveness));

        // one never-tested node is work mixnode liveness could be assigned right now
        storage
            .store_refresh(&[mixnode(1)], FIXTURE_SEEN_AT)
            .await
            .unwrap();
        telemetry.refresh(Duration::from_secs(5)).await.unwrap();
        assert_eq!(before + 5, pending_seconds(TestKind::MixnodeLiveness));
    }

    // A tick is whatever the runtime delivers rather than a whole number of seconds, so the
    // sub-second part is carried instead of truncated: three 500ms ticks owe one second, not zero.
    #[tokio::test]
    async fn sub_second_ticks_are_carried_rather_than_truncated() {
        let storage = NetworkMonitorStorage::in_memory().await;
        let mut telemetry = telemetry(storage);

        for _ in 0..3 {
            telemetry.accumulate_pending_time(TestKind::MixnodeStress, Duration::from_millis(500));
        }

        assert_eq!(
            Duration::from_millis(500),
            telemetry.pending_remainders[&TestKind::MixnodeStress]
        );
    }

    // a switched-off kind keeps the figures every kind has and none of those a schedule gives, and
    // with submission off neither its figures nor its check appear
    #[tokio::test]
    async fn a_pass_describes_switched_off_kinds_and_submission_without_their_figures() {
        let config = Config {
            mixnode_stress_enabled: false,
            ..test_config(true)
        };
        let summary_state = SummaryState::new(OffsetDateTime::now_utc());
        let mut telemetry = SchedulingTelemetry::new(
            config.telemetry_config(),
            NetworkMonitorStorage::in_memory().await,
            KnownAgents::default(),
            MaterialiserStatusState::default(),
            summary_state.clone(),
            ShutdownToken::new(),
        );

        telemetry.refresh(Duration::ZERO).await.unwrap();
        let summary = summary_state
            .latest()
            .await
            .expect("a pass stores a summary");
        let tests = summary.tests;

        let switched_off = tests.mixnode_stress;
        assert!(!switched_off.enabled);
        assert_eq!(
            (
                switched_off.pending,
                switched_off.in_flight,
                switched_off.head_lateness
            ),
            (None, None, None)
        );
        let switched_on = tests.gateway_stress;
        assert!(switched_on.enabled);
        assert!(
            switched_on.pending.is_some()
                && switched_on.in_flight.is_some()
                && switched_on.head_lateness.is_some()
        );

        assert!(!summary.performance_submission.enabled);
        assert_eq!(summary.performance_submission.last_complete_epoch, None);
        assert_eq!(summary.status.checks_passed.submission, None);
        for kind in [
            tests.mixnode_liveness,
            tests.gateway_liveness,
            tests.mixnode_stress,
            tests.gateway_stress,
        ] {
            assert_eq!(kind.omitted_from_submission, None);
        }
    }

    #[test]
    fn a_monitor_keeping_up_reports_every_check_passed() {
        let now = OffsetDateTime::now_utc();
        let checks =
            verdict_config(true, true).checks_passed(&passing_figures(), &passing_status(now), now);

        assert_eq!(checks, ALL_PASSED);
        assert!(!MonitorStatus::new(checks).running_behind);
    }

    #[test]
    fn checks_that_do_not_apply_are_left_out() {
        let now = OffsetDateTime::now_utc();
        let checks = verdict_config(false, false).checks_passed(
            &passing_figures(),
            &passing_status(now),
            now,
        );

        assert_eq!(
            checks,
            ChecksPassed {
                submission: None,
                five_hop_sessions: None,
                ..ALL_PASSED
            }
        );
    }

    // from a monitor keeping up, each of these alone fails its own check, and one is enough
    #[test]
    fn one_failing_check_is_enough_to_run_behind() {
        let now = OffsetDateTime::now_utc();
        let passing = passing_status(now);
        let cases = [
            (
                "no agent alive",
                PassFigures {
                    agents_alive: 0,
                    ..passing_figures()
                },
                passing,
                ChecksPassed {
                    agents: false,
                    ..ALL_PASSED
                },
            ),
            (
                "gateway stress late by two test intervals",
                PassFigures {
                    gateway_stress: kind_late_by(Some(TEST_INTERVAL * 2)),
                    ..passing_figures()
                },
                passing,
                ChecksPassed {
                    cadence: false,
                    ..ALL_PASSED
                },
            ),
            (
                "the last pass completed 2.5 epoch lengths ago",
                passing_figures(),
                MaterialiserStatus {
                    last_pass: Some(pass_completed(now - EPOCH_LENGTH * 5 / 2)),
                    ..passing
                },
                ChecksPassed {
                    materialisation: false,
                    ..ALL_PASSED
                },
            ),
            // the submission recorded before the first pass is, which passes its own check
            (
                "no pass yet",
                passing_figures(),
                MaterialiserStatus {
                    last_pass: None,
                    ..passing
                },
                ChecksPassed {
                    materialisation: false,
                    ..ALL_PASSED
                },
            ),
            (
                "two epochs unsent",
                passing_figures(),
                MaterialiserStatus {
                    last_complete_submission: Some(fully_sent(EPOCH - 2)),
                    ..passing
                },
                ChecksPassed {
                    submission: Some(false),
                    ..ALL_PASSED
                },
            ),
            (
                "nothing fully sent since start",
                passing_figures(),
                MaterialiserStatus {
                    last_complete_submission: None,
                    ..passing
                },
                ChecksPassed {
                    submission: Some(false),
                    ..ALL_PASSED
                },
            ),
            (
                "the last scored epoch kept no session",
                passing_figures(),
                MaterialiserStatus {
                    five_hop_sessions: Some(FiveHopSessionCounts {
                        kept: 0,
                        discarded: 24,
                    }),
                    ..passing
                },
                ChecksPassed {
                    five_hop_sessions: Some(false),
                    ..ALL_PASSED
                },
            ),
        ];

        let config = verdict_config(true, true);
        for (case, figures, status, expected) in cases {
            let checks = config.checks_passed(&figures, &status, now);
            assert_eq!(checks, expected, "{case}");
            assert!(MonitorStatus::new(checks).running_behind, "{case}");
        }
    }

    // the slack each check allows, so a monitor that works is not reported behind
    #[test]
    fn tolerated_states_pass_every_check() {
        let now = OffsetDateTime::now_utc();
        let passing = passing_status(now);
        let cases = [
            (
                "the last pass completed 1.5 epoch lengths ago",
                passing_figures(),
                MaterialiserStatus {
                    last_pass: Some(pass_completed(now - EPOCH_LENGTH * 3 / 2)),
                    ..passing
                },
            ),
            (
                "one epoch unsent",
                passing_figures(),
                MaterialiserStatus {
                    last_complete_submission: Some(fully_sent(EPOCH - 1)),
                    ..passing
                },
            ),
            (
                "no epoch scored since start",
                passing_figures(),
                MaterialiserStatus {
                    five_hop_sessions: None,
                    ..passing
                },
            ),
            (
                "no measured node overdue",
                PassFigures {
                    mixnode_liveness: kind_late_by(None),
                    ..passing_figures()
                },
                passing,
            ),
        ];

        let config = verdict_config(true, true);
        for (case, figures, status) in cases {
            assert_eq!(
                config.checks_passed(&figures, &status, now),
                ALL_PASSED,
                "{case}"
            );
        }
    }

    const TEST_INTERVAL: Duration = Duration::from_secs(15 * 60);

    const EPOCH: EpochId = 100;

    const EPOCH_LENGTH: Duration = Duration::from_secs(60 * 60);

    const ALL_PASSED: ChecksPassed = ChecksPassed {
        agents: true,
        cadence: true,
        materialisation: true,
        submission: Some(true),
        five_hop_sessions: Some(true),
    };

    /// The verdict's configuration, with submission and five-hop liveness switched as given.
    fn verdict_config(submission: bool, five_hop_liveness: bool) -> TelemetryConfig {
        let config = test_config(true).telemetry_config();
        TelemetryConfig {
            performance_submission_enabled: submission,
            five_hop_liveness: FiveHopLivenessConfig {
                enabled: five_hop_liveness,
                ..config.five_hop_liveness
            },
            ..config
        }
    }

    /// A switched-on kind whose most overdue measured node is `head_lateness` late.
    fn kind_late_by(head_lateness: Option<Duration>) -> KindFigures {
        KindFigures {
            population: 10,
            never_tested: 0,
            scheduling: Some(KindScheduling {
                test_interval: TEST_INTERVAL,
                pending: 0,
                in_flight: 0,
                head_lateness,
            }),
        }
    }

    /// One agent alive and every kind within half a test interval.
    fn passing_figures() -> PassFigures {
        let within = kind_late_by(Some(TEST_INTERVAL / 2));
        PassFigures {
            agents_alive: 1,
            mixnode_liveness: within,
            gateway_liveness: within,
            mixnode_stress: within,
            gateway_stress: within,
        }
    }

    /// A pass of [`EPOCH`] that completed at `completed_at`.
    fn pass_completed(completed_at: OffsetDateTime) -> CompletedPass {
        CompletedPass {
            mixnet_epoch: EPOCH,
            epoch_length: EPOCH_LENGTH,
            completed_at,
        }
    }

    /// `mixnet_epoch` fully sent with every kind kept.
    fn fully_sent(mixnet_epoch: EpochId) -> CompleteSubmission {
        let kept = TestKindCoverage {
            coverage: 1.0,
            omitted: false,
        };
        CompleteSubmission {
            mixnet_epoch,
            coverage: Coverage {
                mixnode_liveness: kept,
                gateway_liveness: kept,
                mixnode_stress: kept,
                gateway_stress: kept,
            },
        }
    }

    /// A materialiser that completed a pass of [`EPOCH`] half an epoch ago, fully sent it, and kept
    /// sessions at its last scoring.
    fn passing_status(now: OffsetDateTime) -> MaterialiserStatus {
        MaterialiserStatus {
            last_pass: Some(pass_completed(now - EPOCH_LENGTH / 2)),
            last_complete_submission: Some(fully_sent(EPOCH)),
            five_hop_sessions: Some(FiveHopSessionCounts {
                kept: 22,
                discarded: 2,
            }),
        }
    }
}
