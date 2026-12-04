// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

use crate::orchestrator::config::AggregationWindows;
use crate::storage::NetworkMonitorStorage;
use crate::submission::PerformanceSubmitter;
use anyhow::Context;
use nym_network_monitor_route_records::scoring::FailSequenceRule;
use nym_task::ShutdownToken;
use nym_validator_client::nyxd::Coin;
use nym_validator_client::nyxd::contract_traits::{
    MixnetQueryClient, PerformanceQueryClient, PerformanceSigningClient,
};
use nym_validator_client::nyxd::nym_mixnet_contract_common::Interval;
use std::time::Duration;
use time::OffsetDateTime;
use tokio::time::sleep;
use tracing::{error, info, warn};

mod aggregate;
mod config_score;
pub(crate) mod five_hop_liveness;
pub(crate) mod status;

use aggregate::AggregateMaterialiser;
use config_score::ConfigScoreMaterialiser;
use five_hop_liveness::{FiveHopLivenessMaterialiser, FiveHopLivenessMaterialiserConfig};
use status::MaterialiserStatusState;

/// Shortest wait between two looks at the chain, and the wait before retrying a failed pass.
///
/// Matters when an epoch is overdue: an epoch is advanced by a transaction, so the moment it was due
/// to end can pass with the chain still reporting it, and without a floor the loop would spin
/// against the predicted deadline until it finally moved. A failed pass waits only this long rather
/// than until the epoch's end, because the contract accepts a submission only while its epoch is in
/// progress.
const MIN_CHECK_INTERVAL: Duration = Duration::from_secs(60);

/// The value configuration the materialiser needs, grouped so construction takes one bundle rather
/// than a long argument list.
pub(crate) struct MaterialiserConfig {
    /// How far back each kind's aggregate reaches.
    pub(crate) windows: AggregationWindows,

    /// How long completed runs are kept, which bounds how far back an epoch can be recovered.
    pub(crate) testrun_retention: Duration,

    /// Minimum on-chain balance a node must hold to count as able to transact, for config scoring.
    pub(crate) minimum_balance: Coin,

    /// Config-score penalty applied to a node that cannot transact on chain.
    pub(crate) chain_interactions_penalty: f64,

    /// How five-hop liveness is materialised, or `None` while it is switched off.
    pub(crate) five_hop_liveness: Option<FiveHopLivenessMaterialiserConfig>,
}

/// Produces every per-`(node, epoch)` figure the orchestrator serves, one epoch at a time as that
/// epoch begins, and submits the epoch in progress's figures to the performance contract.
///
/// Owns the single task and the client it reads the contract's interval with, and drives three
/// members that each produce a different family of figures: [`FiveHopLivenessMaterialiser`] for
/// five-hop liveness (scored from the five-hop mixnet sessions of the epoch before or carried
/// forward, backfilled like the aggregates, absent while five-hop liveness is off),
/// [`AggregateMaterialiser`] for the windowed probe aggregates (backfilled across epochs missed
/// while down) and [`ConfigScoreMaterialiser`] for the current-state config-score snapshot (filed
/// only under the epoch in progress, never backfilled). When submission is on, a
/// [`PerformanceSubmitter`] sends what they produced for the epoch in progress as the pass's last
/// step.
///
/// Each tick reads the contract's interval once and hands that reading to every step, so they always
/// agree on which epoch is in progress. Epoch identity and timing therefore always come from a
/// reading the contract has just given, never from local arithmetic over an older one: a boundary
/// that disagrees with the chain would file figures under the wrong epoch, which is unrecoverable
/// once published.
pub(crate) struct Materialiser<C, S> {
    client: C,

    /// `None` while five-hop liveness is off.
    five_hop_liveness: Option<FiveHopLivenessMaterialiser>,

    aggregates: AggregateMaterialiser,

    config_scores: ConfigScoreMaterialiser<C>,

    /// `None` while submission is off.
    submitter: Option<PerformanceSubmitter<S>>,

    /// What the passes did, for the telemetry pass. This is its only writer.
    status: MaterialiserStatusState,

    shutdown_token: ShutdownToken,
}

