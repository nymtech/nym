// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

use crate::orchestrator::prometheus::{PROMETHEUS_METRICS, PrometheusMetric, SubmissionOutcome};
use crate::storage::NetworkMonitorStorage;
use crate::storage::models::{CompletedTestRun, TestKind};
use anyhow::Context;
use nym_api_requests::models::v3::{
    BatchSubmissionResponse, LivenessTestBatchSubmission, LivenessTestBatchSubmissionContent,
    LivenessTestResult, StressTestBatchSubmission, StressTestBatchSubmissionContent,
    StressTestResult,
};
use nym_crypto::asymmetric::ed25519;
use nym_node_requests::api::Client;
use nym_task::ShutdownToken;
use nym_validator_client::client::NodeId;
use nym_validator_client::nym_api::NymApiClientExt;
use nym_validator_client::signable::SignableMessageBody;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;
use strum::IntoEnumIterator;
use time::OffsetDateTime;
use tokio::time::{Instant, MissedTickBehavior, interval_at};
use tracing::{error, info, warn};

/// The nym-api calls a submission sweep makes, one per stream.
///
/// A seam rather than a direct call on the client because everything below it is a
/// `reqwest::Client` with no transport to substitute, so a fake at the HTTP level would have to
/// bind a socket. It buys the watermark handling a test; it does NOT cover the route constants or
/// the wire encoding, since nothing crosses a wire when it is faked.
pub(crate) trait BatchSubmission {
    async fn submit_stress(
        &self,
        batch: &StressTestBatchSubmission,
    ) -> anyhow::Result<BatchSubmissionResponse>;

    async fn submit_liveness(
        &self,
        batch: &LivenessTestBatchSubmission,
    ) -> anyhow::Result<BatchSubmissionResponse>;
}

impl BatchSubmission for Client {
    async fn submit_stress(
        &self,
        batch: &StressTestBatchSubmission,
    ) -> anyhow::Result<BatchSubmissionResponse> {
        Ok(self.submit_stress_testing_results(batch).await?)
    }

    async fn submit_liveness(
        &self,
        batch: &LivenessTestBatchSubmission,
    ) -> anyhow::Result<BatchSubmissionResponse> {
        Ok(self.submit_liveness_testing_results(batch).await?)
    }
}

/// Background task that periodically drains freshly-completed test run results from the local
/// storage, wraps them into signed batch submissions, and POSTs each to the nym-api.
///
/// One stream per test kind, each over its own results table with its own watermark. Both liveness
/// kinds post to the liveness endpoint and both stress kinds to the stress endpoint, and nym-api
/// keeps its replay high-water mark per endpoint per signer, so batch timestamps strictly increase
/// across a whole sweep rather than per stream.
///
/// Results are kept in local storage (and subject to the `testrun_eviction_age` retention window)
/// so that a transient nym-api outage or a crashed orchestrator doesn't silently lose
/// measurements - the next successful submission sweep will pick up anything that was missed.
pub(crate) struct ResultSubmitter<C = Client> {
    /// Nym-api client used to reach the endpoints that accept batch submissions.
    client: C,

    /// Handle to the local SQLite database from which pending results are drained.
    storage: NetworkMonitorStorage,

    /// Ed25519 key pair whose private half signs each batch submission and whose public half
    /// is the `signer` nym-api validates against the authorised-monitors set.
    identity_keys: Arc<ed25519::KeyPair>,

    /// Cadence at which [`Self::run`] attempts a submission sweep.
    submission_interval: Duration,

    /// Maximum number of results one POST carries, applied per stream rather than per sweep
    result_submission_batch_size: usize,

    shutdown_token: ShutdownToken,
}

impl<C: BatchSubmission> ResultSubmitter<C> {
    pub(crate) fn new(
        client: C,
        storage: NetworkMonitorStorage,
        identity_keys: Arc<ed25519::KeyPair>,
        submission_interval: Duration,
        result_submission_batch_size: usize,
        shutdown_token: ShutdownToken,
    ) -> Self {
        ResultSubmitter {
            client,
            storage,
            identity_keys,
            submission_interval,
            result_submission_batch_size,
            shutdown_token,
        }
    }

