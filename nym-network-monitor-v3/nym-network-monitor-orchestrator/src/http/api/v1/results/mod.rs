// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

//! Read-only HTTP endpoints that expose the orchestrator's local database:
//! the set of nym-nodes it is tracking, the test runs it has recorded, the
//! runs currently in flight, and an epoch's five-hop mixnet sessions.
//!
//! All handlers are thin wrappers that extract path/query parameters and
//! delegate the actual work to [`AppState`]; conversion from storage rows to
//! the public response shapes lives in [`crate::storage::models`]. Every
//! route in this module is protected by the shared `metrics_and_results`
//! bearer token applied one level up in [`crate::http::api::v1::routes`].

use crate::http::api::v1::error::ApiError;
use crate::http::state::AppState;
use axum::extract::{Path, Query, State};
use axum::routing::get;
use axum::{Json, Router};
use nym_network_monitor_orchestrator_requests::models::{
    FiveHopMixnetSessionData, NymNodeData, NymNodeWithTestRuns, PagedResult, Pagination, TestKind,
    TestRunData, TestRunInProgressData,
};
use nym_network_monitor_orchestrator_requests::routes;
use nym_validator_client::client::NodeId;

/// Fetches a single completed test run by its kind and its id within that kind,
/// since each kind numbers its runs independently.
/// Returns `404` with [`ApiError::TestRunNotFound`] if no such row exists - for
/// example because the run has already been evicted by the stale-result sweeper.
#[utoipa::path(
    operation_id = "v1_results_testrun_by_id",
    tag = "Network Monitor Results",
    get,
    params(
        ("kind" = TestKind, Path, description = "Test kind the run belongs to"),
        ("id" = i64, Path, description = "Database-assigned test-run id, unique within its kind"),
    ),
    path = "/testrun/{kind}/{id}",
    context_path = "/v1/results",
    security(("metrics_and_results_token" = []), ("audit_token" = [])),
    responses(
        (status = 200, content(
            (TestRunData = "application/json"),
        )),
        (status = 404, description = "no test run of the requested kind found with the requested id"),
        (status = 500, description = "failed to read the test run from storage"),
    )
)]
async fn get_testrun_by_id(
    Path((kind, id)): Path<(TestKind, i64)>,
    State(state): State<AppState>,
) -> Result<Json<TestRunData>, ApiError> {
    state
        .get_testrun_by_id(kind.into(), id)
        .await?
        .map(Json)
        .ok_or(ApiError::TestRunNotFound)
}

/// Fetches a single node along with its most recent completed run of each kind.
///
/// Each `latest_*` field is `None` if that kind has never tested the node or if
/// its most recent run has been evicted. Returns `404` with
/// [`ApiError::NymNodeNotFound`] if the orchestrator has never observed a bond
/// for this `node_id`.
#[utoipa::path(
    operation_id = "v1_results_nym_node_by_node_id",
    tag = "Network Monitor Results",
    get,
    params(("node_id" = u32, Path, description = "Mixnet-contract node id")),
    path = "/nym-node/{node_id}",
    context_path = "/v1/results",
    security(("metrics_and_results_token" = []), ("audit_token" = [])),
    responses(
        (status = 200, content(
            (NymNodeWithTestRuns = "application/json"),
        )),
        (status = 404, description = "no nym-node found with the requested node id"),
        (status = 500, description = "failed to read the node from storage, or a stored field could not be decoded"),
    )
)]
async fn get_nym_node_by_id(
    Path(node_id): Path<NodeId>,
    State(state): State<AppState>,
) -> Result<Json<NymNodeWithTestRuns>, ApiError> {
    state
        .get_nym_node_by_id(node_id)
        .await?
        .map(Json)
        .ok_or(ApiError::NymNodeNotFound)
}

/// Paginated list of test runs currently dispatched to agents and awaiting results.
///
/// Ordered oldest-started first, so stale or hung runs surface at the top. Each
/// entry carries the kind it was dispatched for and the lease that frees
/// its node again, so a row whose `expires_at` has passed is one the next eviction
/// sweep will reap rather than one still being worked on. The table holds one row
/// per node under test, which is a wave's worth per agent for a kind that assigns
/// in waves rather than a single entry. See [`Pagination`] for the page-size /
/// page-number contract and default caps.
#[utoipa::path(
    operation_id = "v1_results_testruns_in_progress",
    tag = "Network Monitor Results",
    get,
    params(Pagination),
    path = "/testruns-in-progress",
    context_path = "/v1/results",
    security(("metrics_and_results_token" = []), ("audit_token" = [])),
    responses(
        (status = 200, content(
            (PagedResult<TestRunInProgressData> = "application/json"),
        )),
        (status = 500, description = "failed to read in-progress test runs from storage"),
    )
)]
async fn get_testruns_in_progress(
    Query(pagination): Query<Pagination>,
    State(state): State<AppState>,
) -> Result<Json<PagedResult<TestRunInProgressData>>, ApiError> {
    state
        .get_testruns_in_progress_paginated(pagination)
        .await
        .map(Json)
}

/// Paginated list of the completed runs of one kind, newest first.
///
/// See [`Pagination`] for the page-size/page-number contract and default caps.
/// `total` reflects the kind's row count at the moment the page was read; it is
/// fetched in the same transaction as the page itself to guarantee consistency.
#[utoipa::path(
    operation_id = "v1_results_testruns",
    tag = "Network Monitor Results",
    get,
    params(
        ("kind" = TestKind, Path, description = "Test kind whose runs to list"),
        Pagination,
    ),
    path = "/testruns/{kind}",
    context_path = "/v1/results",
    security(("metrics_and_results_token" = []), ("audit_token" = [])),
    responses(
        (status = 200, content(
            (PagedResult<TestRunData> = "application/json"),
        )),
        (status = 500, description = "failed to read test runs from storage"),
    )
)]
async fn get_testruns(
    Path(kind): Path<TestKind>,
    Query(pagination): Query<Pagination>,
    State(state): State<AppState>,
) -> Result<Json<PagedResult<TestRunData>>, ApiError> {
    state
        .get_testruns_paginated(kind.into(), pagination)
        .await
        .map(Json)
}