impl<C, S> Materialiser<C, S>
where
    C: MixnetQueryClient + Sync,
    S: PerformanceQueryClient + PerformanceSigningClient + Sync,
{
    /// Builds the materialiser and its members from one config bundle, handing each part of the
    /// bundle to the member that needs it.
    ///
    /// `config_score_client` is a separate handle from `client`: the materialiser reads the interval
    /// through its own and the config-score member reads the contract's scoring params and version
    /// history through its own.
    pub(crate) fn new(
        config: MaterialiserConfig,
        storage: NetworkMonitorStorage,
        client: C,
        config_score_client: C,
        submitter: Option<PerformanceSubmitter<S>>,
        shutdown_token: ShutdownToken,
    ) -> Self {
        // the one place the scoring strategy is chosen
        let five_hop_liveness = config.five_hop_liveness.map(|five_hop_liveness| {
            FiveHopLivenessMaterialiser::new(
                five_hop_liveness,
                Box::new(FailSequenceRule),
                storage.clone(),
            )
        });
        let aggregates =
            AggregateMaterialiser::new(config.windows, config.testrun_retention, storage.clone());
        let config_scores = ConfigScoreMaterialiser::new(
            config.minimum_balance,
            config.chain_interactions_penalty,
            config_score_client,
            storage,
        );

        Materialiser {
            client,
            five_hop_liveness,
            aggregates,
            config_scores,
            submitter,
            status: MaterialiserStatusState::default(),
            shutdown_token,
        }
    }

    /// A handle on what the passes did, for the telemetry pass to read.
    pub(crate) fn status(&self) -> MaterialiserStatusState {
        self.status.clone()
    }

    /// Runs until the shutdown token is cancelled, materialising each epoch as it begins.
    ///
    /// A tick that cannot read the interval does nothing and waits the floor: no step can act
    /// without it, and an epoch missed this way is a backfill candidate rather than a loss. A pass
    /// that fails is retried after the floor as well, until one completes: every step is safe to
    /// repeat.
    pub(crate) async fn run(self) {
        loop {
            // read before waiting rather than after, so that whatever a restart missed is recovered
            // now instead of an epoch from now
            let delay = match self.client.get_current_interval_details().await {
                Ok(details) => {
                    let interval = details.interval;
                    let result = self.materialise_and_submit(&interval).await;
                    if let Err(err) = &result {
                        error!("{err:#}");
                    }
                    delay_after(result.is_ok(), &interval)
                }
                Err(err) => {
                    warn!("could not read the mixnet interval, skipping this pass: {err}");
                    MIN_CHECK_INTERVAL
                }
            };

            tokio::select! {
                biased;
                _ = self.shutdown_token.cancelled() => break,
                _ = sleep(delay) => {}
            }
        }

        info!("materialisation stopped");
    }

    /// Runs every step against one interval reading, stopping at the first that fails, and records
    /// a pass that materialised once its submission was attempted, whatever the result.
    async fn materialise_and_submit(&self, interval: &Interval) -> anyhow::Result<()> {
        self.materialise(interval).await?;
        let submitted = self.maybe_submit(interval).await;

        // after the attempt, or the submission check flickers at the start of every epoch that
        // follows a lost one
        self.status.record_pass(interval).await;
        submitted
    }

    /// Materialises every pending epoch, then the config scores of the epoch in progress.
    async fn materialise(&self, interval: &Interval) -> anyhow::Result<()> {
        for mixnet_epoch in self.aggregates.pending_epochs(interval).await? {
            // the epoch has begun, so its start follows from the reading and cannot move
            let epoch_start = interval.epoch_start(mixnet_epoch);
            if let Some(five_hop_liveness) = &self.five_hop_liveness {
                let sessions = five_hop_liveness
                    .materialise(mixnet_epoch, epoch_start)
                    .await
                    .context("failed to materialise five-hop liveness")?;
                if let Some(sessions) = sessions {
                    self.status.record_five_hop_sessions(sessions).await;
                }
            }

            // last: its insert is what marks the epoch materialised
            self.aggregates
                .materialise(mixnet_epoch, epoch_start)
                .await
                .context("failed to materialise aggregates")?;
        }

        // config score is filed only under the epoch in progress and never backfilled
        self.config_scores
            .materialise(interval)
            .await
            .context("failed to materialise config scores")
    }

    /// Submits the epoch in progress while submission is on, and records it once fully sent.
    ///
    /// An epoch in transition is skipped without failing, since the contract would reject it anyway.
    async fn maybe_submit(&self, interval: &Interval) -> anyhow::Result<()> {
        let Some(submitter) = &self.submitter else {
            return Ok(());
        };

        let mixnet_epoch = interval.current_epoch_absolute_id();
        let epoch_status = self
            .client
            .get_current_epoch_status()
            .await
            .context("failed to read the mixnet epoch status")?;
        if !epoch_status.is_in_progress() {
            info!(
                mixnet_epoch,
                "the epoch's transition has begun, skipping its submission"
            );
            return Ok(());
        }

        let coverage = submitter.submit(mixnet_epoch).await.with_context(|| {
            format!("failed to submit epoch {mixnet_epoch} to the performance contract")
        })?;
        self.status
            .record_complete_submission(mixnet_epoch, coverage)
            .await;
        Ok(())
    }
}

