// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! Ticket accounting after a failed bandwidth claim: a ticket that may have reached the gateway is never reused.
//! The fake gateway binds an ephemeral loopback port per test, so tests share nothing.

#![allow(clippy::unwrap_used)]
use super::*;
use crate::packet_router::{AcknowledgementReceiver, MixnetMessageReceiver};
use futures::{SinkExt, StreamExt};
use nym_bandwidth_controller::error::BandwidthControllerError;
use nym_bandwidth_controller::mock::MockBandwidthController;
use nym_bandwidth_controller::{
    BandwidthTicketProvider, PreparedCredential, PreparedCredentialMetadata,
};
use nym_gateway_requests::SimpleGatewayRequestsError;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::net::TcpListener;
use url::Url;

/// Hands out the mock credential and counts revert attempts.
struct RecordingTicketProvider {
    inner: MockBandwidthController,
    reverts: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl BandwidthTicketProvider for RecordingTicketProvider {
    async fn get_ecash_ticket(
        &self,
        ticket_type: TicketType,
        gateway_id: ed25519::PublicKey,
        tickets_to_spend: u32,
        spend_time: OffsetDateTime,
    ) -> Result<Option<PreparedCredential>, BandwidthControllerError> {
        self.inner
            .get_ecash_ticket(ticket_type, gateway_id, tickets_to_spend, spend_time)
            .await
    }

    async fn get_upgrade_mode_token(&self) -> Result<Option<String>, BandwidthControllerError> {
        Ok(None)
    }

    async fn attempt_revert_spending(
        &self,
        _: PreparedCredentialMetadata,
    ) -> Result<bool, BandwidthControllerError> {
        self.reverts.fetch_add(1, Ordering::SeqCst);
        Ok(true)
    }

    async fn close(&self) {}
}

/// What the fake gateway does after reading the client's claim.
enum GatewayBehaviour {
    /// Drop the connection without answering: the claim left the client but no verdict came back.
    Vanish,
    /// Answer with the typed replay rejection.
    RejectAsReplay,
}

/// Bind a one-shot websocket gateway on an ephemeral loopback port and return its URL.
async fn spawn_fake_gateway(behaviour: GatewayBehaviour) -> Url {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
        // the encrypted credential claim
        let _claim = ws.next().await;
        match behaviour {
            GatewayBehaviour::Vanish => drop(ws),
            GatewayBehaviour::RejectAsReplay => {
                let response = ServerResponse::TypedError {
                    error: SimpleGatewayRequestsError::TicketReplay,
                };
                ws.send(response.into()).await.unwrap();
            }
        }
    });
    Url::parse(&format!("ws://127.0.0.1:{port}")).unwrap()
}

struct Harness {
    client: GatewayClient,
    reverts: Arc<AtomicUsize>,
    // kept alive so the packet router's channels stay open
    _ack_rx: AcknowledgementReceiver,
    _mix_rx: MixnetMessageReceiver,
}

/// A client in the post-authentication state `claim_bandwidth` requires, without running the handshake.
fn authenticated_client(gateway_url: Url) -> Harness {
    client_with_listeners(GatewayListeners::single(gateway_url))
}

fn client_with_listeners(gateway_listeners: GatewayListeners) -> Harness {
    let mut rng = rand::rng();
    let gateway_identity = *ed25519::KeyPair::new(&mut rng).public_key();
    let local_identity = Arc::new(ed25519::KeyPair::new(&mut rng));
    let shared_key = SharedSymmetricKey::try_from_bytes(&[7u8; 32]).unwrap();
    let (ack_tx, ack_rx) = futures::channel::mpsc::unbounded();
    let (mix_tx, mix_rx) = futures::channel::mpsc::unbounded();
    let shutdown = ShutdownToken::default();
    let reverts = Arc::new(AtomicUsize::new(0));
    let provider = RecordingTicketProvider {
        inner: MockBandwidthController::default(),
        reverts: reverts.clone(),
    };

    let mut cfg = GatewayClientConfig::new_default().with_response_timeout(Duration::from_secs(5));
    cfg.bandwidth.require_tickets = true;

    let mut client = GatewayClient::new(
        cfg,
        GatewayConfig::new(gateway_identity, gateway_listeners),
        local_identity,
        Some(Arc::new(shared_key)),
        PacketRouter::new(ack_tx, mix_tx, shutdown.clone()),
        Box::new(provider),
        ClientStatsSender::new(None, shutdown.clone()),
        #[cfg(unix)]
        None,
        shutdown,
    );
    client.authenticated = true;
    client.negotiated_protocol = Some(GatewayProtocolVersion::CURRENT);

    Harness {
        client,
        reverts,
        _ack_rx: ack_rx,
        _mix_rx: mix_rx,
    }
}

