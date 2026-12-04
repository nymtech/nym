// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

use crate::http::api::v1::error::ApiError;
use crate::orchestrator::prometheus::{PROMETHEUS_METRICS, PrometheusMetric};
use crate::storage::NetworkMonitorStorage;
use crate::storage::models::{
    AssignedTestrun, FiveHopMixnetGatewayCandidate, FiveHopMixnetRunSubmission,
    FiveHopMixnetSession, KindSchedule, NewTestRun, SubmittedFiveHopMixnetSession, TestKind,
    TestRunSubmission,
};
use nym_network_monitor_orchestrator_requests::models::{
    FiveHopMixnetAssignment, FiveHopMixnetResult, FiveHopMixnetSessionOutcome,
    FiveHopMixnetSessionSubmission, OneHopMixnetAssignment, TestRunResult, WorkAssignment,
};
use nym_validator_client::client::NodeId;
use rand::seq::SliceRandom;
use std::collections::HashSet;
use std::net::SocketAddr;
use std::time::Duration;
use tracing::{error, info, warn};

/// Counts one dispatched assignment against its kind, and records the wave's width where the kind
/// has one. A stress assignment has no wave series: its width is fixed at one by the wire type, so
/// a histogram of it would carry no information.
fn emit_assignment_metrics(kind: TestKind, wave_size: usize) {
    PROMETHEUS_METRICS.inc_for_kind(PrometheusMetric::TestrunAssignmentsTotal, kind);

    // exhaustive rather than defaulting, so a new kind has to say here whether it has a wave at all
    let has_wave = match kind {
        TestKind::MixnodeLiveness | TestKind::GatewayLiveness => true,
        TestKind::MixnodeStress | TestKind::GatewayStress => false,
    };

    if has_wave {
        PROMETHEUS_METRICS.observe_for_kind(
            PrometheusMetric::LivenessWaveSize,
            kind,
            wave_size as f64,
        );
    }
}

/// The orchestrator writes every field an assignment target is built from itself, so a decoding
/// failure is corruption or a schema regression rather than anything the request did. Logged here,
/// where there is a request to answer, since the storage layer reports it as a plain error.
fn malformed_target(err: anyhow::Error) -> ApiError {
    error!("could not build an assignment target out of a stored node row: {err}");
    ApiError::MalformedStoredData
}

/// Logged here, where there is a request to answer, since storage reports a plain error.
pub(super) fn storage_failure(read: &str, err: anyhow::Error) -> ApiError {
    error!("{read} storage failure: {err:#}");
    ApiError::StorageFailure
}

/// Reads every batch of a submitted five-hop mixnet run whole, refusing it on an unreadable batch
/// or a repeated gateway. A session that failed is logged and left out.
fn read_five_hop_mixnet_run(
    run_id: i64,
    entries: Vec<FiveHopMixnetSessionSubmission>,
) -> Result<Vec<SubmittedFiveHopMixnetSession>, ApiError> {
    let mut gateways: HashSet<NodeId> = HashSet::new();
    let mut sessions: Vec<SubmittedFiveHopMixnetSession> = Vec::new();
    for entry in entries {
        let gateway_node_id = entry.gateway_node_id;
        if !gateways.insert(gateway_node_id) {
            warn!(
                "five-hop mixnet run {run_id} was submitted with gateway {gateway_node_id} more than once"
            );
            return Err(ApiError::InvalidFiveHopMixnetRunSubmission);
        }

        let batch = match entry.outcome {
            FiveHopMixnetSessionOutcome::Batch(batch) => batch,
            FiveHopMixnetSessionOutcome::Error(error) => {
                warn!(
                    "five-hop mixnet run {run_id}: the session through gateway {gateway_node_id} failed: {error}"
                );
                continue;
            }
        };

        match SubmittedFiveHopMixnetSession::read(gateway_node_id, batch) {
            Ok(session) => sessions.push(session),
            Err(err) => {
                warn!(
                    "five-hop mixnet run {run_id} was submitted with an invalid session: {err:#}"
                );
                return Err(ApiError::InvalidFiveHopMixnetRunSubmission);
            }
        }
    }
    Ok(sessions)
}

/// Whether the epoch a five-hop mixnet run's batches name has already been scored, leaving the run
/// nothing to count towards.
async fn five_hop_mixnet_epoch_already_scored(
    storage: &NetworkMonitorStorage,
    sessions: &[SubmittedFiveHopMixnetSession],
) -> Result<bool, ApiError> {
    // the sessions of a run name one epoch, and a run whose sessions all failed names none
    let Some(session) = sessions.first() else {
        return Ok(false);
    };

    let last_materialised = storage
        .get_last_materialised_mixnet_epoch()
        .await
        .map_err(|err| storage_failure("last materialised epoch", err))?;

    // an epoch's sessions are scored as the epoch after it is materialised
    Ok(last_materialised.is_some_and(|last| i64::from(last) > session.mixnet_epoch))
}

/// How five-hop mixnet runs are handed out and their submissions judged; it exists only while
/// five-hop liveness is switched on.
#[derive(Debug, Copy, Clone)]
pub(crate) struct FiveHopMixnetRunConfig {
    /// Minimum time between the starts of two submitted five-hop mixnet runs.
    pub(crate) interval: Duration,

    /// How long a five-hop mixnet run stays in flight without a submission.
    pub(crate) run_timeout: Duration,

    /// Maximum number of gateways a five-hop mixnet run carries.
    pub(crate) gateways_per_run: usize,

    /// The bar while at least `min_gateway_share` of the candidates reach it.
    pub(crate) min_gateway_score: f64,

    /// Share of candidates that must reach `min_gateway_score` for it to be the bar.
    pub(crate) min_gateway_share: f64,

    /// The bar when too few candidates reach `min_gateway_score`.
    pub(crate) fallback_min_gateway_score: f64,

    /// Margin, in `[0, 1]`, by which a session's loss rate may exceed its run's other session's.
    pub(crate) session_loss_margin: f64,
}

