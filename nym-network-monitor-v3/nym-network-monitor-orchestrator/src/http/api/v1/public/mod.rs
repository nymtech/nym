// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

use crate::http::state::AppState;
use axum::routing::get;
use axum::{Json, Router};
use nym_bin_common::bin_info_owned;
use nym_bin_common::build_information::BinaryBuildInformationOwned;
use nym_network_monitor_orchestrator_requests::routes;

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

/// The routes served without a token, each answered from memory.
pub(super) fn routes() -> Router<AppState> {
    Router::new().route(routes::v1::BUILD_INFORMATION, get(build_information))
}
