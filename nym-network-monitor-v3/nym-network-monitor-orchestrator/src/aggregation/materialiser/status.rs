// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

use crate::submission::plan::Coverage;
use nym_validator_client::nyxd::nym_mixnet_contract_common::{EpochId, Interval};
use std::sync::Arc;
use std::time::Duration;
use time::OffsetDateTime;
use tokio::sync::RwLock;

/// Epoch lengths since the last completed pass within which materialisation passes: one for the
/// pass due as an epoch begins, one for that epoch's retries.
const MATERIALISATION_LIMIT_EPOCH_LENGTHS: u32 = 2;

/// Epochs the newest fully sent epoch may trail the last materialised one, since the epoch in
/// progress is retried until it ends.
const SUBMISSION_LIMIT_EPOCHS_BEHIND: u32 = 1;

/// What the materialiser's passes did, shared with the telemetry pass. The materialiser is its only
/// writer.
#[derive(Clone, Default)]
pub(crate) struct MaterialiserStatusState {
    inner: Arc<RwLock<MaterialiserStatus>>,
}

impl MaterialiserStatusState {
    /// Records a pass that materialised the epoch in progress, once its submission was attempted.
    pub(crate) async fn record_pass(&self, interval: &Interval) {
        let pass = CompletedPass {
            mixnet_epoch: interval.current_epoch_absolute_id(),
            epoch_length: interval.epoch_length(),
            completed_at: OffsetDateTime::now_utc(),
        };
        self.inner.write().await.last_pass = Some(pass);
    }

    /// Records an epoch with nothing left to send, with the coverage it was sent under.
    pub(crate) async fn record_complete_submission(
        &self,
        mixnet_epoch: EpochId,
        coverage: Coverage,
    ) {
        self.inner.write().await.last_complete_submission = Some(CompleteSubmission {
            mixnet_epoch,
            coverage,
        });
    }

    /// Records the sessions kept and discarded at the latest scoring.
    pub(crate) async fn record_five_hop_sessions(&self, sessions: FiveHopSessionCounts) {
        self.inner.write().await.five_hop_sessions = Some(sessions);
    }

    /// A copy of everything recorded so far.
    pub(crate) async fn latest(&self) -> MaterialiserStatus {
        *self.inner.read().await
    }
}

/// What the materialiser recorded since the process started.
#[derive(Debug, Copy, Clone, Default)]
pub(crate) struct MaterialiserStatus {
    /// `None` until a pass completes.
    pub(crate) last_pass: Option<CompletedPass>,

    /// `None` while submission is off or until an epoch is fully sent.
    pub(crate) last_complete_submission: Option<CompleteSubmission>,

    /// `None` while five-hop liveness is off or until an epoch is scored.
    pub(crate) five_hop_sessions: Option<FiveHopSessionCounts>,
}

impl MaterialiserStatus {
    /// Whether a pass completed within two epoch lengths, each the length that pass read.
    pub(crate) fn materialisation_passed(&self, now: OffsetDateTime) -> bool {
        self.last_pass.is_some_and(|pass| {
            now <= pass.completed_at + pass.epoch_length * MATERIALISATION_LIMIT_EPOCH_LENGTHS
        })
    }

    /// Whether the newest fully sent epoch is the last materialised one or the one before.
    pub(crate) fn submission_passed(&self) -> bool {
        match (self.last_complete_submission, self.last_pass) {
            (Some(sent), Some(pass)) => {
                sent.mixnet_epoch + SUBMISSION_LIMIT_EPOCHS_BEHIND >= pass.mixnet_epoch
            }
            // sent in the first pass, read before that pass is recorded
            (Some(_), None) => true,
            (None, _) => false,
        }
    }

    /// Whether the epoch scored last kept a session, passing until one is scored.
    pub(crate) fn five_hop_sessions_passed(&self) -> bool {
        self.five_hop_sessions
            .is_none_or(|sessions| sessions.kept > 0)
    }
}

/// The last materialisation pass that completed.
#[derive(Debug, Copy, Clone)]
pub(crate) struct CompletedPass {
    /// The epoch in progress, which the pass filed.
    pub(crate) mixnet_epoch: EpochId,

    /// The epoch length the pass read.
    pub(crate) epoch_length: Duration,

    pub(crate) completed_at: OffsetDateTime,
}

/// The newest epoch fully sent to the performance contract.
#[derive(Debug, Copy, Clone)]
pub(crate) struct CompleteSubmission {
    pub(crate) mixnet_epoch: EpochId,

    /// Says which kinds the coverage guard omitted from the epoch.
    pub(crate) coverage: Coverage,
}

/// The five-hop mixnet sessions of the epoch scored.
#[derive(Debug, Copy, Clone)]
pub(crate) struct FiveHopSessionCounts {
    pub(crate) kept: usize,

    pub(crate) discarded: usize,
}