impl FiveHopMixnetRunConfig {
    /// The score both of a candidate's latest gateway runs must reach at a draw over `candidates`.
    fn bar(&self, candidates: &[FiveHopMixnetGatewayCandidate]) -> f64 {
        let at_minimum = candidates
            .iter()
            .filter(|candidate| candidate.reaches(self.min_gateway_score))
            .count();

        if at_minimum as f64 >= self.min_gateway_share * candidates.len() as f64 {
            return self.min_gateway_score;
        }

        warn!(
            "drawing five-hop mixnet run gateways at the fallback bar {}: {at_minimum} of {} candidates reached {}, below the {} share",
            self.fallback_min_gateway_score,
            candidates.len(),
            self.min_gateway_score,
            self.min_gateway_share,
        );
        self.fallback_min_gateway_score
    }

    /// Up to `gateways_per_run` of the fit candidates, drawn uniformly at random without repetition.
    fn draw_gateways(
        &self,
        candidates: Vec<FiveHopMixnetGatewayCandidate>,
    ) -> Vec<FiveHopMixnetGatewayCandidate> {
        let bar = self.bar(&candidates);
        let mut fit: Vec<_> = candidates
            .into_iter()
            .filter(|candidate| !candidate.in_flight && candidate.reaches(bar))
            .collect();
        PROMETHEUS_METRICS.set(
            PrometheusMetric::FiveHopLivenessFitGateways,
            fit.len() as i64,
        );

        fit.shuffle(&mut rand::rng());
        fit.truncate(self.gateways_per_run);
        fit
    }
}

/// An assignment handed to an agent, with how long the agent holds it.
pub(super) struct LeasedAssignment {
    pub(super) assignment: WorkAssignment,

    /// The lease budget of the kind handed out, or the run timeout of a five-hop mixnet run.
    pub(super) lease: Duration,
}

/// Hands out work, a due five-hop mixnet run ahead of the most overdue one-hop kind, and stores its results.
#[derive(Clone)]
pub(crate) struct WorkManager {
    /// The schedule of every one-hop kind that is switched on, in declaration order, which is the
    /// order equally overdue kinds are served in. A disabled kind is simply absent.
    pub(super) one_hop_mixnet_schedules: Vec<KindSchedule>,

    /// How five-hop mixnet runs are handed out; `None` while five-hop liveness is switched off.
    pub(super) five_hop_mixnet: Option<FiveHopMixnetRunConfig>,
}

impl WorkManager {
    /// A five-hop mixnet run when one can be handed out, else one assignment of the most overdue
    /// one-hop kind, recorded against the agent at `agent_address`.
    pub(super) async fn assign_work(
        &self,
        storage: &NetworkMonitorStorage,
        agent_address: SocketAddr,
    ) -> Result<Option<LeasedAssignment>, ApiError> {
        if let Some(run) = self.assign_five_hop_mixnet(storage).await? {
            return Ok(Some(run));
        }

        self.assign_one_hop_mixnet(storage, agent_address).await
    }

    /// A due five-hop mixnet run through freshly drawn gateways. `None` when five-hop liveness is
    /// off, no run is due, no gateway is fit, or a concurrent request claimed the run first.
    async fn assign_five_hop_mixnet(
        &self,
        storage: &NetworkMonitorStorage,
    ) -> Result<Option<LeasedAssignment>, ApiError> {
        let Some(config) = &self.five_hop_mixnet else {
            return Ok(None);
        };

        let due = storage
            .is_five_hop_mixnet_run_due(config.interval)
            .await
            .map_err(|err| storage_failure("five-hop mixnet run due check", err))?;
        if !due {
            return Ok(None);
        }

        let candidates = storage
            .get_five_hop_mixnet_gateway_candidates()
            .await
            .map_err(|err| storage_failure("five-hop mixnet run gateway candidates", err))?;

        // with no fit gateway the run stays due
        let drawn = config.draw_gateways(candidates);
        if drawn.is_empty() {
            return Ok(None);
        }

        // converted before the run is claimed, so a corrupt key cannot leave a run in flight that
        // no agent was given
        let gateways = drawn
            .iter()
            .map(FiveHopMixnetGatewayCandidate::five_hop_mixnet_gateway)
            .collect::<anyhow::Result<Vec<_>>>()
            .map_err(malformed_target)?;
        let node_ids: Vec<NodeId> = gateways.iter().map(|gateway| gateway.node_id).collect();

        let started = storage
            .start_five_hop_mixnet_run(config.interval, config.run_timeout)
            .await
            .map_err(|err| storage_failure("five-hop mixnet run start", err))?;
        // a concurrent request claimed the run since the due check
        let Some(run_id) = started else {
            return Ok(None);
        };

        info!("handing out five-hop mixnet run {run_id} through gateways {node_ids:?}");
        Ok(Some(LeasedAssignment {
            assignment: WorkAssignment::FiveHopMixnet(FiveHopMixnetAssignment {
                id: run_id,
                gateways,
            }),
            lease: config.run_timeout,
        }))
    }

    /// Hands out one assignment of whichever enabled one-hop kind's next node is most overdue.
    ///
    /// A node is due at its last test by a kind plus that kind's interval, and one the kind has never
    /// tested outranks every measured one. Equally overdue kinds go in declaration order, which puts
    /// the liveness kinds ahead of stress and mixnode stress ahead of gateway stress, so a cold start
    /// begins with liveness. A kind whose nodes a concurrent request took between the peek and the
    /// assignment yields nothing, and the request falls through to the next most overdue.
    ///
    /// Deliberately not fair: no kind is owed a share of requests. None can starve either, since a
    /// kind left unserved only grows more overdue until it is chosen.
    async fn assign_one_hop_mixnet(
        &self,
        storage: &NetworkMonitorStorage,
        agent_address: SocketAddr,
    ) -> Result<Option<LeasedAssignment>, ApiError> {
        let mut due = Vec::with_capacity(self.one_hop_mixnet_schedules.len());
        for schedule in &self.one_hop_mixnet_schedules {
            let head = storage
                .peek_kind_head(schedule)
                .await
                .map_err(|err| storage_failure("kind head lookup", err))?;
            if let Some(head) = head {
                due.push((head, schedule));
            }
        }

        // a stable sort, so equally overdue kinds keep their declaration order
        due.sort_by_key(|(head, _)| *head);

        for (_, schedule) in due {
            if let Some(assignment) = self
                .assign_one_hop_mixnet_kind(storage, schedule, agent_address)
                .await?
            {
                return Ok(Some(LeasedAssignment {
                    assignment: WorkAssignment::OneHopMixnet(assignment),
                    lease: schedule.lease_budget,
                }));
            }
        }

        Ok(None)
    }