    /// Perform a single submission sweep across every stream.
    ///
    /// Each test kind is its own stream with its own watermark, posting to its family's nym-api
    /// endpoint (the two kinds of a family share one), so a sweep is one call per kind, driven off the
    /// kinds themselves so a new one cannot be added without a stream to submit it. A stream that
    /// fails is logged and the sweep moves on to the next: an unreachable endpoint must not hold
    /// back a stream that would otherwise drain.
    async fn submit_pending_results(&self) {
        // shared by every stream, since the two streams of a family post to the same endpoint
        let mut last_timestamp = OffsetDateTime::now_utc();
        for kind in TestKind::iter() {
            if let Err(err) = self.submit_stream(kind, &mut last_timestamp).await {
                error!("failed to submit {kind} results to nym-api: {err:#}");
            }
        }
    }

    // r[impl nmv3.batch-submission]
    /// Drain one stream: read every row of that kind's results table produced since the stream's
    /// last acknowledged batch, wrap them into a signed batch submission, POST it to that kind's
    /// endpoint, and - only on success - advance that stream's watermark.
    ///
    /// No-ops silently when there is nothing new to submit.
    ///
    /// The watermark is intentionally advanced **after** the POST returns `Ok`. A crash or
    /// network failure between these two steps re-sends the same rows under a fresh batch
    /// timestamp on the next sweep - harmless because nym-api's replay protection is batch-level
    /// (it rejects stale/duplicate batches, not re-seen row contents) and duplicate inserts at
    /// the row level are rare and tolerable. This bias towards at-least-once delivery is
    /// deliberate: losing measurements is worse than occasionally duplicating them.
    ///
    /// Failing mid-sweep therefore leaves this stream's watermark wherever its last accepted chunk
    /// put it, and every other stream's untouched.
    async fn submit_stream(
        &self,
        kind: TestKind,
        last_timestamp: &mut OffsetDateTime,
    ) -> anyhow::Result<()> {
        info!("attempting to submit {kind} results to nym-api");
        let last_submitted = self.storage.get_last_submitted_testrun_id(kind).await?;
        // `None` means "never submitted" - treat as 0, which pulls every run of that kind currently
        // in its table (each table's id is AUTOINCREMENT, so always >= 1).
        let after_id = last_submitted.unwrap_or(0);

        let pending = self.storage.get_testruns_after(kind, after_id).await?;
        if pending.is_empty() {
            info!("{kind} result submission sweep: no new results");
            return Ok(());
        }

        info!("{} pending {kind} test results to submit", pending.len());

        // nym-api requires each submission's timestamp to be strictly greater than the previous one
        // for a given signer ON THAT ENDPOINT (replay protection). Within a single sweep, two
        // consecutive chunks could otherwise share a `now_utc()` reading if the host clock has
        // too-coarse resolution or steps backwards, which would get the second chunk rejected.
        // Track the last timestamp the sweep used and bump by a nanosecond if `now_utc()` hasn't
        // advanced past it.
        for chunk in pending.chunks(self.result_submission_batch_size) {
            // `get_testruns_after` returns rows ordered by id ASC, so the last row carries the
            // highest id and is what we advance the watermark to once the batch is accepted.
            #[allow(clippy::expect_used)]
            let max_id = chunk.last().expect("chunk is non-empty").id;
            let batch_size = chunk.len();

            let now = OffsetDateTime::now_utc();
            let timestamp = if now > *last_timestamp {
                now
            } else {
                *last_timestamp + time::Duration::NANOSECOND
            };
            *last_timestamp = timestamp;

            let response = match kind {
                TestKind::MixnodeLiveness | TestKind::GatewayLiveness => {
                    self.post_liveness_batch(timestamp, chunk).await
                }
                TestKind::MixnodeStress | TestKind::GatewayStress => {
                    self.post_stress_batch(timestamp, chunk).await
                }
            }
            .with_context(|| format!("failed to POST {kind} batch submission to nym-api"))?;

            self.storage
                .set_last_submitted_testrun_id(kind, max_id)
                .await?;
            info!(
                "submitted {batch_size} {kind} results batch to nym-api (testrun ids up to {max_id})"
            );
            Self::report_submission_outcome(kind, batch_size, response);
        }

        Ok(())
    }