/// How long to wait after a pass: the floor after a failure, so the epoch in progress is retried
/// while the contract still accepts it, else until that epoch is due to end.
fn delay_after(succeeded: bool, interval: &Interval) -> Duration {
    if succeeded {
        until_epoch_end(interval)
    } else {
        MIN_CHECK_INTERVAL
    }
}

/// How long to wait before looking again: until the epoch in progress is due to end, or the floor
/// when that is already past.
///
/// Due rather than guaranteed: an epoch is advanced by a transaction, so the chain can be late, and
/// the next tick has to cope with the epoch still being current.
fn until_epoch_end(interval: &Interval) -> Duration {
    let remaining = interval.current_epoch_end() - OffsetDateTime::now_utc();
    Duration::try_from(remaining)
        .unwrap_or(Duration::ZERO)
        .max(MIN_CHECK_INTERVAL)
}

#[cfg(test)]
mod tests {
    use super::aggregate::tests::{
        EPOCH_LENGTH, NODE, RETENTION, WINDOW, chain_at, now, storage_with_node, store_run,
        stored_scores,
    };
    use super::*;
    use crate::storage::models::{FIXTURE_EPOCH, config_score};
    use crate::submission::tests::{FakeContract, submitter_over};
    use async_trait::async_trait;
    use cosmwasm_std::Addr;
    use nym_validator_client::nyxd::error::NyxdError;
    use nym_validator_client::nyxd::nym_mixnet_contract_common::{
        EpochStatus, QueryMsg as MixnetQueryMsg,
    };
    use serde::Deserialize;

    /// A mixnet contract whose epoch is in progress but whose every other query fails: the config
    /// step cannot read its params, while nothing about the epoch would stop a submission.
    struct ConfigUnreadableMixnet;

    #[async_trait]
    impl MixnetQueryClient for ConfigUnreadableMixnet {
        async fn query_mixnet_contract<T>(&self, query: MixnetQueryMsg) -> Result<T, NyxdError>
        where
            for<'a> T: Deserialize<'a>,
        {
            let MixnetQueryMsg::GetEpochStatus {} = query else {
                return Err(NyxdError::unavailable_contract_address("mixnet contract"));
            };

            // the trait is generic over the response, so it goes through its wire form
            let status = EpochStatus::new(Addr::unchecked("validator"));
            Ok(cosmwasm_std::from_json(cosmwasm_std::to_json_vec(&status).unwrap()).unwrap())
        }
    }

    /// A materialiser over `storage` whose config step always fails, submitting to `contract`.
    fn config_failing_materialiser(
        storage: NetworkMonitorStorage,
        contract: &FakeContract,
        five_hop_liveness: Option<FiveHopLivenessMaterialiserConfig>,
    ) -> Materialiser<ConfigUnreadableMixnet, FakeContract> {
        let submitter = submitter_over(contract, storage.clone());

        Materialiser::new(
            MaterialiserConfig {
                windows: AggregationWindows {
                    stress: WINDOW,
                    liveness: WINDOW,
                },
                testrun_retention: RETENTION,
                minimum_balance: Coin::new(1_000_000u128, "unym"),
                chain_interactions_penalty: 0.2,
                five_hop_liveness,
            },
            storage,
            ConfigUnreadableMixnet,
            ConfigUnreadableMixnet,
            Some(submitter),
            ShutdownToken::new(),
        )
    }

    // waiting for the epoch's end would lose its submission, since the contract only accepts the
    // epoch in progress
    #[test]
    fn a_failed_pass_is_retried_after_the_floor_however_far_the_epochs_end() {
        let epoch_ending_in_an_hour = chain_at(now(), 0);

        assert_eq!(
            delay_after(false, &epoch_ending_in_an_hour),
            MIN_CHECK_INTERVAL
        );
    }

    #[test]
    fn a_completed_pass_waits_until_the_epoch_is_due_to_end() {
        let epoch_ending_in_an_hour = chain_at(now(), 0);

        // an hour, less however long the test took to get here
        let delay = delay_after(true, &epoch_ending_in_an_hour);
        assert!(
            delay > EPOCH_LENGTH - MIN_CHECK_INTERVAL && delay <= EPOCH_LENGTH,
            "expected the time to the epoch's end, got {delay:?}"
        );
    }

