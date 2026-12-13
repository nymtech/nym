// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

//! Read-only HTTP endpoints serving the materialised per-epoch figures: the probe aggregates and the
//! config score. The runs behind the aggregates are served per node and kind by the results
//! endpoints. Every route here is protected by the shared
//! `metrics_and_results` bearer token applied one level up in [`crate::http::api::v1::routes`], the
//! same as the results endpoints.

use crate::http::api::v1::error::ApiError;
use crate::http::state::AppState;
use axum::extract::{Path, State};
use axum::routing::get;
use axum::{Json, Router};
use nym_network_monitor_orchestrator_requests::models::NodeEpochAggregates;
use nym_network_monitor_orchestrator_requests::routes;
use nym_validator_client::client::NodeId;

// r[impl nmv3.epoch.served]
// r[impl nmv3.score.served]
/// Every node's figures for one mixnet epoch, one record per node.
///
/// Not paginated: the population is around a thousand nodes and each record is small. A node with
/// neither a config score nor an aggregate for the epoch is simply absent, since each is only ever
/// written where it could be computed.
#[utoipa::path(
    operation_id = "v1_aggregates_epoch",
    tag = "Network Monitor Aggregates",
    get,
    params(("mixnet_epoch" = u32, Path, description = "Absolute mixnet epoch id")),
    path = "/epoch/{mixnet_epoch}",
    context_path = "/v1/aggregates",
    security(("metrics_and_results_token" = [])),
    responses(
        (status = 200, content(
            (Vec<NodeEpochAggregates> = "application/json"),
        )),
        (status = 500, description = "failed to read aggregates from storage"),
    )
)]
async fn get_epoch_aggregates(
    Path(mixnet_epoch): Path<u32>,
    State(state): State<AppState>,
) -> Result<Json<Vec<NodeEpochAggregates>>, ApiError> {
    state.get_epoch_aggregates(mixnet_epoch).await.map(Json)
}

/// One node's figures for one mixnet epoch: a config score, a liveness and a stress entry, and the
/// five-hop liveness measured for the epoch.
///
/// An entry with no value is absent from the record rather than reported as zero. A node with
/// nothing at all returns a record with every entry absent rather than a 404: the per-epoch tables
/// hold no row for a node nothing was computed for, so they cannot tell "not computed" from "no
/// such node", and the emptiness is the honest answer.
#[utoipa::path(
    operation_id = "v1_aggregates_nym_node_epoch",
    tag = "Network Monitor Aggregates",
    get,
    params(
        ("node_id" = u32, Path, description = "Mixnet-contract node id"),
        ("mixnet_epoch" = u32, Path, description = "Absolute mixnet epoch id"),
    ),
    path = "/nym-node/{node_id}/epoch/{mixnet_epoch}",
    context_path = "/v1/aggregates",
    security(("metrics_and_results_token" = [])),
    responses(
        (status = 200, content(
            (NodeEpochAggregates = "application/json"),
        )),
        (status = 500, description = "failed to read aggregates from storage"),
    )
)]
async fn get_node_epoch_aggregates(
    Path((node_id, mixnet_epoch)): Path<(NodeId, u32)>,
    State(state): State<AppState>,
) -> Result<Json<NodeEpochAggregates>, ApiError> {
    state
        .get_node_epoch_aggregates(mixnet_epoch, node_id)
        .await
        .map(Json)
}

/// Builds the router for the `/v1/aggregates` sub-tree. The caller nests this under
/// [`routes::v1::AGGREGATES`] and attaches the shared metrics-and-results bearer-auth layer at the
/// parent level.
pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route(routes::v1::aggregates::EPOCH, get(get_epoch_aggregates))
        .route(
            routes::v1::aggregates::NYM_NODE_EPOCH,
            get(get_node_epoch_aggregates),
        )
}
