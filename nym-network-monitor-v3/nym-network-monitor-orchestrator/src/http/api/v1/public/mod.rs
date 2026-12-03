// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

use crate::http::state::AppState;
use crate::http::state::summary::SummaryState;
use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use nym_bin_common::bin_info_owned;
use nym_bin_common::build_information::BinaryBuildInformationOwned;
use nym_network_monitor_orchestrator_requests::models::{
    HealthResponse, HealthStatus, SummaryResponse,
};
use nym_network_monitor_orchestrator_requests::routes;
use time::OffsetDateTime;

/// Returns the build information of this orchestrator binary.
#[utoipa::path(
    operation_id = "v1_build_information",
    tag = "Network Monitor Status",
    get,
    path = "/build-information",
    context_path = "/v1",
    responses(
        (status = 200, content(
            (BinaryBuildInformationOwned = "application/json"),
        )),
    )
)]
async fn build_information() -> Json<BinaryBuildInformationOwned> {
    Json(bin_info_owned!())
}

/// Returns whether the orchestrator is up, how long it has run and whether it is running behind.
/// Always 200 while it serves.
#[utoipa::path(
    operation_id = "v1_health",
    tag = "Network Monitor Status",
    get,
    path = "/health",
    context_path = "/v1",
    responses(
        (status = 200, content(
            (HealthResponse = "application/json"),
        )),
    )
)]
async fn health(State(state): State<SummaryState>) -> Json<HealthResponse> {
    Json(HealthResponse {
        status: HealthStatus::Up,
        uptime: (OffsetDateTime::now_utc() - state.started_at())
            .whole_seconds()
            .max(0) as u64,
        running_behind: state.running_behind().await,
    })
}

/// Returns the summary the latest telemetry pass built, absent until the first pass completes.
#[utoipa::path(
    operation_id = "v1_summary",
    tag = "Network Monitor Status",
    get,
    path = "/summary",
    context_path = "/v1",
    responses(
        (status = 200, content(
            (SummaryResponse = "application/json"),
        )),
    )
)]
async fn summary(State(state): State<SummaryState>) -> Json<SummaryResponse> {
    Json(SummaryResponse {
        summary: state.latest().await,
    })
}

/// The routes served without a token, each answered from memory.
pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route(routes::v1::BUILD_INFORMATION, get(build_information))
        .route(routes::v1::HEALTH, get(health))
        .route(routes::v1::SUMMARY, get(summary))
}
