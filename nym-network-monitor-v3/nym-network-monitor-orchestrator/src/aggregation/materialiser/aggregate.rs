// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

use crate::aggregation::aggregate_runs;
use crate::orchestrator::config::AggregationWindows;
use crate::storage::NetworkMonitorStorage;
use crate::storage::models::{MixnetEpochAggregate, TestKind, TestRunWindow};
use nym_validator_client::nyxd::nym_mixnet_contract_common::{EpochId, Interval};
use std::ops::RangeInclusive;
use std::time::Duration;
use strum::IntoEnumIterator;
use time::OffsetDateTime;
use tracing::{info, warn};

/// Computes each epoch's aggregates once, as that epoch begins.
///
/// The value for an epoch covers the window PRECEDING it, so it is fully determined the instant the
/// epoch opens and is available for the whole of it. That is what the whole arrangement is for: a
/// consumer reads the value the moment the epoch closes and cannot wait for it to be produced.
pub(crate) struct AggregateMaterialiser {
    storage: NetworkMonitorStorage,

    windows: AggregationWindows,

    /// How long completed runs are kept, which bounds how far back an epoch can be recovered.
    testrun_retention: Duration,
}

impl AggregateMaterialiser {
    pub(crate) fn new(
        windows: AggregationWindows,
        testrun_retention: Duration,
        storage: NetworkMonitorStorage,
    ) -> Self {
        AggregateMaterialiser {
            storage,
            windows,
            testrun_retention,
        }
    }

    // r[impl nmv3.epoch.once-per-transition]
    /// Computes and stores every node's aggregates for `mixnet_epoch`, which began at
    /// `epoch_start`, one kind at a time.
    ///
    /// Driven by the stored runs rather than by the registry: an aggregate is only ever written
    /// where runs exist, so the nodes worth considering are exactly the ones a window turned up.
    pub(super) async fn materialise(
        &self,
        mixnet_epoch: EpochId,
        epoch_start: OffsetDateTime,
    ) -> anyhow::Result<()> {
        let retained_from = OffsetDateTime::now_utc() - self.testrun_retention;
        let mut aggregates = Vec::new();

        for test_kind in TestKind::iter() {
            let window = TestRunWindow::ending_at(epoch_start, self.windows.for_kind(test_kind));

            // a window reaching back further than retention would be computed over whatever happens
            // to still be there, producing a plausible figure derived from part of the evidence.
            // that is worse than no figure, so this kind is left without one. checked per kind
            // because the windows differ: an epoch can still be recoverable for liveness at a point
            // where it no longer is for stress
            if window.start < retained_from {
                warn!(
                    mixnet_epoch,
                    %test_kind,
                    window_start = %window.start,
                    %retained_from,
                    "skipping a kind whose window reaches beyond test run retention"
                );
                continue;
            }

            let runs = self
                .storage
                .get_testruns_in_window(test_kind, window)
                .await?;
            let node_aggregates = aggregate_runs(runs);
            let measured = node_aggregates.len();

            for (node_id, aggregate) in node_aggregates {
                aggregates.push(MixnetEpochAggregate {
                    mixnet_epoch: mixnet_epoch as i64,
                    epoch_start,
                    node_id,
                    test_kind,
                    score: aggregate.score,
                    samples: i64::from(aggregate.samples),
                });
            }

            info!(
                mixnet_epoch,
                %test_kind,
                window_start = %window.start,
                measured,
                "materialised a kind's aggregates"
            );
        }

        self.storage
            .batch_insert_mixnet_epoch_aggregates(&aggregates)
            .await?;
        Ok(())
    }

    // r[impl nmv3.epoch.backfill]
    /// The epochs yet to be materialised: from the one after the last stored through to the one in
    /// progress in `interval`.
    ///
    /// Deliberately ONE range for what would otherwise be three paths. In the steady state it holds
    /// a single epoch, the one that has just begun. After a restart that spanned transitions it
    /// holds the epochs missed, which is the backfill: a hole is permanent once its runs age out,
    /// while recomputing is cheap and the data is usually still there. And on a first deployment
    /// there is no last epoch, so the range starts at the one already in progress - the same code
    /// path as recovery, which is worth having exercised on every deploy rather than only during an
    /// incident.
    ///
    /// Where the range starts is read back from storage rather than remembered by the task, because
    /// a process that has just started has no memory of what the one before it did. When nothing has
    /// advanced the range comes out empty, which is what makes a repeated pass a no-op in its own
    /// right rather than by leaning on the write refusing to overwrite.
    ///
    /// A backfilled value can differ from the one that would have been written at the time, because
    /// results have arrived since. That is accepted: evidence that is more complete is not worse.
    pub(super) async fn pending_epochs(
        &self,
        interval: &Interval,
    ) -> anyhow::Result<RangeInclusive<EpochId>> {
        let current = interval.current_epoch_absolute_id();
        let last_materialised = self.storage.get_last_materialised_mixnet_epoch().await?;

        // `last + 1` in the steady state; the epoch in progress when there is no last one. a range
        // that starts past `current` is empty, which covers the chain not having advanced yet
        let first = last_materialised.map_or(current, |last| last + 1);
        Ok(first..=current)
    }
}