    /// Dispatches the most overdue nodes of `schedule.kind` to the agent at `agent_address`, or
    /// `None` if it has no work.
    async fn assign_one_hop_mixnet_kind(
        &self,
        storage: &NetworkMonitorStorage,
        schedule: &KindSchedule,
        agent_address: SocketAddr,
    ) -> Result<Option<OneHopMixnetAssignment>, ApiError> {
        let targets = storage
            .assign_next_testruns(schedule, agent_address)
            .await
            .map_err(|err| storage_failure("testrun assignment", err))?;

        let assignment = self.build_one_hop_mixnet_assignment(schedule.kind, &targets)?;

        // counted only once the assignment is built, so the series count work actually handed out
        // rather than nodes that were locked and then dropped as malformed
        if assignment.is_some() {
            emit_assignment_metrics(schedule.kind, targets.len());
        }

        Ok(assignment)
    }

    /// Wraps the locked targets in the assignment shape their kind is carried in.
    ///
    /// An empty assignment is not a valid assignment - "no work" is an absent assignment on the
    /// response - so a wave that ends up empty reads as no work rather than being sent as one.
    fn build_one_hop_mixnet_assignment(
        &self,
        kind: TestKind,
        targets: &[AssignedTestrun],
    ) -> Result<Option<OneHopMixnetAssignment>, ApiError> {
        if targets.is_empty() {
            return Ok(None);
        }

        let assignment = match kind {
            // the stress schedules always ask for a wave of one
            TestKind::MixnodeStress => OneHopMixnetAssignment::MixnodeStress(Box::new(
                targets[0].mixnet_probe_target().map_err(malformed_target)?,
            )),
            TestKind::GatewayStress => OneHopMixnetAssignment::GatewayStress(Box::new(
                targets[0]
                    .gateway_probe_target()
                    .map_err(malformed_target)?,
            )),
            TestKind::MixnodeLiveness => OneHopMixnetAssignment::MixnodeLiveness(
                targets
                    .iter()
                    .map(AssignedTestrun::mixnet_probe_target)
                    .collect::<anyhow::Result<_>>()
                    .map_err(malformed_target)?,
            ),
            TestKind::GatewayLiveness => OneHopMixnetAssignment::GatewayLiveness(
                targets
                    .iter()
                    .map(AssignedTestrun::gateway_probe_target)
                    .collect::<anyhow::Result<_>>()
                    .map_err(malformed_target)?,
            ),
        };

        Ok(Some(assignment))
    }

    /// Persists a completed test run result under the kind the orchestrator dispatched it for, and
    /// releases the node's in-flight lock.
    pub(super) async fn submit_one_hop_mixnet_result(
        &self,
        storage: &NetworkMonitorStorage,
        result: TestRunResult,
        node_id: NodeId,
        tested_address: SocketAddr,
    ) -> Result<(), ApiError> {
        let run = NewTestRun::from_result(node_id, tested_address, &result);

        let submission = storage
            .submit_testrun(&run, &result.measurements)
            .await
            .map_err(|err| storage_failure("testrun result", err))?;

        match submission {
            TestRunSubmission::Stored => Ok(()),
            // the lease expired and the sweep already freed the node, which may since have been
            // dispatched again, so the result can no longer be attributed to the run it answers
            TestRunSubmission::LeaseExpired => {
                warn!(
                    "node {node_id} submitted a {} result after its lease had expired - dropping it, the node has already been freed for reassignment",
                    result.kind()
                );
                Err(ApiError::TestRunLeaseExpired)
            }
            // a result carries exactly the interfaces of the kind it was shaped for, so a mismatch
            // means the agent and this orchestrator disagree about what the node was assigned
            TestRunSubmission::UnexpectedKind { dispatched } => {
                error!(
                    "node {node_id} was dispatched for {dispatched} but submitted a {} result",
                    result.kind()
                );
                Err(ApiError::UnexpectedResultShape)
            }
        }
    }

    /// Stores a five-hop mixnet run's sessions as received, each with whether the discard rule keeps
    /// it, and marks the run submitted; or rejects the submission whole, storing nothing.
    pub(super) async fn submit_five_hop_mixnet_result(
        &self,
        storage: &NetworkMonitorStorage,
        result: FiveHopMixnetResult,
    ) -> Result<(), ApiError> {
        let run_id = result.run_id;
        let Some(config) = &self.five_hop_mixnet else {
            warn!("five-hop mixnet run {run_id} was submitted while five-hop liveness is off");
            return Err(ApiError::FiveHopMixnetRunNotInFlight);
        };

        let submitted = read_five_hop_mixnet_run(run_id, result.sessions)?;
        if five_hop_mixnet_epoch_already_scored(storage, &submitted).await? {
            warn!("five-hop mixnet run {run_id} was submitted after its epoch was scored");
            return Err(ApiError::FiveHopMixnetRunNotInFlight);
        }

        let loss_rates: Vec<f64> = submitted
            .iter()
            .filter_map(|session| session.test_messages.loss_rate())
            .collect();
        let sessions: Vec<FiveHopMixnetSession> = submitted
            .into_iter()
            .map(|session| {
                session.apply_discard_rule(run_id, &loss_rates, config.session_loss_margin)
            })
            .collect();

        let submission = storage
            .submit_five_hop_mixnet_run(run_id, &sessions)
            .await
            .map_err(|err| storage_failure("five-hop mixnet run submission", err))?;

        match submission {
            FiveHopMixnetRunSubmission::Stored => {
                info!(
                    "stored the {} sessions of five-hop mixnet run {run_id}",
                    sessions.len()
                );
                Ok(())
            }
            FiveHopMixnetRunSubmission::NotInFlight => {
                warn!(
                    "five-hop mixnet run {run_id} was submitted while not in flight - it is unknown, already submitted or past its timeout"
                );
                Err(ApiError::FiveHopMixnetRunNotInFlight)
            }
        }
    }
}

