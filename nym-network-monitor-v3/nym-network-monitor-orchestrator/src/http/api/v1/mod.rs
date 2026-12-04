// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

use crate::http::state::AppState;
use axum::Router;
use nym_http_api_common::middleware::bearer_auth::AuthLayer;
use nym_network_monitor_orchestrator_requests::routes;

pub(crate) mod agent;
pub(crate) mod aggregates;
pub(crate) mod error;
pub(crate) mod metrics;
pub(crate) mod public;
pub(crate) mod results;

/// Assembles the v1 API router: the public routes without a token, and the agent, metrics, and
/// results with aggregates sub-routers each behind its own bearer-auth layer.
pub(crate) fn routes(
    agents_auth: AuthLayer,
    metrics_auth: AuthLayer,
    results_auth: AuthLayer,
) -> Router<AppState> {
    Router::new()
        .merge(public::routes())
        .nest(routes::v1::AGENT, agent::routes(agents_auth))
        .nest(
            routes::v1::METRICS,
            metrics::routes().route_layer(metrics_auth),
        )
        .merge(
            Router::new()
                .nest(routes::v1::RESULTS, results::routes())
                .nest(routes::v1::AGGREGATES, aggregates::routes())
                .route_layer(results_auth),
        )
}