/// Fixtures shared with the materialiser's own tests.
#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::storage::models::{
        FIXTURE_SEEN_AT, NewTestRun, minimal_measurement, minimal_test_run, mixnode,
    };
    use cosmwasm_std::Timestamp;
    use cosmwasm_std::testing::mock_env;
    use nym_network_monitor_orchestrator_requests::models::{
        InterfaceMeasurement, RunMeasurements,
    };

    pub(crate) const EPOCH_LENGTH: Duration = Duration::from_secs(60 * 60);
    pub(crate) const WINDOW: Duration = Duration::from_secs(2 * 60 * 60);
    pub(crate) const RETENTION: Duration = Duration::from_secs(6 * 60 * 60);
    pub(crate) const NODE: i64 = 1;

    /// The current time to whole seconds, the precision epoch boundaries have on chain, so a run
    /// placed relative to it lands on the side of a boundary the test intends.
    pub(crate) fn now() -> OffsetDateTime {
        OffsetDateTime::now_utc().replace_nanosecond(0).unwrap()
    }

    /// An interval whose current epoch has absolute id `epochs_elapsed` and began that many epochs
    /// after `first_epoch_start`.
    pub(crate) fn chain_at(first_epoch_start: OffsetDateTime, epochs_elapsed: u32) -> Interval {
        let mut env = mock_env();
        env.block.time = Timestamp::from_seconds(first_epoch_start.unix_timestamp() as u64);

        let mut interval = Interval::init_interval(100, EPOCH_LENGTH, &env);
        for _ in 0..epochs_elapsed {
            interval = interval.advance_epoch();
        }
        interval
    }

    /// Materialises whatever is pending against a chain reading `interval`.
    async fn materialise_at(storage: &NetworkMonitorStorage, interval: Interval) {
        let windows = AggregationWindows {
            stress: WINDOW,
            liveness: WINDOW,
        };
        let materialiser = AggregateMaterialiser::new(windows, RETENTION, storage.clone());
        for mixnet_epoch in materialiser.pending_epochs(&interval).await.unwrap() {
            materialiser
                .materialise(mixnet_epoch, interval.epoch_start(mixnet_epoch))
                .await
                .unwrap();
        }
    }

    pub(crate) async fn storage_with_node() -> NetworkMonitorStorage {
        let storage = NetworkMonitorStorage::in_memory().await;
        storage
            .store_refresh(&[mixnode(NODE)], FIXTURE_SEEN_AT)
            .await
            .unwrap();
        storage
    }

    /// Stores a stress run against [`NODE`] at `test_timestamp`, scoring `received / 10`.
    pub(crate) async fn store_run(
        storage: &NetworkMonitorStorage,
        test_timestamp: OffsetDateTime,
        received: usize,
    ) {
        let run = NewTestRun {
            test_timestamp,
            ..minimal_test_run(NODE)
        };
        let measurements = RunMeasurements::MixnodeStress {
            mix_forwarding: InterfaceMeasurement {
                packets_sent: 10,
                packets_received: received,
                ..minimal_measurement()
            },
        };
        storage
            .storage_manager
            .insert_test_run(&run, &measurements)
            .await
            .unwrap();
    }

    pub(crate) async fn stored_scores(
        storage: &NetworkMonitorStorage,
        mixnet_epoch: EpochId,
    ) -> Vec<f64> {
        storage
            .get_mixnet_epoch_aggregates(mixnet_epoch)
            .await
            .unwrap()
            .into_iter()
            .map(|aggregate| aggregate.score)
            .collect()
    }

    // what is served stops moving: a run landing inside an already-anchored window after its epoch
    // was materialised must not change a figure a consumer may already have read, but it is not
    // lost either, and counts towards the epochs whose windows still contain it
    // r[verify nmv3.epoch.once-per-transition]
    #[tokio::test]
    async fn a_late_result_leaves_its_epoch_alone_and_counts_towards_the_next() {
        let storage = storage_with_node().await;
        let now = now();

        // epoch 1 began an hour ago, so its window is [now - 3h, now - 1h); epoch 2 begins now, so
        // its window is [now - 2h, now). a run 90 minutes back falls in both
        let tested_at = now - EPOCH_LENGTH - EPOCH_LENGTH / 2;
        let epochs = chain_at(now - EPOCH_LENGTH * 2, 1);

        store_run(&storage, tested_at, 10).await;
        materialise_at(&storage, epochs).await;
        assert_eq!(stored_scores(&storage, 1).await, vec![1.0]);

        // a second run inside the same window arrives late, and would have made epoch 1's mean 0.5
        store_run(&storage, tested_at, 0).await;
        materialise_at(&storage, chain_at(now - EPOCH_LENGTH * 2, 2)).await;

        assert_eq!(
            stored_scores(&storage, 1).await,
            vec![1.0],
            "a published value moved when a late result arrived"
        );
        assert_eq!(
            stored_scores(&storage, 2).await,
            vec![0.5],
            "the late result was lost rather than counting towards a later epoch"
        );
    }

    // a restart spanning transitions would otherwise leave a permanent hole, since a hole cannot be
    // filled once its runs age out while recomputing is cheap and the data is usually still there
    // r[verify nmv3.epoch.backfill]
    #[tokio::test]
    async fn epochs_missed_while_down_are_backfilled() {
        let storage = storage_with_node().await;
        let now = now();
        let first_epoch_start = now - EPOCH_LENGTH * 3;

        // epoch 1 starts at now - 2h and covers [now - 4h, now - 2h); epoch 2 starts at now - 1h and
        // covers [now - 3h, now - 1h); epoch 3 starts now and covers [now - 2h, now). so the older
        // run belongs to epochs 1 and 2, and the newer one to epoch 3 alone
        store_run(&storage, now - EPOCH_LENGTH * 3, 2).await;
        store_run(&storage, now - EPOCH_LENGTH, 8).await;

        // the orchestrator was up for epoch 1 and then went away
        materialise_at(&storage, chain_at(first_epoch_start, 1)).await;
        assert_eq!(stored_scores(&storage, 1).await, vec![0.2]);

        // it comes back two transitions later, and recovers both rather than skipping to the newest
        materialise_at(&storage, chain_at(first_epoch_start, 3)).await;

        assert_eq!(
            stored_scores(&storage, 2).await,
            vec![0.2],
            "the epoch missed while down was left as a permanent hole"
        );
        assert_eq!(stored_scores(&storage, 3).await, vec![0.8]);
    }

    // computing over whatever survived eviction would publish a plausible figure derived from part
    // of the evidence, which is worse than publishing none
    // r[verify nmv3.epoch.backfill]
    #[tokio::test]
    async fn an_epoch_whose_window_predates_retention_is_left_empty() {
        let storage = storage_with_node().await;
        let now = now();

        // ten hourly epochs, the last of them starting now, against six hours of retention. epoch 1
        // covers [now - 11h, now - 9h), which is long gone; epoch 10 covers [now - 2h, now)
        let epochs_elapsed = 10;
        let first_epoch_start = now - EPOCH_LENGTH * epochs_elapsed;

        store_run(&storage, now - EPOCH_LENGTH * 10, 1).await;
        store_run(&storage, now - EPOCH_LENGTH, 9).await;

        // epoch 0 was materialised long ago, so the backfill range opens at epoch 1
        storage
            .batch_insert_mixnet_epoch_aggregates(&[MixnetEpochAggregate {
                mixnet_epoch: 0,
                epoch_start: first_epoch_start,
                node_id: NODE,
                test_kind: TestKind::MixnodeStress,
                score: 1.0,
                samples: 1,
            }])
            .await
            .unwrap();

        materialise_at(&storage, chain_at(first_epoch_start, epochs_elapsed)).await;

        assert!(
            stored_scores(&storage, 1).await.is_empty(),
            "an epoch reaching past retention was computed from whatever happened to survive"
        );
        assert_eq!(
            stored_scores(&storage, 10).await,
            vec![0.9],
            "an epoch still covered by retention was skipped along with the aged-out ones"
        );
    }
}