#[cfg(test)]
mod assignment_tests {
    use super::*;
    use crate::orchestrator::config::{Config, test_config};
    use crate::storage::models::{
        FIXTURE_AGENT_ADDRESS, FIXTURE_EPOCH, FIXTURE_SEEN_AT, NymNode, aggregate,
        five_hop_mixnet_batch, gateway, gateway_liveness_measurements, gateway_stress_measurements,
        minimal_measurements, minimal_test_run, mixnode,
    };
    use nym_validator_client::nyxd::nym_mixnet_contract_common::EpochId;
    use std::collections::HashMap;
    use std::time::Duration;
    use strum::IntoEnumIterator;
    use time::OffsetDateTime;

    /// A manager carrying the shipped schedules, so kinds are compared at the cadences they actually
    /// run with.
    fn manager() -> WorkManager {
        WorkManager {
            one_hop_mixnet_schedules: test_config(true).schedules(),
            five_hop_mixnet: None,
        }
    }

    /// The shipped schedules with each liveness wave narrowed: deliberately unequal and both far
    /// below the shipped values, so a wave that took the wrong kind's cap - or the storage default -
    /// fails rather than coincidentally passing.
    fn narrow_waves() -> WorkManager {
        let mut config = test_config(true);
        config.liveness.mixnode_wave_size = 3;
        config.liveness.gateway_wave_size = 1;
        WorkManager {
            one_hop_mixnet_schedules: config.schedules(),
            five_hop_mixnet: None,
        }
    }

    async fn storage_with(nodes: &[NymNode]) -> NetworkMonitorStorage {
        let storage = NetworkMonitorStorage::in_memory().await;
        storage.store_refresh(nodes, FIXTURE_SEEN_AT).await.unwrap();
        storage
    }

    /// Records a `kind` run against `node_id` finished `ago` before now, which is what sets the
    /// node's due time for that kind.
    async fn tested(storage: &NetworkMonitorStorage, kind: TestKind, node_id: i64, ago: Duration) {
        let run = NewTestRun {
            test_timestamp: OffsetDateTime::now_utc() - ago,
            ..minimal_test_run(node_id)
        };
        storage
            .storage_manager
            .insert_test_run(&run, None, &minimal_measurements(kind))
            .await
            .unwrap();
    }

    async fn next(
        manager: &WorkManager,
        storage: &NetworkMonitorStorage,
    ) -> Option<OneHopMixnetAssignment> {
        let leased = manager
            .assign_one_hop_mixnet(storage, FIXTURE_AGENT_ADDRESS)
            .await
            .unwrap()?;
        let WorkAssignment::OneHopMixnet(assignment) = leased.assignment else {
            panic!("a one-hop hand-out carried a five-hop mixnet run");
        };
        Some(assignment)
    }

    fn minutes(minutes: u64) -> Duration {
        Duration::from_secs(minutes * 60)
    }

    /// The shipped schedules with five-hop mixnet runs on at their shipped settings.
    fn manager_with_five_hop_mixnet_runs() -> WorkManager {
        let config = test_config(true);
        WorkManager {
            one_hop_mixnet_schedules: config.schedules(),
            five_hop_mixnet: config.five_hop_mixnet_run_config(),
        }
    }

    /// Records a gateway liveness run and a gateway stress run against `node_id`, both finished
    /// `ago` before now and each delivering `delivered` of 100 packets, so each scores
    /// `delivered / 100`.
    async fn gateway_scored(
        storage: &NetworkMonitorStorage,
        node_id: i64,
        delivered: usize,
        ago: Duration,
    ) {
        let run = NewTestRun {
            test_timestamp: OffsetDateTime::now_utc() - ago,
            ..minimal_test_run(node_id)
        };
        for measurements in [
            gateway_liveness_measurements(delivered),
            gateway_stress_measurements(delivered),
        ] {
            storage
                .storage_manager
                .insert_test_run(&run, None, &measurements)
                .await
                .unwrap();
        }
    }

    async fn work(
        manager: &WorkManager,
        storage: &NetworkMonitorStorage,
    ) -> Option<WorkAssignment> {
        manager
            .assign_work(storage, FIXTURE_AGENT_ADDRESS)
            .await
            .unwrap()
            .map(|leased| leased.assignment)
    }

    /// An entry for a session through `gateway_node_id` that failed.
    fn failed_entry(gateway_node_id: u32) -> FiveHopMixnetSessionSubmission {
        FiveHopMixnetSessionSubmission {
            gateway_node_id,
            outcome: FiveHopMixnetSessionOutcome::Error("unreachable".to_string()),
        }
    }

    /// A submission of run `run_id` with a failed session through each of `gateways`.
    fn failed_sessions(run_id: i64, gateways: &[u32]) -> FiveHopMixnetResult {
        FiveHopMixnetResult {
            run_id,
            sessions: gateways.iter().copied().map(failed_entry).collect(),
        }
    }

    /// An entry for `gateway_node_id` whose batch names `mixnet_epoch` and loses `lost` of 100
    /// records.
    fn batch_entry(
        gateway_node_id: u32,
        mixnet_epoch: EpochId,
        lost: usize,
    ) -> FiveHopMixnetSessionSubmission {
        let batch = five_hop_mixnet_batch(gateway_node_id, mixnet_epoch, 0..100, lost);
        FiveHopMixnetSessionSubmission {
            gateway_node_id,
            outcome: FiveHopMixnetSessionOutcome::Batch(batch.encode()),
        }
    }