    // a retry repeats every step, so the aggregates step must leave what the failed pass stored as
    // it was rather than recompute it
    #[tokio::test]
    async fn a_pass_whose_config_step_fails_reports_failure_and_its_retry_leaves_the_aggregates_alone()
     {
        let storage = storage_with_node().await;
        let now = now();
        let materialiser =
            config_failing_materialiser(storage.clone(), &FakeContract::default(), None);

        // epoch 1 began an hour ago, so its window [now - 3h, now - 1h) holds a run 90 minutes back
        let tested_at = now - EPOCH_LENGTH - EPOCH_LENGTH / 2;
        let interval = chain_at(now - EPOCH_LENGTH * 2, 1);
        store_run(&storage, tested_at, 10).await;

        assert!(
            materialiser
                .materialise_and_submit(&interval)
                .await
                .is_err(),
            "a pass whose config step failed reported success"
        );
        assert_eq!(stored_scores(&storage, 1).await, vec![1.0]);

        // a late run in the same window would make a recomputed figure 0.5
        store_run(&storage, tested_at, 0).await;

        assert!(
            materialiser
                .materialise_and_submit(&interval)
                .await
                .is_err()
        );
        assert_eq!(
            stored_scores(&storage, 1).await,
            vec![1.0],
            "the retry recomputed an epoch the failed pass had already stored"
        );
    }

    // a submission built from part of an epoch's figures would be filed as the whole of it. the
    // epoch is in progress, a config score is stored and the cursor would take a batch, so only the
    // failed step stands between the pass and a submission. nor is the pass recorded, or the
    // materialisation check would pass while every pass fails
    #[tokio::test]
    async fn a_pass_whose_config_step_fails_submits_and_records_nothing() {
        let storage = storage_with_node().await;
        let now = now();
        let contract = FakeContract::with_cursor(FIXTURE_EPOCH - 1, 0);
        let materialiser = config_failing_materialiser(storage.clone(), &contract, None);

        // the epoch began an hour ago, its window holds a run, and an earlier pass in it had already
        // scored the node's config
        let interval = chain_at(now - EPOCH_LENGTH * (FIXTURE_EPOCH + 1), FIXTURE_EPOCH);
        store_run(&storage, now - EPOCH_LENGTH - EPOCH_LENGTH / 2, 10).await;
        storage
            .batch_insert_mixnet_epoch_config_scores(&[config_score(NODE, 1.0)])
            .await
            .unwrap();

        assert!(
            materialiser
                .materialise_and_submit(&interval)
                .await
                .is_err()
        );
        assert!(
            contract.batches().is_empty(),
            "a pass whose config step failed still submitted"
        );
        assert!(
            materialiser.status().latest().await.last_pass.is_none(),
            "a pass whose config step failed was recorded as completed"
        );
    }

    // the counts live in memory, so a restart inside an epoch already materialised has none to show
    // until the next epoch is scored. the config step failing afterwards does not matter, since the
    // counts are recorded as the five-hop step returns them
    #[tokio::test]
    async fn five_hop_sessions_are_recorded_only_as_an_epoch_is_scored() {
        let storage = storage_with_node().await;
        let now = now();
        let contract = FakeContract::default();
        let five_hop_liveness = Some(FiveHopLivenessMaterialiserConfig {
            decay_per_epoch: 0.1,
        });

        // epoch 1 began an hour ago and its window holds a run, so its pass files its aggregates
        let first_epoch_start = now - EPOCH_LENGTH * 2;
        let interval = chain_at(first_epoch_start, 1);
        store_run(&storage, now - EPOCH_LENGTH - EPOCH_LENGTH / 2, 10).await;

        let before_restart =
            config_failing_materialiser(storage.clone(), &contract, five_hop_liveness);
        assert!(
            before_restart
                .materialise_and_submit(&interval)
                .await
                .is_err()
        );
        assert!(
            before_restart
                .status()
                .latest()
                .await
                .five_hop_sessions
                .is_some()
        );

        let after_restart =
            config_failing_materialiser(storage.clone(), &contract, five_hop_liveness);
        assert!(
            after_restart
                .materialise_and_submit(&interval)
                .await
                .is_err()
        );
        assert!(
            after_restart
                .status()
                .latest()
                .await
                .five_hop_sessions
                .is_none(),
            "a restart inside a materialised epoch showed five-hop counts"
        );

        assert!(
            after_restart
                .materialise_and_submit(&chain_at(first_epoch_start, 2))
                .await
                .is_err()
        );
        assert!(
            after_restart
                .status()
                .latest()
                .await
                .five_hop_sessions
                .is_some(),
            "the next epoch's scoring recorded no counts"
        );
    }
}
