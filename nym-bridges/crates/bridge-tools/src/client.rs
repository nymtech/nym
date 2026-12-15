use std::{io::Read, net::SocketAddr, path::PathBuf, sync::Arc, time::Instant};

use anyhow::{Context, Result};
use clap::Parser;
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncRead, AsyncWrite, AsyncWriteExt},
    signal,
};
use tokio_util::sync::CancellationToken;
use tracing::*;
use tracing::{error, info};

use nym_bridges::config::{ClientConfig, PersistedClientConfig};
use nym_bridges::connection::{BridgeConn, TransportCloser};
use nym_bridges::types::TransportAssociation;

#[derive(Debug, Parser, PartialEq)]
#[clap(name = "args")]
struct Args {
    #[clap(
        short = 'c',
        long = "config",
        default_value = "/etc/nym/transports/client.toml"
    )]
    /// Path to the configuration for establishing transport connections
    config_path: PathBuf,

    #[clap(short = 'p', long = "parallel")]
    /// Race connection attempts to all configured transports in parallel and use the first to
    /// succeed, instead of only ever using the first configured transport
    parallel: bool,
}

#[derive(Deserialize, Serialize, Debug, PartialEq, Clone)]
pub struct ServiceConfig {
    pub ingress_addr: String,
    pub transport_cfg: PersistedClientConfig,
}

#[allow(unused)]
impl ServiceConfig {
    pub fn parse(config_str: impl AsRef<str>) -> Result<Self> {
        toml::from_str(config_str.as_ref()).context("failed to parse config")
    }

    pub fn parse_file(config_path: PathBuf) -> Result<Self> {
        let mut config_file = std::fs::File::open(config_path)?;
        let mut config = vec![];
        config_file.read_to_end(&mut config)?;
        toml::from_slice(&config).context("failed to parse config")
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    rustls::crypto::aws_lc_rs::default_provider()
        .install_default()
        .expect("Failed to install rustls crypto provider");

    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::DEBUG)
        .init();

    let args = Args::parse();
    let config = ServiceConfig::parse_file(args.config_path)?;

    // Setup for graceful shutdown
    let token = CancellationToken::new();
    let cloned_token = token.clone();

    // Launch the listener(s)
    info!("starting ");
    let task1_handle = tokio::spawn(launch_listener(cloned_token, config, args.parallel));

    info!("local forward running, waiting for shutdown");
    // If an interrupt signal is received cancel the original token
    match signal::ctrl_c().await {
        Ok(()) => {
            info!("received shutdown signal");
            token.cancel();
        }
        Err(err) => {
            panic!("Unable to listen for shutdown signal: {err}");
        }
    }

    // Wait for tasks to complete
    task1_handle.await.unwrap();

    Ok(())
}

async fn launch_listener(token: CancellationToken, opt: ServiceConfig, parallel: bool) {
    let listener = tokio::net::TcpListener::bind(&opt.ingress_addr)
        .await
        .expect("failed to launch listener 1");

    tracing::info!(
        "listener started for tcp {}",
        listener.local_addr().unwrap()
    );

    // When `parallel` is set every configured transport is raced in `process` below; otherwise
    // only the first configured transport is ever used.
    let transports = Arc::new(opt.transport_cfg.advertised().to_vec());
    loop {
        tokio::select! {
            // Use the provided token to listen to cancellation requests
            _ = token.cancelled() => {
                // The token was cancelled, task can shut down
                info!("listener 1 shutting down");
                return
            }
            r = listener.accept() => {
                match r {
                    Ok((socket, remote)) => {
                        debug!("accepted connection from {remote}");

                        tokio::spawn(process(socket, remote, transports.clone(), parallel, token.clone()));
                    }
                    Err(e) => error!("failed to accept connection: {e}"),
                }
            }
        }
    }
}

async fn process<RW>(
    conn: RW,
    ingress_addr: SocketAddr,
    transports: Arc<Vec<ClientConfig>>,
    parallel: bool,
    token: CancellationToken,
) where
    RW: AsyncWrite + AsyncRead + Unpin + Send,
{
    debug!("opening transport connection");
    let start = Instant::now();

    let connect_result = if parallel {
        BridgeConn::try_connect_parallel(
            transports.as_slice(),
            token.clone(),
            #[cfg(any(target_os = "linux", target_os = "android"))]
            |_| {},
            None,
        )
        .await
    } else {
        let Some(params) = transports.first().cloned() else {
            error!("no transports configured");
            return;
        };
        BridgeConn::try_connect(
            params,
            token.clone(),
            #[cfg(any(target_os = "linux", target_os = "android"))]
            |_| {},
            None,
        )
        .await
    };

    let transport_conn = match connect_result {
        Ok(conn) => conn,
        Err(e) => {
            error!("failed to connect to transport conn: {}", e);
            return;
        }
    };

    debug!(
        "{} transport connected in {:?}",
        transport_conn.params().transport_name(),
        start.elapsed()
    );

    let (egress_recv, egress_send, egress_closer) = transport_conn.into_parts();
    let (ingress_recv, ingress_send) = tokio::io::split(conn);

    if let Err(e) = copy_bidirectional(
        token,
        ingress_addr,
        ingress_recv,
        ingress_send,
        egress_recv,
        egress_send,
        egress_closer,
    )
    .await
    {
        info!("session to {ingress_addr} closed with error: {e}")
    }
}

pub async fn copy_bidirectional<IR, IS, ER, ES>(
    token: CancellationToken,
    ingress_addr: SocketAddr,
    mut ingress_recv: IR,
    mut ingress_send: IS,
    mut egress_recv: ER,
    mut egress_send: ES,
    egress_closer: Box<dyn TransportCloser>,
) -> Result<()>
where
    IR: AsyncRead + Unpin + Send,
    IS: AsyncWrite + Unpin + Send,
    ER: AsyncRead + Unpin + Send,
    ES: AsyncWrite + Unpin + Send,
{
    tokio::select! {
        res = tokio::io::copy(&mut egress_recv, &mut ingress_send) => {
            if let Err(e) = res {
                error!("failed to copy: {e}");
            } else {
                debug!("connection {ingress_addr} closed");
            }
        }
        res = tokio::io::copy(&mut ingress_recv, &mut egress_send) => {
            if let Err(e) = res {
                error!("failed to copy: {e}");
            } else {
                debug!("connection {ingress_addr} closed");
            }
        }
        _ = token.cancelled() => {
            debug!("closing connection from: {ingress_addr}");
        }
    }

    ingress_send.flush().await.unwrap_or_else(|e| {
        error!("failed to flush local connection on close: {}", e);
    });
    ingress_send.shutdown().await.unwrap_or_else(|e| {
        error!("failed to close ingress connection: {}", e);
    });
    egress_send.shutdown().await.unwrap_or_else(|e| {
        error!("failed to close egress connection: {}", e);
    });
    // Beyond shutting down the byte-stream above, some transports (QUIC) need
    // more work to end the underlying connection -- see `TransportCloser`.
    // Spawned rather than awaited since it may need to wait on the peer.
    tokio::spawn(egress_closer.close());

    // Ok(session)
    Ok(())
}