    /// Each stored session naming `mixnet_epoch`: its gateway, and whether the discard rule kept it.
    async fn stored_verdicts(
        storage: &NetworkMonitorStorage,
        mixnet_epoch: EpochId,
    ) -> Vec<(i64, bool)> {
        storage
            .get_five_hop_mixnet_sessions_of_epoch(mixnet_epoch)
            .await
            .unwrap()
            .into_iter()
            .map(|session| (session.gateway_node_id, session.kept))
            .collect()
    }

    // On a cold start every kind's next node reads as never tested, so the kinds tie, and ties go
    // in declaration order: both liveness kinds, then mixnode stress, then gateway stress. Nodes 3
    // and 4 have a fresh liveness result, which gates each out of its liveness kind but leaves it
    // never tested for its stress kind, so both stress kinds have work from the first request and
    // are passed over until the kinds declared before them have none.
    #[tokio::test]
    async fn equally_overdue_kinds_are_served_in_declaration_order() {
        let manager = manager();
        let storage = storage_with(&[mixnode(1), gateway(2), mixnode(3), gateway(4)]).await;
        tested(&storage, TestKind::MixnodeLiveness, 3, Duration::ZERO).await;
        tested(&storage, TestKind::GatewayLiveness, 4, Duration::ZERO).await;

        let mut served = Vec::new();
        while let Some(assignment) = next(&manager, &storage).await {
            served.push(TestKind::from(assignment.kind()));
        }

        assert_eq!(
            served,
            vec![
                TestKind::MixnodeLiveness,
                TestKind::GatewayLiveness,
                TestKind::MixnodeStress,
                TestKind::GatewayStress
            ]
        );
    }

    // Kinds run at different cadences, so they are compared by when their next node fell DUE, not
    // by how long ago it was tested. The liveness head was tested 30 minutes ago on a 15-minute
    // cadence, so it is 15 minutes overdue; the stress head was tested 2 hours 5 minutes ago on a
    // 2-hour cadence, so it is only 5 minutes overdue. Ranked by age, stress would win.
    #[tokio::test]
    async fn due_times_rather_than_ages_decide_between_kinds() {
        let manager = manager();
        let storage = storage_with(&[mixnode(1), mixnode(2)]).await;

        // node 1 is the liveness head: overdue for liveness, recently stress-tested
        tested(&storage, TestKind::MixnodeLiveness, 1, minutes(30)).await;
        tested(&storage, TestKind::MixnodeStress, 1, minutes(10)).await;
        // node 2 is the stress head: barely overdue for stress, recently liveness-tested
        tested(&storage, TestKind::MixnodeStress, 2, minutes(125)).await;
        tested(&storage, TestKind::MixnodeLiveness, 2, minutes(1)).await;

        let assignment = next(&manager, &storage).await.unwrap();
        let OneHopMixnetAssignment::MixnodeLiveness(wave) = assignment else {
            panic!("the less overdue kind was served: {assignment:?}");
        };
        assert_eq!(wave.len(), 1);
        assert_eq!(wave[0].node_id, 1);
    }

    // A node a kind has never tested outranks any overdue one, whichever kind each belongs to. The
    // mixnode liveness head is overdue and that kind is declared first, so only that rank lets the
    // never-tested gateway go ahead of it.
    #[tokio::test]
    async fn a_never_tested_head_outranks_an_overdue_one_of_another_kind() {
        let manager = manager();
        let storage = storage_with(&[mixnode(1), gateway(2)]).await;

        // overdue for mixnode liveness, and gated for stress so that kind has no head
        tested(&storage, TestKind::MixnodeLiveness, 1, minutes(30)).await;
        tested(&storage, TestKind::MixnodeStress, 1, minutes(10)).await;

        let assignment = next(&manager, &storage).await.unwrap();
        let OneHopMixnetAssignment::GatewayLiveness(wave) = assignment else {
            panic!("an overdue head was served before a never-tested one: {assignment:?}");
        };
        assert_eq!(wave[0].mixnet.node_id, 2);
    }

    // A switched-off kind is not merely deprioritised but absent, and switching one off leaves the
    // others serving as before. Nodes 3 and 4 were just liveness-tested, so every kind has a node of
    // its own and each kind left on is served before the population runs out.
    #[tokio::test]
    async fn a_disabled_kind_is_never_chosen_while_the_others_still_are() {
        for (config, disabled) in [
            (
                test_config(false),
                vec![TestKind::MixnodeLiveness, TestKind::GatewayLiveness],
            ),
            (
                Config {
                    mixnode_stress_enabled: false,
                    ..test_config(true)
                },
                vec![TestKind::MixnodeStress],
            ),
            (
                Config {
                    gateway_stress_enabled: false,
                    ..test_config(true)
                },
                vec![TestKind::GatewayStress],
            ),
        ] {
            let manager = WorkManager {
                one_hop_mixnet_schedules: config.schedules(),
                five_hop_mixnet: None,
            };
            let storage = storage_with(&[mixnode(1), gateway(2), mixnode(3), gateway(4)]).await;
            tested(&storage, TestKind::MixnodeLiveness, 3, Duration::ZERO).await;
            tested(&storage, TestKind::GatewayLiveness, 4, Duration::ZERO).await;

            let mut served = HashSet::new();
            while let Some(assignment) = next(&manager, &storage).await {
                served.insert(TestKind::from(assignment.kind()));
            }

            let expected: HashSet<_> = TestKind::iter()
                .filter(|kind| !disabled.contains(kind))
                .collect();
            assert_eq!(served, expected, "with {disabled:?} switched off");
        }
    }

