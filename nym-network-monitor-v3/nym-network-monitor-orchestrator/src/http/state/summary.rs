// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

use nym_network_monitor_orchestrator_requests::models::Summary;
use std::sync::Arc;
use time::OffsetDateTime;
use tokio::sync::RwLock;

/// The latest summary the telemetry pass built, and when the process started, for the public
/// routes.
#[derive(Clone)]
pub(crate) struct SummaryState {
    started_at: OffsetDateTime,

    /// `None` until the first telemetry pass completes.
    inner: Arc<RwLock<Option<Summary>>>,
}

impl SummaryState {
    pub(crate) fn new(started_at: OffsetDateTime) -> Self {
        SummaryState {
            started_at,
            inner: Arc::new(RwLock::new(None)),
        }
    }

    pub(crate) fn started_at(&self) -> OffsetDateTime {
        self.started_at
    }

    /// Replaces the stored summary with a newer pass's.
    pub(crate) async fn store(&self, summary: Summary) {
        *self.inner.write().await = Some(summary);
    }

    /// A copy of the latest summary, `None` until the first telemetry pass completes.
    pub(crate) async fn latest(&self) -> Option<Summary> {
        self.inner.read().await.clone()
    }

    /// Whether the latest summary says the monitor is running behind, as it does until the first
    /// telemetry pass completes.
    pub(crate) async fn running_behind(&self) -> bool {
        self.inner
            .read()
            .await
            .as_ref()
            .is_none_or(|summary| summary.status.running_behind)
    }
}
