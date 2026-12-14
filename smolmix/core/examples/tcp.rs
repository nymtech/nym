// Copyright 2024-2026 - Nym Technologies SA <contact@nymtech.net>

//! HTTPS request through the Nym mixnet.
//!
//! Fetches Cloudflare's `/cdn-cgi/trace` twice: once over clearnet via
//! `reqwest`, once via `hyper` over `tokio-rustls` over `smolmix`. The
//! response includes the IP that Cloudflare saw, so the two runs make the
//! mixnet's exit-IP substitution visible.
//!
//! ```text
//! hyper (HTTP/1.1 client)
//!   └─ tokio-rustls (TLS encryption)
//!        └─ nym_smolmix::TcpStream (TCP over mixnet)
//!             └─ smoltcp (userspace TCP/IP)
//!                  └─ Nym mixnet → IPR exit gateway → internet
//! ```
//!
//! ```sh
//! cargo run -p nym-smolmix --example tcp
//! cargo run -p nym-smolmix --example tcp -- --ipr <IPR_ADDRESS>
//! ```

use std::sync::Arc;

use http_body_util::BodyExt;
use hyper::body::Bytes;
use hyper::Request;
use hyper_util::rt::TokioIo;
use nym_smolmix::Tunnel;
use rustls::pki_types::ServerName;
use tokio_rustls::TlsConnector;
use tracing::info;

type BoxError = Box<dyn std::error::Error + Send + Sync>;

const HOST: &str = "cloudflare.com";
const PATH: &str = "/cdn-cgi/trace";

fn tls_connector() -> TlsConnector {
    let mut root_store = rustls::RootCertStore::empty();
    root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config = rustls::ClientConfig::builder()
        .with_root_certificates(root_store)
        .with_no_client_auth();
    TlsConnector::from(Arc::new(config))
}

#[tokio::main]
async fn main() -> Result<(), BoxError> {
    nym_bin_common::logging::setup_tracing_logger();
    rustls::crypto::aws_lc_rs::default_provider()
        .install_default()
        .expect("Failed to install rustls crypto provider");

    info!("Fetching via clearnet...");
    let clearnet_start = tokio::time::Instant::now();
    let clearnet_resp = reqwest::get(format!("https://{HOST}{PATH}")).await?;
    let clearnet_status = clearnet_resp.status();
    let clearnet_body = clearnet_resp.text().await?;
    let clearnet_duration = clearnet_start.elapsed();
    info!("Clearnet: {} in {:?}", clearnet_status, clearnet_duration);

    // TCP source is nym_smolmix::TcpStream; everything above is the same as the
    // clearnet path.
    let args: Vec<String> = std::env::args().collect();
    let ipr_addr = args
        .iter()
        .position(|a| a == "--ipr")
        .and_then(|i| args.get(i + 1));

    let mut builder = Tunnel::builder();
    if let Some(addr) = ipr_addr {
        builder = builder.ipr_address(addr.parse().expect("invalid IPR address"));
    }
    let tunnel = builder.build().await?;

    // tokio-rustls takes the TcpStream as-is; TokioIo only bridges hyper's
    // I/O traits to tokio's.
    let setup_start = tokio::time::Instant::now();

    info!("TCP connecting to 1.1.1.1:443 via mixnet...");
    let tcp = tunnel.tcp_connect("1.1.1.1:443".parse()?).await?;
    info!("TCP connected ({:?})", setup_start.elapsed());

    info!("TLS handshake...");
    let connector = tls_connector();
    let domain = ServerName::try_from(HOST)?.to_owned();
    let tls = connector.connect(domain, tcp).await?;
    info!("TLS established ({:?})", setup_start.elapsed());

    info!("HTTP/1.1 handshake...");
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls)).await?;
    tokio::spawn(conn);

    let setup_duration = setup_start.elapsed();
    info!("Setup complete ({:?})", setup_duration);

    let request_start = tokio::time::Instant::now();

    info!("Sending GET {PATH}...");
    let req = Request::get(PATH)
        .header("Host", HOST)
        .body(http_body_util::Empty::<Bytes>::new())?;
    let resp = sender.send_request(req).await?;
    let mixnet_status = resp.status();
    let body_bytes = resp.into_body().collect().await?.to_bytes();
    let mixnet_body = String::from_utf8_lossy(&body_bytes);

    let request_duration = request_start.elapsed();
    info!(
        "Response: {} ({} bytes, {:?})",
        mixnet_status,
        body_bytes.len(),
        request_duration
    );

    let clearnet_ip = clearnet_body.lines().find(|l| l.starts_with("ip="));
    let mixnet_ip = mixnet_body.lines().find(|l| l.starts_with("ip="));

    info!("Clearnet: {} in {:?}", clearnet_status, clearnet_duration);
    info!(
        "Mixnet: {} (setup {:?} + request {:?} = {:?})",
        mixnet_status,
        setup_duration,
        request_duration,
        setup_duration + request_duration
    );
    info!("Clearnet IP: {}", clearnet_ip.unwrap_or("?"));
    info!("Mixnet IP: {}", mixnet_ip.unwrap_or("?"));

    let total = setup_duration + request_duration;
    let slowdown = total.as_millis() as f64 / clearnet_duration.as_millis().max(1) as f64;
    info!(
        "Slowdown: {slowdown:.1}x (setup: {:.1}x, request: {:.1}x)",
        setup_duration.as_millis() as f64 / clearnet_duration.as_millis().max(1) as f64,
        request_duration.as_millis() as f64 / clearnet_duration.as_millis().max(1) as f64
    );

    tunnel.shutdown().await;
    Ok(())
}