/// Paginated list of every node the orchestrator has ever observed as bonded,
/// ordered by `node_id` ascending.
///
/// A node's bond is never removed, so a node that has unbonded remains visible
/// with its last-known `last_seen_bonded` timestamp, but without a description.
#[utoipa::path(
    operation_id = "v1_results_nym_nodes",
    tag = "Network Monitor Results",
    get,
    params(Pagination),
    path = "/nym-nodes",
    context_path = "/v1/results",
    security(("metrics_and_results_token" = []), ("audit_token" = [])),
    responses(
        (status = 200, content(
            (PagedResult<NymNodeData> = "application/json"),
        )),
        (status = 500, description = "failed to read nodes from storage, or a stored field could not be decoded"),
    )
)]
async fn get_nym_nodes(
    Query(pagination): Query<Pagination>,
    State(state): State<AppState>,
) -> Result<Json<PagedResult<NymNodeData>>, ApiError> {
    state.get_nym_nodes_paginated(pagination).await.map(Json)
}

/// Paginated history of one kind's test runs for a single node, newest first.
///
/// If `node_id` is unknown or has never been tested by that kind the response
/// is a valid empty page (`items: []`, `total: 0`) - there is no 404 here
/// because the orchestrator can't tell from a zero-row result whether the node
/// simply has no runs yet. Backed by each kind's `(node_id, test_timestamp)`
/// index for efficient per-node lookups.
#[utoipa::path(
    operation_id = "v1_results_nym_node_testruns",
    tag = "Network Monitor Results",
    get,
    params(
        ("node_id" = u32, Path, description = "Mixnet-contract node id"),
        ("kind" = TestKind, Path, description = "Test kind whose runs to list"),
        Pagination,
    ),
    path = "/nym-node/{node_id}/testruns/{kind}",
    context_path = "/v1/results",
    security(("metrics_and_results_token" = []), ("audit_token" = [])),
    responses(
        (status = 200, content(
            (PagedResult<TestRunData> = "application/json"),
        )),
        (status = 500, description = "failed to read test runs from storage"),
    )
)]
async fn get_nym_node_testruns(
    Path((node_id, kind)): Path<(NodeId, TestKind)>,
    Query(pagination): Query<Pagination>,
    State(state): State<AppState>,
) -> Result<Json<PagedResult<TestRunData>>, ApiError> {
    state
        .get_testruns_for_node_paginated(kind.into(), node_id, pagination)
        .await
        .map(Json)
}

/// The five-hop mixnet sessions of one mixnet epoch as test messages, for trying a scoring strategy
/// on real data.
///
/// The epoch is the one the sessions ran in, the one before the epoch their five-hop liveness is
/// filed under. Every stored session naming the epoch, in the order the runs started and a run's
/// sessions by gateway node id. A session that failed is not stored, so it is not listed. Each is
/// kept or discarded by the verdict stored when its run was submitted, and its test messages are in
/// the order sent: the kept ones merged in send order are what the scoring of that epoch was given.
/// Not paginated: an epoch is about two dozen sessions. An epoch with no stored session, evicted
/// ones included, is an empty list.
#[utoipa::path(
    operation_id = "v1_results_five_hop_mixnet_sessions_epoch",
    tag = "Network Monitor Results",
    get,
    params(("mixnet_epoch" = u32, Path, description = "Absolute mixnet epoch id the sessions ran in")),
    path = "/five-hop-mixnet-sessions/epoch/{mixnet_epoch}",
    context_path = "/v1/results",
    security(("metrics_and_results_token" = []), ("audit_token" = [])),
    responses(
        (status = 200, content(
            (Vec<FiveHopMixnetSessionData> = "application/json"),
        )),
        (status = 500, description = "failed to read the five-hop mixnet sessions from storage"),
    )
)]
async fn get_five_hop_mixnet_sessions_of_epoch(
    Path(mixnet_epoch): Path<u32>,
    State(state): State<AppState>,
) -> Result<Json<Vec<FiveHopMixnetSessionData>>, ApiError> {
    state
        .get_five_hop_mixnet_sessions_of_epoch(mixnet_epoch)
        .await
        .map(Json)
}

/// Builds the router for the `/v1/results` sub-tree. The caller is expected to
/// nest this under [`routes::v1::RESULTS`] and to attach the shared
/// metrics-and-results bearer-auth layer at the parent level.
pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route(routes::v1::results::TESTRUN_BY_ID, get(get_testrun_by_id))
        .route(
            routes::v1::results::NYM_NODE_BY_NODE_ID,
            get(get_nym_node_by_id),
        )
        .route(
            routes::v1::results::NYM_NODE_TESTRUNS,
            get(get_nym_node_testruns),
        )
        .route(
            routes::v1::results::TESTRUNS_IN_PROGRESS,
            get(get_testruns_in_progress),
        )
        .route(routes::v1::results::TESTRUNS, get(get_testruns))
        .route(routes::v1::results::NYM_NODES, get(get_nym_nodes))
        .route(
            routes::v1::results::FIVE_HOP_MIXNET_SESSIONS_EPOCH,
            get(get_five_hop_mixnet_sessions_of_epoch),
        )
}