    /// Signs and posts one chunk of stress runs to the stress endpoint.
    async fn post_stress_batch(
        &self,
        timestamp: OffsetDateTime,
        chunk: &[CompletedTestRun],
    ) -> anyhow::Result<BatchSubmissionResponse> {
        let body = StressTestBatchSubmissionContent {
            signer: *self.identity_keys.public_key(),
            timestamp,
            results: chunk.iter().map(StressTestResult::from).collect(),
        };
        let signed = body.sign(self.identity_keys.private_key());

        self.client.submit_stress(&signed).await
    }

    /// Signs and posts one chunk of liveness runs to the liveness endpoint, which is separate from
    /// the stress one so that the two families do not share a replay high-water mark.
    ///
    /// Each run's score is multiplied by its node's five-hop liveness for the newest materialised
    /// epoch, when it has one there, so that nym-api's liveness figure includes it.
    async fn post_liveness_batch(
        &self,
        timestamp: OffsetDateTime,
        chunk: &[CompletedTestRun],
    ) -> anyhow::Result<BatchSubmissionResponse> {
        let five_hop_liveness = self.newest_five_hop_liveness().await?;
        let results = chunk
            .iter()
            .map(|run| {
                let mut result = LivenessTestResult::from(run);
                if let Some(five_hop_liveness) = five_hop_liveness.get(&result.node_id) {
                    result.test_performance *= five_hop_liveness;
                }
                result
            })
            .collect();

        let body = LivenessTestBatchSubmissionContent {
            signer: *self.identity_keys.public_key(),
            timestamp,
            results,
        };
        let signed = body.sign(self.identity_keys.private_key());

        self.client.submit_liveness(&signed).await
    }

    /// Each node's five-hop liveness for the newest materialised epoch, empty before any epoch is.
    async fn newest_five_hop_liveness(&self) -> anyhow::Result<BTreeMap<NodeId, f64>> {
        let Some(mixnet_epoch) = self.storage.get_last_materialised_mixnet_epoch().await? else {
            return Ok(BTreeMap::new());
        };

        let values = self
            .storage
            .get_mixnet_epoch_five_hop_liveness(mixnet_epoch)
            .await?;
        Ok(values
            .into_iter()
            // stored from a `NodeId`, so it fits
            .map(|value| (value.node_id as NodeId, value.score))
            .collect())
    }

    /// Records what nym-api did with a submitted batch: how many results it stored, how many it
    /// discarded as measurements it had already seen, and how many it dropped in validation.
    ///
    /// A batch is accepted as a whole even when every result in it deduplicates away, so without
    /// this the orchestrator cannot tell a stored batch from a silently discarded one. Duplicates
    /// are expected whenever a batch is resent, since the watermark only advances after a successful
    /// POST, but a count that stays non-zero across cycles means measurements are being lost.
    ///
    /// A count is absent when talking to a nym-api predating this reporting, which is distinct from
    /// zero and so is neither logged nor counted.
    fn report_submission_outcome(
        kind: TestKind,
        batch_size: usize,
        response: BatchSubmissionResponse,
    ) {
        if let Some(accepted) = response.accepted {
            PROMETHEUS_METRICS.inc_by_for_submission_outcome(
                PrometheusMetric::SubmittedResultsTotal,
                SubmissionOutcome::Accepted,
                accepted as i64,
            );
        }

        if let Some(rejected) = response.rejected {
            PROMETHEUS_METRICS.inc_by_for_submission_outcome(
                PrometheusMetric::SubmittedResultsTotal,
                SubmissionOutcome::Rejected,
                rejected as i64,
            );
            if rejected > 0 {
                warn!(
                    "nym-api dropped {rejected} of {batch_size} submitted {kind} results in \
                     per-entry validation"
                );
            }
        }

        if let Some(duplicates) = response.duplicates {
            PROMETHEUS_METRICS.inc_by_for_submission_outcome(
                PrometheusMetric::SubmittedResultsTotal,
                SubmissionOutcome::Duplicate,
                duplicates as i64,
            );
            if duplicates > 0 {
                warn!(
                    "nym-api had already stored {duplicates} of {batch_size} submitted {kind} \
                     results and discarded them - expected if this batch was retried, but if it \
                     persists then these measurements are being lost"
                );
            }
        }
    }