/// No connection was ever established, so the claim cannot have reached a gateway: the ticket goes back.
#[tokio::test]
async fn claim_failing_before_transmission_reverts_the_ticket() {
    let mut h = authenticated_client(Url::parse("ws://127.0.0.1:1").unwrap());
    let err = h.client.claim_bandwidth().await.unwrap_err();
    assert!(matches!(err, GatewayClientError::ConnectionNotEstablished));
    assert_eq!(h.reverts.load(Ordering::SeqCst), 1);
}

/// The gateway read the claim and vanished: it may have recorded the serial, so the ticket stays spent.
#[tokio::test]
async fn claim_failing_after_transmission_keeps_the_ticket_spent() {
    let url = spawn_fake_gateway(GatewayBehaviour::Vanish).await;
    let mut h = authenticated_client(url);
    h.client.establish_connection().await.unwrap();
    let _err = h.client.claim_bandwidth().await.unwrap_err();
    assert_eq!(h.reverts.load(Ordering::SeqCst), 0);
}

/// A replay verdict is a decision about a ticket the gateway has already seen.
#[tokio::test]
async fn replay_rejection_is_typed_and_keeps_the_ticket_spent() {
    let url = spawn_fake_gateway(GatewayBehaviour::RejectAsReplay).await;
    let mut h = authenticated_client(url);
    h.client.establish_connection().await.unwrap();
    let err = h.client.claim_bandwidth().await.unwrap_err();
    assert!(err.is_ticket_replay());
    assert_eq!(h.reverts.load(Ordering::SeqCst), 0);
}

/// A url on which nothing listens: the port was bound once and released.
async fn closed_port_url() -> Url {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    Url::parse(&format!("ws://127.0.0.1:{port}")).unwrap()
}

/// The primary refuses the connection, so the fallback is used.
#[tokio::test]
async fn connection_falls_back_when_the_primary_refuses() {
    let mut h = client_with_listeners(
        GatewayListeners::new(vec![
            closed_port_url().await,
            spawn_fake_gateway(GatewayBehaviour::Vanish).await,
        ])
        .unwrap(),
    );
    h.client.establish_connection().await.unwrap();
}

/// A TLS listener on loopback whose self-signed certificate names `gateway.example`, so the
/// client rejects it for `wss://127.0.0.1`, as it rejects a hostname certificate on an IP entry.
async fn wrong_certificate_url() -> Url {
    let certified =
        rcgen::generate_simple_self_signed(vec!["gateway.example".to_string()]).unwrap();
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(certified.signing_key.serialize_der().into());
    let server_config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(vec![certified.cert.der().clone()], key)
    .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server_config));

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        // the client aborts the handshake, so the result is an error
        let _ = acceptor.accept(stream).await;
    });
    Url::parse(&format!("wss://127.0.0.1:{port}")).unwrap()
}

/// A listener that accepts the TCP connection and never answers the WebSocket upgrade.
async fn silent_url() -> Url {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        tokio::time::sleep(Duration::from_secs(30)).await;
        drop(stream);
    });
    Url::parse(&format!("ws://127.0.0.1:{port}")).unwrap()
}

fn short_timeouts() -> config::Connection {
    config::Connection {
        listener_connect_timeout: Duration::from_millis(300),
        ipv6_listener_connect_timeout: Duration::from_millis(300),
        ..Default::default()
    }
}

async fn connect(listeners: Vec<Url>) -> Result<(), GatewayClientError> {
    websockets::connect_to_listeners(
        &GatewayListeners::new(listeners).unwrap(),
        &short_timeouts(),
        #[cfg(unix)]
        None,
    )
    .await
    .map(|_| ())
}

#[tokio::test]
async fn a_certificate_rejection_moves_to_the_next_entry() {
    let wrong_certificate = wrong_certificate_url().await;
    let listeners = vec![
        wrong_certificate.clone(),
        spawn_fake_gateway(GatewayBehaviour::Vanish).await,
    ];
    connect(listeners).await.unwrap();

    // on its own, the same entry fails in TLS, not in TCP
    let Err(GatewayClientError::NoListenerConnected { failures }) =
        connect(vec![wrong_certificate_url().await]).await
    else {
        panic!("expected the TLS handshake to fail")
    };
    assert!(failures.contains("certificate"), "{failures}");
}

#[tokio::test]
async fn an_entry_that_times_out_moves_to_the_next_entry() {
    let listeners = vec![
        silent_url().await,
        spawn_fake_gateway(GatewayBehaviour::Vanish).await,
    ];
    let start = tokio::time::Instant::now();
    connect(listeners).await.unwrap();
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn every_failed_entry_is_reported_when_none_connects() {
    let refused = closed_port_url().await;
    let silent = silent_url().await;
    let Err(GatewayClientError::NoListenerConnected { failures }) =
        connect(vec![refused.clone(), silent.clone()]).await
    else {
        panic!("expected every entry to fail")
    };
    assert!(failures.contains(refused.as_str()), "{failures}");
    assert!(
        failures.contains(&format!("{silent}: timed out")),
        "{failures}"
    );
}