    // A stress assignment carries one target by its type, so the schedule must lock only that one:
    // a wider wave would hold nodes no agent was sent.
    #[tokio::test]
    async fn a_gateway_stress_assignment_carries_and_locks_one_target() {
        let manager = WorkManager {
            one_hop_mixnet_schedules: test_config(false).schedules(),
            five_hop_mixnet: None,
        };
        let storage = storage_with(&[gateway(1), gateway(2), gateway(3)]).await;

        let assignment = next(&manager, &storage).await.unwrap();
        let OneHopMixnetAssignment::GatewayStress(target) = assignment else {
            panic!("a gateway-only population with liveness off produced {assignment:?}");
        };

        let in_flight = storage
            .storage_manager
            .count_testruns_in_progress_by_kind()
            .await
            .unwrap();
        assert_eq!(in_flight, HashMap::from([(TestKind::GatewayStress, 1)]));
        assert!(
            storage
                .storage_manager
                .get_testrun_in_progress(target.mixnet.node_id as i64)
                .await
                .unwrap()
                .is_some()
        );
    }

    // A kind with nothing eligible must not waste the request: here only a gateway is bonded, so
    // neither mixnode kind has a head and the request goes to gateway liveness.
    #[tokio::test]
    async fn a_kind_with_nothing_eligible_does_not_waste_the_request() {
        let storage = storage_with(&[gateway(1)]).await;

        let assignment = next(&manager(), &storage).await.unwrap();

        let OneHopMixnetAssignment::GatewayLiveness(wave) = assignment else {
            panic!("a gateway-only population produced {assignment:?}");
        };
        assert_eq!(wave.len(), 1);
        assert_eq!(wave[0].mixnet.node_id, 1);
        // the port the ingress phase opens its session on comes from the stored description
        assert_eq!(wave[0].clients_ws_port, 9000);
    }

    // Each kind's wave is cut to ITS cap, not to a shared one. The populations are homogeneous so
    // that the kind under test is the first with work.
    #[tokio::test]
    async fn a_mixnode_liveness_wave_is_capped_by_the_mixnode_wave_size() {
        let nodes: Vec<_> = (1..=5).map(mixnode).collect();
        let storage = storage_with(&nodes).await;

        let assignment = next(&narrow_waves(), &storage).await.unwrap();

        let OneHopMixnetAssignment::MixnodeLiveness(wave) = assignment else {
            panic!("a mixnode-only population produced {assignment:?}");
        };
        assert_eq!(wave.len(), 3);
    }

    #[tokio::test]
    async fn a_gateway_liveness_wave_is_capped_by_the_gateway_wave_size() {
        let nodes: Vec<_> = (1..=5).map(gateway).collect();
        let storage = storage_with(&nodes).await;

        let assignment = next(&narrow_waves(), &storage).await.unwrap();

        let OneHopMixnetAssignment::GatewayLiveness(wave) = assignment else {
            panic!("a gateway-only population produced {assignment:?}");
        };
        assert_eq!(wave.len(), 1);
    }

    // The in-flight row says which kind a result belongs to, so a result shaped for any other kind
    // is refused rather than filed in the wrong table, and the node stays locked.
    #[tokio::test]
    async fn a_result_shaped_for_another_kind_is_rejected_and_stores_nothing() {
        let manager = manager();
        let storage = storage_with(&[mixnode(1)]).await;
        let assignment = next(&manager, &storage).await.unwrap();
        assert!(matches!(
            assignment,
            OneHopMixnetAssignment::MixnodeLiveness(_)
        ));

        let address: SocketAddr = "1.2.3.4:1789".parse().unwrap();
        let result = |kind| TestRunResult {
            time_taken: Duration::from_secs(1),
            error: None,
            measurements: minimal_measurements(kind),
        };

        let rejected = manager
            .submit_one_hop_mixnet_result(&storage, result(TestKind::MixnodeStress), 1, address)
            .await;
        assert!(matches!(rejected, Err(ApiError::UnexpectedResultShape)));

        for kind in TestKind::iter() {
            assert!(
                storage
                    .get_testruns_after(kind, 0)
                    .await
                    .unwrap()
                    .is_empty()
            );
        }
        assert!(
            storage
                .storage_manager
                .get_testrun_in_progress(1)
                .await
                .unwrap()
                .is_some()
        );

        // while the result the node was dispatched for is still accepted
        manager
            .submit_one_hop_mixnet_result(&storage, result(TestKind::MixnodeLiveness), 1, address)
            .await
            .unwrap();
        let stored = storage
            .get_testruns_after(TestKind::MixnodeLiveness, 0)
            .await
            .unwrap();
        assert_eq!(stored.len(), 1);
    }

    // A five-hop mixnet run is tied to the clock, so it goes ahead of a kind with overdue work; a
    // second request while it is in flight gets that kind instead. Mixnode 2 has never been tested.
    #[tokio::test]
    async fn a_due_five_hop_mixnet_run_goes_before_an_overdue_kind() {
        let manager = manager_with_five_hop_mixnet_runs();
        let storage = storage_with(&[gateway(1), mixnode(2)]).await;
        gateway_scored(&storage, 1, 100, Duration::ZERO).await;

        let assignment = work(&manager, &storage).await;
        let Some(WorkAssignment::FiveHopMixnet(run)) = assignment else {
            panic!("a due five-hop mixnet run was not handed out first: {assignment:?}");
        };
        let gateways: Vec<u32> = run.gateways.iter().map(|gateway| gateway.node_id).collect();
        assert_eq!(gateways, vec![1]);

        let assignment = work(&manager, &storage).await;
        assert!(
            matches!(
                assignment,
                Some(WorkAssignment::OneHopMixnet(
                    OneHopMixnetAssignment::MixnodeLiveness(_)
                ))
            ),
            "a request during the run was not given the overdue kind: {assignment:?}"
        );
    }