    /// Run the submission loop until the shutdown token is cancelled.
    ///
    /// The first tick is deliberately offset by `submission_interval` so the orchestrator has
    /// time to finish start-up reconciliation (chain authorisation check, etc.) before the first
    /// submission is attempted. `MissedTickBehavior::Delay` avoids burst catch-up ticks if a
    /// sweep runs long under DB or network pressure.
    pub(crate) async fn run(&self) {
        let mut interval = interval_at(
            Instant::now() + self.submission_interval,
            self.submission_interval,
        );
        interval.set_missed_tick_behavior(MissedTickBehavior::Delay);

        loop {
            tokio::select! {
                biased;
                _ = self.shutdown_token.cancelled() => break,
                // a failing stream is logged per kind inside the sweep and never kills the task -
                // local storage retains its pending rows until the retention window expires, so the
                // next tick retries and catches up once the nym-api is reachable again
                _ = interval.tick() => self.submit_pending_results().await,
            }
        }

        info!("result submitter stopped");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::models::{
        FIXTURE_SEEN_AT, aggregate, described_node, measured_five_hop_liveness,
        minimal_measurement, minimal_measurements, minimal_test_run,
    };
    use nym_network_monitor_orchestrator_requests::models::{
        InterfaceMeasurement, RunMeasurements,
    };
    use nym_test_utils::helpers::seeded_rng;
    use std::sync::Mutex;

    /// The two nym-api endpoints a sweep posts to.
    #[derive(Debug, Copy, Clone, PartialEq, Eq)]
    enum Endpoint {
        Stress,
        Liveness,
    }

    /// One result as it was posted.
    struct PostedResult {
        node_id: u32,
        performance: f64,

        /// The role a stress result declares; a liveness result carries none.
        is_mixnode: Option<bool>,
    }

    /// One batch an endpoint accepted.
    struct ReceivedBatch {
        endpoint: Endpoint,
        timestamp: OffsetDateTime,
        results: Vec<PostedResult>,
    }

    /// Stands in for the nym-api: records what each endpoint accepted, can be told that one of them
    /// is refusing batches, and like the real one refuses a batch whose timestamp is not strictly
    /// greater than the last one that endpoint accepted from this signer.
    ///
    /// Runs are identified by node, since every kind numbers its runs from 1 and two streams can
    /// post the same testrun id to one endpoint.
    struct FakeNymApi {
        signer: ed25519::PublicKey,
        failing: Option<Endpoint>,
        received: Mutex<Vec<ReceivedBatch>>,
    }

    impl FakeNymApi {
        fn new(signer: ed25519::PublicKey, failing: Option<Endpoint>) -> Self {
            FakeNymApi {
                signer,
                failing,
                received: Mutex::new(Vec::new()),
            }
        }

        /// The nodes whose runs this endpoint accepted, in the order they arrived.
        #[allow(clippy::expect_used)]
        fn accepted(&self, endpoint: Endpoint) -> Vec<u32> {
            self.received
                .lock()
                .expect("poisoned")
                .iter()
                .filter(|batch| batch.endpoint == endpoint)
                .flat_map(|batch| batch.results.iter().map(|result| result.node_id))
                .collect()
        }

        /// The performances this endpoint accepted, in the order they arrived.
        #[allow(clippy::expect_used)]
        fn performances(&self, endpoint: Endpoint) -> Vec<f64> {
            self.received
                .lock()
                .expect("poisoned")
                .iter()
                .filter(|batch| batch.endpoint == endpoint)
                .flat_map(|batch| batch.results.iter().map(|result| result.performance))
                .collect()
        }

        /// The role each result this endpoint accepted declared, in the order they arrived.
        #[allow(clippy::expect_used)]
        fn declared_mixnode(&self, endpoint: Endpoint) -> Vec<Option<bool>> {
            self.received
                .lock()
                .expect("poisoned")
                .iter()
                .filter(|batch| batch.endpoint == endpoint)
                .flat_map(|batch| batch.results.iter().map(|result| result.is_mixnode))
                .collect()
        }

        /// The timestamps of the batches this endpoint accepted, in the order they arrived.
        #[allow(clippy::expect_used)]
        fn timestamps(&self, endpoint: Endpoint) -> Vec<OffsetDateTime> {
            self.received
                .lock()
                .expect("poisoned")
                .iter()
                .filter(|batch| batch.endpoint == endpoint)
                .map(|batch| batch.timestamp)
                .collect()
        }

        #[allow(clippy::expect_used)]
        fn accept(
            &self,
            endpoint: Endpoint,
            timestamp: OffsetDateTime,
            results: Vec<PostedResult>,
        ) -> anyhow::Result<()> {
            if self.failing == Some(endpoint) {
                anyhow::bail!("nym-api is refusing {endpoint:?} batches");
            }
            let mut received = self.received.lock().expect("poisoned");
            let last = received
                .iter()
                .filter(|batch| batch.endpoint == endpoint)
                .map(|batch| batch.timestamp)
                .max();
            if last.is_some_and(|last| timestamp <= last) {
                anyhow::bail!("{endpoint:?} batch replays an earlier timestamp");
            }
            received.push(ReceivedBatch {
                endpoint,
                timestamp,
                results,
            });
            Ok(())
        }
    }

    impl BatchSubmission for FakeNymApi {
        async fn submit_stress(
            &self,
            batch: &StressTestBatchSubmission,
        ) -> anyhow::Result<BatchSubmissionResponse> {
            assert!(
                batch.verify_signature(&self.signer),
                "batch was not signed by the submitting orchestrator"
            );
            self.accept(
                Endpoint::Stress,
                batch.body.timestamp,
                batch
                    .body
                    .results
                    .iter()
                    .map(|result| PostedResult {
                        node_id: result.node_id,
                        performance: result.test_performance,
                        is_mixnode: Some(result.is_mixnode),
                    })
                    .collect(),
            )?;
            Ok(BatchSubmissionResponse::default())
        }

        async fn submit_liveness(
            &self,
            batch: &LivenessTestBatchSubmission,
        ) -> anyhow::Result<BatchSubmissionResponse> {
            assert!(
                batch.verify_signature(&self.signer),
                "batch was not signed by the submitting orchestrator"
            );
            self.accept(
                Endpoint::Liveness,
                batch.body.timestamp,
                batch
                    .body
                    .results
                    .iter()
                    .map(|result| PostedResult {
                        node_id: result.node_id,
                        performance: result.test_performance,
                        is_mixnode: None,
                    })
                    .collect(),
            )?;
            Ok(BatchSubmissionResponse::default())
        }
    }

    /// Storage holding one completed run of each listed kind, the nth against node `n + 1`, which
    /// is described in every role so any kind can be recorded against it.
    async fn storage_with(runs: &[TestKind]) -> NetworkMonitorStorage {
        let storage = NetworkMonitorStorage::in_memory().await;

        for (index, kind) in runs.iter().enumerate() {
            let node_id = index as i64 + 1;
            storage
                .store_refresh(
                    &[described_node(node_id, "1.2.3.4", true, true)],
                    FIXTURE_SEEN_AT,
                )
                .await
                .unwrap();
            storage
                .storage_manager
                .insert_test_run(&minimal_test_run(node_id), &minimal_measurements(*kind))
                .await
                .unwrap();
        }

        storage
    }

    fn submitter(
        storage: NetworkMonitorStorage,
        client: FakeNymApi,
        identity_keys: Arc<ed25519::KeyPair>,
    ) -> ResultSubmitter<FakeNymApi> {
        ResultSubmitter::new(
            client,
            storage,
            identity_keys,
            Duration::from_secs(900),
            50,
            ShutdownToken::new(),
        )
    }

    fn identity_keys() -> Arc<ed25519::KeyPair> {
        Arc::new(ed25519::KeyPair::new(&mut seeded_rng([42u8; 32])))
    }

    /// Mixnode stress runs against nodes 1 and 2, a mixnode liveness run against node 3, a gateway
    /// liveness run against node 4 and a gateway stress run against node 5. Each kind numbers its
    /// runs from 1, so the mixnode stress runs are ids 1 and 2 and every other run is id 1 of its
    /// own kind.
    async fn every_stream() -> NetworkMonitorStorage {
        storage_with(&[
            TestKind::MixnodeStress,
            TestKind::MixnodeStress,
            TestKind::MixnodeLiveness,
            TestKind::GatewayLiveness,
            TestKind::GatewayStress,
        ])
        .await
    }

    async fn watermark(storage: &NetworkMonitorStorage, kind: TestKind) -> Option<i64> {
        storage.get_last_submitted_testrun_id(kind).await.unwrap()
    }

    // r[verify nmv3.batch-submission]
    #[tokio::test]
    async fn each_stream_submits_only_its_own_runs_and_advances_only_its_own_watermark() {
        let storage = every_stream().await;
        let keys = identity_keys();
        let submitter = submitter(
            storage.clone(),
            FakeNymApi::new(*keys.public_key(), None),
            keys,
        );

        submitter.submit_pending_results().await;

        // the kinds of each family share its endpoint, the mixnode kind first
        assert_eq!(submitter.client.accepted(Endpoint::Stress), vec![1, 2, 5]);
        assert_eq!(submitter.client.accepted(Endpoint::Liveness), vec![3, 4]);
        assert_eq!(watermark(&storage, TestKind::MixnodeStress).await, Some(2));
        assert_eq!(watermark(&storage, TestKind::GatewayStress).await, Some(1));
        assert_eq!(
            watermark(&storage, TestKind::MixnodeLiveness).await,
            Some(1)
        );
        assert_eq!(
            watermark(&storage, TestKind::GatewayLiveness).await,
            Some(1)
        );
    }

    // r[verify nmv3.batch-submission]
    /// The failing streams must not lose their rows: leaving their watermarks unmoved is what
    /// re-sends them on the next sweep. Both liveness streams share the refusing endpoint, and
    /// both stress streams, which come after them in the sweep, still drain.
    #[tokio::test]
    async fn a_failing_endpoint_leaves_its_streams_watermarks_unmoved_and_the_other_advancing() {
        let storage = every_stream().await;
        let keys = identity_keys();
        let submitter = submitter(
            storage.clone(),
            FakeNymApi::new(*keys.public_key(), Some(Endpoint::Liveness)),
            keys,
        );

        submitter.submit_pending_results().await;

        assert_eq!(watermark(&storage, TestKind::MixnodeStress).await, Some(2));
        assert_eq!(watermark(&storage, TestKind::GatewayStress).await, Some(1));
        assert_eq!(watermark(&storage, TestKind::MixnodeLiveness).await, None);
        assert_eq!(watermark(&storage, TestKind::GatewayLiveness).await, None);
    }

    /// The mirror of the case above.
    #[tokio::test]
    async fn a_failing_stress_stream_does_not_hold_back_liveness() {
        let storage = every_stream().await;
        let keys = identity_keys();
        let submitter = submitter(
            storage.clone(),
            FakeNymApi::new(*keys.public_key(), Some(Endpoint::Stress)),
            keys,
        );

        submitter.submit_pending_results().await;

        assert_eq!(watermark(&storage, TestKind::MixnodeStress).await, None);
        assert_eq!(watermark(&storage, TestKind::GatewayStress).await, None);
        assert_eq!(submitter.client.accepted(Endpoint::Liveness), vec![3, 4]);
        assert_eq!(
            watermark(&storage, TestKind::MixnodeLiveness).await,
            Some(1)
        );
        assert_eq!(
            watermark(&storage, TestKind::GatewayLiveness).await,
            Some(1)
        );
    }

    // r[verify nmv3.batch-submission]
    /// An accepted run is not re-sent, which is the watermark being read as well as written.
    #[tokio::test]
    async fn a_second_sweep_resubmits_nothing() {
        let storage = every_stream().await;
        let keys = identity_keys();
        let submitter = submitter(
            storage.clone(),
            FakeNymApi::new(*keys.public_key(), None),
            keys,
        );

        submitter.submit_pending_results().await;
        submitter.submit_pending_results().await;

        assert_eq!(submitter.client.accepted(Endpoint::Stress), vec![1, 2, 5]);
        assert_eq!(submitter.client.accepted(Endpoint::Liveness), vec![3, 4]);
    }

    // r[verify nmv3.batch-submission]
    /// A gateway stress run is posted to the stress endpoint beside the mixnode ones, declaring
    /// that its node was not probed as a mixnode.
    #[tokio::test]
    async fn a_gateway_stress_run_is_posted_as_stress_of_a_non_mixnode() {
        let storage = storage_with(&[TestKind::MixnodeStress, TestKind::GatewayStress]).await;
        let keys = identity_keys();
        let submitter = submitter(
            storage.clone(),
            FakeNymApi::new(*keys.public_key(), None),
            keys,
        );

        submitter.submit_pending_results().await;

        assert_eq!(submitter.client.accepted(Endpoint::Stress), vec![1, 2]);
        assert_eq!(
            submitter.client.declared_mixnode(Endpoint::Stress),
            vec![Some(true), Some(false)]
        );
        assert_eq!(watermark(&storage, TestKind::GatewayStress).await, Some(1));
    }

    /// A stream whose rows exceed one batch advances to the last id of each accepted chunk, so a
    /// failure part-way through keeps whatever was already acknowledged.
    #[tokio::test]
    async fn a_stream_larger_than_one_batch_is_chunked() {
        let storage = storage_with(&[TestKind::MixnodeStress; 3]).await;
        let keys = identity_keys();
        let client = FakeNymApi::new(*keys.public_key(), None);
        let submitter = ResultSubmitter::new(
            client,
            storage.clone(),
            keys,
            Duration::from_secs(900),
            2,
            ShutdownToken::new(),
        );

        submitter.submit_pending_results().await;

        assert_eq!(submitter.client.accepted(Endpoint::Stress), vec![1, 2, 3]);
        assert_eq!(watermark(&storage, TestKind::MixnodeStress).await, Some(3));
    }

    // r[verify nmv3.batch-submission]
    /// nym-api keeps one replay mark per endpoint, and two streams post to the liveness one, so
    /// every batch of a sweep must be timestamped after the previous one even across streams. The
    /// fake refuses a batch that is not, as nym-api does, so a refused one would leave a watermark
    /// behind. With a real clock this pins the contract rather than reproducing a coarse clock.
    #[tokio::test]
    async fn batches_from_both_liveness_streams_have_strictly_increasing_timestamps() {
        let storage = storage_with(&[
            TestKind::MixnodeLiveness,
            TestKind::MixnodeLiveness,
            TestKind::GatewayLiveness,
            TestKind::GatewayLiveness,
        ])
        .await;
        let keys = identity_keys();
        let client = FakeNymApi::new(*keys.public_key(), None);
        let submitter = ResultSubmitter::new(
            client,
            storage.clone(),
            keys,
            Duration::from_secs(900),
            1,
            ShutdownToken::new(),
        );

        submitter.submit_pending_results().await;

        assert_eq!(
            submitter.client.accepted(Endpoint::Liveness),
            vec![1, 2, 3, 4]
        );
        let timestamps = submitter.client.timestamps(Endpoint::Liveness);
        assert_eq!(timestamps.len(), 4);
        assert!(timestamps.windows(2).all(|pair| pair[0] < pair[1]));
        assert_eq!(
            watermark(&storage, TestKind::MixnodeLiveness).await,
            Some(2)
        );
        assert_eq!(
            watermark(&storage, TestKind::GatewayLiveness).await,
            Some(2)
        );
    }

    /// nym-api's own liveness figure includes five-hop liveness: a posted liveness run is scaled by
    /// its node's value stored for the newest materialised epoch, while a stress run is posted as
    /// the run measured it.
    #[tokio::test]
    async fn a_posted_liveness_run_is_scaled_and_a_posted_stress_run_is_not() {
        let storage = NetworkMonitorStorage::in_memory().await;
        storage
            .store_refresh(&[described_node(1, "1.2.3.4", true, true)], FIXTURE_SEEN_AT)
            .await
            .unwrap();
        let every_packet_back = InterfaceMeasurement {
            packets_sent: 10,
            packets_received: 10,
            ..minimal_measurement()
        };
        for measurements in [
            RunMeasurements::MixnodeLiveness {
                mix_forwarding: every_packet_back.clone(),
            },
            RunMeasurements::MixnodeStress {
                mix_forwarding: every_packet_back,
            },
        ] {
            storage
                .storage_manager
                .insert_test_run(&minimal_test_run(1), &measurements)
                .await
                .unwrap();
        }
        // the aggregate makes FIXTURE_EPOCH the newest materialised epoch
        storage
            .batch_insert_mixnet_epoch_aggregates(&[aggregate(1, TestKind::MixnodeStress, 1.0)])
            .await
            .unwrap();
        storage
            .batch_insert_mixnet_epoch_five_hop_liveness(&[measured_five_hop_liveness(1, 0.9)])
            .await
            .unwrap();
        let keys = identity_keys();
        let submitter = submitter(storage, FakeNymApi::new(*keys.public_key(), None), keys);

        submitter.submit_pending_results().await;

        assert_eq!(submitter.client.performances(Endpoint::Liveness), vec![0.9]);
        assert_eq!(submitter.client.performances(Endpoint::Stress), vec![1.0]);
    }
}
