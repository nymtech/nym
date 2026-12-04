// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

use crate::http::state::AppState;
use axum::Router;
use axum::response::Redirect;
use axum::routing::{MethodRouter, get};
use nym_crypto::asymmetric::ed25519;
use nym_http_api_common::middleware::bearer_auth::{AcceptedToken, AuthLayer, VerificationKeys};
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

/// Assembles the full orchestrator HTTP router with Swagger UI, v1 API routes,
/// bearer-auth middleware, and request logging. Results and aggregates also accept an audit token
/// signed by any of `audit_keys` and naming `audit_token_audience`, the orchestrator's identity key.
pub(crate) fn build_router(
    state: AppState,
    agents_auth_token: Arc<Zeroizing<String>>,
    metrics_and_results_auth_token: Arc<Zeroizing<String>>,
    audit_keys: VerificationKeys,
    audit_token_audience: ed25519::PublicKey,
) -> Router {
    let agents_auth = AuthLayer::new(agents_auth_token);
    let metrics_auth = AuthLayer::new(metrics_and_results_auth_token.clone());
    let results_auth = AuthLayer::builder(metrics_and_results_auth_token)
        .or(AcceptedToken::Jwt {
            verification_keys: audit_keys,
            audience: audit_token_audience,
        })
        .build();

    Router::new()
        .route(routes::ROOT, swagger_redirect())
        .merge(api_docs::route())
        .nest(
            routes::V1,
            v1::routes(agents_auth, metrics_auth, results_auth),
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
    use crate::http::state::summary::SummaryState;
    use crate::orchestrator::config::test_config;
    use crate::signing_client::SigningClient;
    use crate::storage::NetworkMonitorStorage;
    use axum::extract::connect_info::MockConnectInfo;
    use axum::http::StatusCode;
    use axum_test::TestServer;
    use nym_crypto::asymmetric::x25519;
    use nym_network_monitor_orchestrator_requests::PROTOCOL_VERSION;
    use nym_network_monitor_orchestrator_requests::models::{
        AgentAnnounceRequest, AgentMixAddresses, HealthResponse, SummaryResponse,
        WorkAssignmentRequest,
    };
    use nym_test_utils::helpers::{dummy_ed25519_keypair, seeded_rng};
    use nym_validator_client::nyxd::bip39;
    use std::time::Duration;
    use time::OffsetDateTime;

    const AGENTS_TOKEN: &str = "agents-token";
    const OPERATOR_TOKEN: &str = "operator-token";
    const AUDIT_KEY_SEED: u64 = 1;
    const IDENTITY_KEY_SEED: u64 = 2;
    const AGENT_KEY_SEED: u64 = 3;

    // the BIP-39 test vector; building the signing client contacts nothing
    const TEST_MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    // no telemetry pass has run in the harness, so this is also the window before the first one
    #[tokio::test]
    async fn without_a_token_only_the_public_routes_answer() {
        let server = test_server(KnownAgents::default()).await;

        server
            .get(&routes::v1::build_information_absolute())
            .await
            .assert_status_ok();

        let health = server.get(&routes::v1::health_absolute()).await;
        health.assert_status_ok();
        assert!(health.json::<HealthResponse>().running_behind);

        let summary = server.get(&routes::v1::summary_absolute()).await;
        summary.assert_status_ok();
        assert!(summary.json::<SummaryResponse>().summary.is_none());

        server
            .get(&routes::v1::results::nym_nodes_absolute())
            .await
            .assert_status_unauthorized();
    }

    #[tokio::test]
    async fn an_audit_token_reads_results_and_aggregates() {
        let server = test_server(KnownAgents::default()).await;
        let token = audit_token();

        server
            .get(&routes::v1::results::nym_nodes_absolute())
            .authorization_bearer(&token)
            .await
            .assert_status_ok();
        server
            .get(&routes::v1::aggregates::epoch_absolute().replace("{mixnet_epoch}", "1"))
            .authorization_bearer(&token)
            .await
            .assert_status_ok();
    }

    #[tokio::test]
    async fn an_audit_token_opens_neither_prometheus_nor_the_agent_routes() {
        let server = test_server(KnownAgents::default()).await;
        let token = audit_token();
        let prometheus = routes::v1::metrics::prometheus_absolute();

        server
            .get(&prometheus)
            .authorization_bearer(&token)
            .await
            .assert_status_unauthorized();
        server
            .post(&routes::v1::agent::request_work_assignment_absolute())
            .authorization_bearer(&token)
            .await
            .assert_status_unauthorized();

        // the route itself answers, so the refusal above is the token's
        server
            .get(&prometheus)
            .authorization_bearer(OPERATOR_TOKEN)
            .await
            .assert_status_ok();
    }

    #[tokio::test]
    async fn an_announcement_of_another_protocol_version_is_refused_and_not_cached() {
        let agents = KnownAgents::default();
        let server = test_server(agents.clone()).await;

        let response = server
            .post(&routes::v1::agent::announce_absolute())
            .authorization_bearer(AGENTS_TOKEN)
            .json(&AgentAnnounceRequest {
                mix_addresses: agent_addresses(),
                x25519_noise_key: agent_noise_key(),
                noise_version: 1,
                ed25519_identity: agent_identity(),
                protocol_version: PROTOCOL_VERSION + 1,
            })
            .await;

        response.assert_status(StatusCode::UPGRADE_REQUIRED);
        let body = response.text();
        assert!(
            body.contains(&format!("version {}", PROTOCOL_VERSION + 1)),
            "{body}"
        );
        assert!(
            body.contains(&format!("speaks {PROTOCOL_VERSION}")),
            "{body}"
        );
        assert!(
            agents
                .resolve_requesting_agent(agent_addresses())
                .await
                .is_none()
        );
    }

    #[tokio::test]
    async fn a_work_request_is_answered_only_at_the_orchestrator_protocol_version() {
        let agents = KnownAgents::default();
        agents
            .try_announce_agent(agent_addresses(), agent_noise_key(), agent_identity())
            .await;
        agents
            .mark_announced(agent_addresses(), agent_noise_key(), agent_identity())
            .await;
        let server = test_server(agents.clone()).await;
        let request_work = routes::v1::agent::request_work_assignment_absolute();

        server
            .post(&request_work)
            .authorization_bearer(AGENTS_TOKEN)
            .json(&work_request(PROTOCOL_VERSION + 1))
            .await
            .assert_status(StatusCode::UPGRADE_REQUIRED);
        assert_eq!(agents.alive_count().await, 0);

        server
            .post(&request_work)
            .authorization_bearer(AGENTS_TOKEN)
            .json(&work_request(PROTOCOL_VERSION))
            .await
            .assert_status_ok();
        assert_eq!(agents.alive_count().await, 1);
    }

    /// The orchestrator's router over an empty database and `agents`, holding one audit key.
    async fn test_server(agents: KnownAgents) -> TestServer {
        let config = test_config(true);
        let client = SigningClient::new(
            config.try_build_validator_client_config().unwrap(),
            bip39::Mnemonic::parse(TEST_MNEMONIC).unwrap(),
        )
        .unwrap();
        let state = AppState::new(
            &config,
            agents,
            NetworkMonitorStorage::in_memory().await,
            client,
            SummaryState::new(OffsetDateTime::now_utc()),
        );

        let router = build_router(
            state,
            Arc::new(Zeroizing::new(AGENTS_TOKEN.to_string())),
            Arc::new(Zeroizing::new(OPERATOR_TOKEN.to_string())),
            VerificationKeys::new(vec![*dummy_ed25519_keypair(AUDIT_KEY_SEED).public_key()]),
            *dummy_ed25519_keypair(IDENTITY_KEY_SEED).public_key(),
        );
        // the agent handlers read the caller's address
        TestServer::new(router.layer(MockConnectInfo(SocketAddr::from(([10, 0, 0, 1], 1789)))))
    }

    /// A token signed by the held audit key for this orchestrator.
    fn audit_token() -> String {
        nym_jwt::issue_token(
            dummy_ed25519_keypair(AUDIT_KEY_SEED).private_key(),
            dummy_ed25519_keypair(IDENTITY_KEY_SEED).public_key(),
            Duration::from_secs(60),
        )
    }

    fn agent_addresses() -> AgentMixAddresses {
        AgentMixAddresses {
            v4: "1.1.1.1:1789".parse().unwrap(),
            v6: "[aaaa::1]:1789".parse().unwrap(),
        }
    }

    fn agent_noise_key() -> x25519::PublicKey {
        x25519::PublicKey::from(&x25519::PrivateKey::new(&mut seeded_rng([7; 32])))
    }

    fn agent_identity() -> ed25519::PublicKey {
        *dummy_ed25519_keypair(AGENT_KEY_SEED).public_key()
    }

    fn work_request(protocol_version: u32) -> WorkAssignmentRequest {
        WorkAssignmentRequest {
            mix_addresses: agent_addresses(),
            x25519_noise_key: agent_noise_key(),
            protocol_version,
        }
    }
}