    // With no gateway fit the request goes to the kinds and nothing is claimed, so the run is
    // handed out as soon as a gateway reaches the bar.
    #[tokio::test]
    async fn without_a_fit_gateway_the_request_goes_to_the_kinds_and_the_run_stays_due() {
        let manager = manager_with_five_hop_mixnet_runs();
        let storage = storage_with(&[gateway(1), mixnode(2)]).await;
        // below either bar
        gateway_scored(&storage, 1, 0, minutes(1)).await;

        let assignment = work(&manager, &storage).await;
        assert!(
            matches!(assignment, Some(WorkAssignment::OneHopMixnet(_))),
            "a request without a fit gateway was not given a kind: {assignment:?}"
        );

        gateway_scored(&storage, 1, 100, Duration::ZERO).await;
        let assignment = work(&manager, &storage).await;
        assert!(
            matches!(assignment, Some(WorkAssignment::FiveHopMixnet(_))),
            "the run was not due once a gateway was fit: {assignment:?}"
        );
    }

    // A refused submission stores nothing and leaves the run in flight, which the one accepted
    // submission at the end shows; once accepted, the run is no longer in flight.
    #[tokio::test]
    async fn a_refused_five_hop_mixnet_run_submission_is_answered_as_an_error() {
        let manager = manager_with_five_hop_mixnet_runs();
        let storage = storage_with(&[gateway(1), gateway(2)]).await;
        gateway_scored(&storage, 1, 100, Duration::ZERO).await;
        gateway_scored(&storage, 2, 100, Duration::ZERO).await;
        let assignment = work(&manager, &storage).await;
        let Some(WorkAssignment::FiveHopMixnet(run)) = assignment else {
            panic!("no five-hop mixnet run was handed out: {assignment:?}");
        };

        let repeated = manager
            .submit_five_hop_mixnet_result(&storage, failed_sessions(run.id, &[1, 1]))
            .await;
        assert!(matches!(
            repeated,
            Err(ApiError::InvalidFiveHopMixnetRunSubmission)
        ));

        manager
            .submit_five_hop_mixnet_result(&storage, failed_sessions(run.id, &[1, 2]))
            .await
            .unwrap();

        let again = manager
            .submit_five_hop_mixnet_result(&storage, failed_sessions(run.id, &[1, 2]))
            .await;
        assert!(matches!(again, Err(ApiError::FiveHopMixnetRunNotInFlight)));
    }

    // A session that failed is logged, not stored: its entry leaves no row, and its run is
    // submitted all the same, so a second submission finds none in flight.
    #[tokio::test]
    async fn a_failed_session_is_not_stored_and_its_run_is_still_submitted() {
        let manager = manager_with_five_hop_mixnet_runs();
        let storage = storage_with(&[gateway(1), gateway(2)]).await;
        gateway_scored(&storage, 1, 100, Duration::ZERO).await;
        gateway_scored(&storage, 2, 100, Duration::ZERO).await;
        let Some(WorkAssignment::FiveHopMixnet(run)) = work(&manager, &storage).await else {
            panic!("no five-hop mixnet run was handed out");
        };

        let submission = FiveHopMixnetResult {
            run_id: run.id,
            sessions: vec![batch_entry(1, FIXTURE_EPOCH, 0), failed_entry(2)],
        };
        manager
            .submit_five_hop_mixnet_result(&storage, submission)
            .await
            .unwrap();

        assert_eq!(
            stored_verdicts(&storage, FIXTURE_EPOCH).await,
            vec![(1, true)]
        );
        let again = manager
            .submit_five_hop_mixnet_result(&storage, failed_sessions(run.id, &[1, 2]))
            .await;
        assert!(matches!(again, Err(ApiError::FiveHopMixnetRunNotInFlight)));
    }

    // The discard rule is applied as a run is submitted, each session judged against the others of
    // its run: losses of 0.5% and 11% are further apart than the 5-point margin, so the worse is
    // discarded, and a failed session takes no part.
    #[tokio::test]
    async fn the_sessions_of_a_run_are_judged_against_each_other_as_it_is_submitted() {
        let mut config = test_config(true);
        config.five_hop_liveness.gateways_per_run = 3;
        let manager = WorkManager {
            one_hop_mixnet_schedules: config.schedules(),
            five_hop_mixnet: config.five_hop_mixnet_run_config(),
        };
        let storage = storage_with(&[gateway(1), gateway(2), gateway(3)]).await;
        for node_id in 1..=3 {
            gateway_scored(&storage, node_id, 100, Duration::ZERO).await;
        }
        let Some(WorkAssignment::FiveHopMixnet(run)) = work(&manager, &storage).await else {
            panic!("no five-hop mixnet run was handed out");
        };

        let submission = FiveHopMixnetResult {
            run_id: run.id,
            sessions: vec![
                batch_entry(1, FIXTURE_EPOCH, 1),
                batch_entry(2, FIXTURE_EPOCH, 20),
                failed_entry(3),
            ],
        };
        manager
            .submit_five_hop_mixnet_result(&storage, submission)
            .await
            .unwrap();

        assert_eq!(
            stored_verdicts(&storage, FIXTURE_EPOCH).await,
            vec![(1, true), (2, false)]
        );
    }

    // An epoch's sessions are scored as the epoch after it is materialised, so once epoch 7 is, a
    // run naming epoch 6 can no longer count and is refused, storing nothing. The refused run stays
    // in flight, and its batches naming epoch 7, not yet scored, are accepted.
    #[tokio::test]
    async fn a_run_whose_epoch_was_scored_is_refused() {
        let manager = manager_with_five_hop_mixnet_runs();
        let storage = storage_with(&[gateway(1), gateway(2)]).await;
        gateway_scored(&storage, 1, 100, Duration::ZERO).await;
        gateway_scored(&storage, 2, 100, Duration::ZERO).await;
        storage
            .batch_insert_mixnet_epoch_aggregates(&[aggregate(1, TestKind::GatewayLiveness, 1.0)])
            .await
            .unwrap();
        let Some(WorkAssignment::FiveHopMixnet(run)) = work(&manager, &storage).await else {
            panic!("no five-hop mixnet run was handed out");
        };
        let naming = |mixnet_epoch| FiveHopMixnetResult {
            run_id: run.id,
            sessions: vec![
                batch_entry(1, mixnet_epoch, 0),
                batch_entry(2, mixnet_epoch, 0),
            ],
        };

        let scored_epoch = FIXTURE_EPOCH - 1;
        let late = manager
            .submit_five_hop_mixnet_result(&storage, naming(scored_epoch))
            .await;
        assert!(matches!(late, Err(ApiError::FiveHopMixnetRunNotInFlight)));
        assert!(stored_verdicts(&storage, scored_epoch).await.is_empty());

        manager
            .submit_five_hop_mixnet_result(&storage, naming(FIXTURE_EPOCH))
            .await
            .unwrap();
        assert_eq!(stored_verdicts(&storage, FIXTURE_EPOCH).await.len(), 2);
    }
}

