// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

use crate::http::state::AppState;
use axum::Router;
use axum::response::Redirect;
use axum::routing::{MethodRouter, get};
use nym_http_api_common::middleware::bearer_auth::AuthLayer;
use nym_http_api_common::middleware::logging::log_request_debug;
use nym_network_monitor_orchestrator_requests::routes;
use nym_task::ShutdownToken;
use std::net::SocketAddr;
use std::sync::Arc;
use tracing::{error, info};
use zeroize::Zeroizing;

pub(crate) mod api_docs;
pub(crate) mod v1;

/// Returns a handler that issues a 303 redirect to the Swagger UI.
fn swagger_redirect<S: Clone + Send + Sync + 'static>() -> MethodRouter<S> {
    // redirects with 303 status code
    get(|| async { Redirect::to(routes::SWAGGER) })
}

// r[impl nmv3.http-surfaces]
/// Assembles the full orchestrator HTTP router with Swagger UI, v1 API routes,
/// bearer-auth middleware, and request logging.
pub(crate) fn build_router(
    state: AppState,
    agents_auth_token: Arc<Zeroizing<String>>,
    metrics_and_results_auth_token: Arc<Zeroizing<String>>,
) -> Router {
    let agents_auth = AuthLayer::new(agents_auth_token);
    let metrics_and_results_auth = AuthLayer::new(metrics_and_results_auth_token);

    Router::new()
        .route(routes::ROOT, swagger_redirect())
        .merge(api_docs::route())
        .nest(
            routes::V1,
            v1::routes(agents_auth, metrics_and_results_auth),
        )
        .layer(axum::middleware::from_fn(log_request_debug))
        .with_state(state)
}

/// Binds to `bind_address` and serves the given router until the shutdown token is cancelled.
/// The listener is created with `into_make_service_with_connect_info` so handlers can
/// extract the peer [`SocketAddr`].
pub(crate) async fn run_http_server(
    router: Router,
    bind_address: SocketAddr,
    shutdown_token: ShutdownToken,
) -> anyhow::Result<()> {
    let listener = tokio::net::TcpListener::bind(bind_address)
        .await
        .inspect_err(|err| error!("couldn't bind to address {bind_address}: {err}"))?;

    info!("starting http api server on {bind_address}");

    axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move { shutdown_token.cancelled().await })
    .await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::state::agents::KnownAgents;
    use crate::orchestrator::config::test_config;
    use crate::signing_client::SigningClient;
    use crate::storage::NetworkMonitorStorage;
    use axum::body::Body;
    use axum::http::{Request, StatusCode, header};
    use tower::ServiceExt;

    const AGENTS: &str = "agents-token";
    const OPERATOR: &str = "operator-token";

    async fn router() -> Router {
        let config = test_config(true);
        let mnemonic = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about"
            .parse()
            .unwrap();
        let client = SigningClient::new(
            config.try_build_validator_client_config().unwrap(),
            mnemonic,
        )
        .unwrap();
        let state = AppState::new(
            &config,
            KnownAgents::default(),
            NetworkMonitorStorage::in_memory().await,
            client,
        );
        build_router(
            state,
            Arc::new(Zeroizing::new(AGENTS.to_string())),
            Arc::new(Zeroizing::new(OPERATOR.to_string())),
        )
    }

    async fn status(method: &str, uri: &str, token: Option<&str>) -> StatusCode {
        let mut request = Request::builder().method(method).uri(uri);
        if let Some(token) = token {
            request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        router()
            .await
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap()
            .status()
    }

    // Each surface takes only its own token. A request past the auth layer may still fail (these
    // carry no body), but never with 401. The agent surface needs nothing beyond the bearer token:
    // no request signature.
    // r[verify nmv3.http-surfaces]
    // r[verify nmv3.agent-auth]
    #[tokio::test]
    async fn each_surface_accepts_only_its_own_token() {
        let agent = "/v1/agent/request-work-assignment";
        let operator = "/v1/results/testruns-in-progress";

        assert_eq!(status("POST", agent, None).await, StatusCode::UNAUTHORIZED);
        assert_eq!(
            status("POST", agent, Some(OPERATOR)).await,
            StatusCode::UNAUTHORIZED
        );
        assert_ne!(
            status("POST", agent, Some(AGENTS)).await,
            StatusCode::UNAUTHORIZED
        );

        assert_eq!(
            status("GET", operator, None).await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            status("GET", operator, Some(AGENTS)).await,
            StatusCode::UNAUTHORIZED
        );
        assert_ne!(
            status("GET", operator, Some(OPERATOR)).await,
            StatusCode::UNAUTHORIZED
        );
    }
}