#[cfg(test)]
mod five_hop_mixnet_draw {
    use super::*;
    use crate::orchestrator::config::test_config;
    use crate::storage::models::{
        CompletedTestRun, gateway_liveness_measurements, gateway_stress_measurements,
        minimal_test_run,
    };
    use nym_network_monitor_orchestrator_requests::models::RunMeasurements;

    /// The shipped five-hop mixnet run settings.
    fn shipped() -> FiveHopMixnetRunConfig {
        test_config(true).five_hop_mixnet_run_config().unwrap()
    }

    /// A candidate whose latest gateway liveness run scored `liveness / 100` and whose latest
    /// gateway stress run scored `stress / 100`.
    fn candidate_scoring(
        node_id: i64,
        liveness: usize,
        stress: usize,
        in_flight: bool,
    ) -> FiveHopMixnetGatewayCandidate {
        let run = |measurements: RunMeasurements| CompletedTestRun {
            id: node_id,
            run: minimal_test_run(node_id),
            agent_address: None,
            measurements,
        };
        FiveHopMixnetGatewayCandidate {
            node_id,
            identity_key: String::new(),
            in_flight,
            latest_gateway_liveness: run(gateway_liveness_measurements(liveness)),
            latest_gateway_stress: run(gateway_stress_measurements(stress)),
        }
    }

    /// A candidate whose latest runs of both gateway kinds scored `delivered / 100`.
    fn candidate(node_id: i64, delivered: usize, in_flight: bool) -> FiveHopMixnetGatewayCandidate {
        candidate_scoring(node_id, delivered, delivered, in_flight)
    }

    /// The node ids `config` draws from `candidates`, sorted.
    fn drawn(
        config: &FiveHopMixnetRunConfig,
        candidates: Vec<FiveHopMixnetGatewayCandidate>,
    ) -> Vec<i64> {
        let mut drawn: Vec<i64> = config
            .draw_gateways(candidates)
            .iter()
            .map(|candidate| candidate.node_id)
            .collect();
        drawn.sort();
        drawn
    }

    // The minimum is the bar while at least the configured share (40%) of the candidates reach it,
    // the share itself included, and the fallback below it. Node 0 reaches it while under test,
    // and still counts: tests in flight play no part in the choice.
    #[test]
    fn the_bar_follows_the_share_of_candidates_at_the_minimum() {
        let config = shipped();
        let candidates = |at_minimum: i64| -> Vec<_> {
            (0..10)
                .map(|node_id| {
                    let delivered = if node_id < at_minimum { 100 } else { 99 };
                    candidate(node_id, delivered, node_id == 0)
                })
                .collect()
        };

        assert_eq!(config.bar(&candidates(5)), 1.0);
        assert_eq!(config.bar(&candidates(4)), 1.0);
        assert_eq!(config.bar(&candidates(3)), 0.98);
    }

    // Only a gateway whose latest runs reached the bar in use, and which is not under test, is drawn.
    // Each run carries more gateways than there are candidates, so what is drawn is what is fit.
    #[test]
    fn only_gateways_fit_at_the_bar_in_use_are_drawn() {
        let config = FiveHopMixnetRunConfig {
            gateways_per_run: 10,
            ..shipped()
        };

        // three of four at 1.0: the bar is the minimum, so 0.99 is not drawn, nor 4 under test
        let most_at_minimum = vec![
            candidate(1, 100, false),
            candidate(2, 100, false),
            candidate(3, 99, false),
            candidate(4, 100, true),
        ];
        assert_eq!(drawn(&config, most_at_minimum), vec![1, 2]);

        // one of five at 1.0: the bar is the fallback, so 0.99 and 0.98 are drawn, 0.9 never is,
        // and 5 is still under test
        let few_at_minimum = vec![
            candidate(1, 100, false),
            candidate(2, 99, false),
            candidate(3, 98, false),
            candidate(4, 90, false),
            candidate(5, 99, true),
        ];
        assert_eq!(drawn(&config, few_at_minimum), vec![1, 2, 3]);
    }

    // A gateway reaches a bar only when both its latest runs do, which decides both whether it is
    // drawn and whether it counts towards the share that picks the bar.
    #[test]
    fn a_gateway_is_fit_only_when_both_its_latest_runs_reach_the_bar() {
        let config = FiveHopMixnetRunConfig {
            gateways_per_run: 10,
            ..shipped()
        };

        // two of four reach 1.0 on both runs, so the bar is the minimum, and neither gateway with
        // one run at 0.99 is drawn, whichever of its runs that is
        let half_at_minimum = vec![
            candidate(1, 100, false),
            candidate(2, 100, false),
            candidate_scoring(3, 100, 99, false),
            candidate_scoring(4, 99, 100, false),
        ];
        assert_eq!(config.bar(&half_at_minimum), 1.0);
        assert_eq!(drawn(&config, half_at_minimum), vec![1, 2]);

        // three of four reach 1.0 on liveness but only one on both runs, so the bar is the
        // fallback; 3 is not drawn, its stress run below even that
        let one_at_minimum = vec![
            candidate(1, 100, false),
            candidate_scoring(2, 100, 98, false),
            candidate_scoring(3, 100, 97, false),
            candidate(4, 98, false),
        ];
        assert_eq!(config.bar(&one_at_minimum), 0.98);
        assert_eq!(drawn(&config, one_at_minimum), vec![1, 2, 4]);
    }
}
