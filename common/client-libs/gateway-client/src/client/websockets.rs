#[cfg(not(target_arch = "wasm32"))]
use crate::client::{config::Connection, GatewayListeners};
use crate::error::GatewayClientError;

use nym_http_api_client::HickoryDnsResolver;
#[cfg(unix)]
use std::{
    os::fd::{AsRawFd, RawFd},
    sync::Arc,
};
use tokio::net::TcpStream;
use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream};
use tungstenite::handshake::client::Response;
use url::{Host, Url};

use std::net::SocketAddr;

// tungstenite would otherwise build a rustls config with the ambiguous default provider
fn rustls_connector() -> Connector {
    Connector::Rustls(nym_http_api_client::tls::rustls_client_config())
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) async fn connect_async_with_hickory(
    endpoint: &str,
    #[cfg(unix)] connection_fd_callback: Option<Arc<dyn Fn(RawFd) + Send + Sync>>,
) -> Result<(WebSocketStream<MaybeTlsStream<TcpStream>>, Response), GatewayClientError> {
    use tokio::net::TcpSocket;

    let resolver = HickoryDnsResolver::new();
    let uri =
        Url::parse(endpoint).map_err(|_| GatewayClientError::InvalidUrl(endpoint.to_owned()))?;
    let port: u16 = uri.port_or_known_default().unwrap_or(443);

    let host = uri
        .host()
        .ok_or(GatewayClientError::InvalidUrl(endpoint.to_owned()))?;

    // Get address for tcp connection, if a domain is provided use our preferred resolver rather than
    // the default std resolve
    let sock_addrs: Vec<SocketAddr> = match host {
        Host::Ipv4(addr) => vec![SocketAddr::new(addr.into(), port)],
        Host::Ipv6(addr) => vec![SocketAddr::new(addr.into(), port)],
        Host::Domain(domain) => {
            // Do a DNS lookup for the domain using our custom DNS resolver
            resolver
                .resolve_str(domain)
                .await?
                .map(|a| SocketAddr::new(a, port))
                .collect()
        }
    };

    let mut stream = Err(GatewayClientError::NoEndpointForConnection {
        address: endpoint.to_owned(),
    });
    for sock_addr in sock_addrs {
        let socket = if sock_addr.is_ipv4() {
            TcpSocket::new_v4()
        } else {
            TcpSocket::new_v6()
        }
        .map_err(|err| GatewayClientError::NetworkConnectionFailed {
            address: endpoint.to_owned(),
            source: Box::new(tungstenite::Error::from(err)),
        })?;

        #[cfg(unix)]
        if let Some(callback) = connection_fd_callback.as_ref() {
            callback.as_ref()(socket.as_raw_fd());
        }

        match socket.connect(sock_addr).await {
            Ok(s) => {
                stream = Ok(s);
                break;
            }
            Err(err) => {
                stream = Err(GatewayClientError::NetworkConnectionFailed {
                    address: endpoint.to_owned(),
                    source: Box::new(tungstenite::Error::from(err)),
                });
                continue;
            }
        }
    }

    tokio_tungstenite::client_async_tls_with_config(
        endpoint,
        stream?,
        None,
        Some(rustls_connector()),
    )
    .await
    .map_err(|error| GatewayClientError::NetworkConnectionFailed {
        address: endpoint.to_owned(),
        source: Box::new(error),
    })
}

async fn connect_async_inner(
    endpoint: &str,
    use_hickory_dns_resolver: bool,
    #[cfg(unix)] connection_fd_callback: Option<Arc<dyn Fn(RawFd) + Send + Sync>>,
) -> Result<(WebSocketStream<MaybeTlsStream<TcpStream>>, Response), GatewayClientError> {
    if use_hickory_dns_resolver {
        connect_async_with_hickory(
            endpoint,
            #[cfg(unix)]
            connection_fd_callback.clone(),
        )
        .await
    } else {
        let (stream, response) = tokio_tungstenite::connect_async_tls_with_config(
            endpoint,
            None,
            false,
            Some(rustls_connector()),
        )
        .await?;
        #[cfg(unix)]
        if let (Some(callback), Some(fd)) = (
            connection_fd_callback.as_ref(),
            crate::socket_state::ws_fd(&stream),
        ) {
            callback.as_ref()(fd);
        }

        Ok((stream, response))
    }
}

/// Tries each listener in order, each with its own time limit. Any error, in TCP, TLS or the
/// WebSocket upgrade, or a timeout moves to the next listener.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) async fn connect_to_listeners(
    listeners: &GatewayListeners,
    connection: &Connection,
    #[cfg(unix)] connection_fd_callback: Option<Arc<dyn Fn(RawFd) + Send + Sync>>,
) -> Result<(WebSocketStream<MaybeTlsStream<TcpStream>>, Response), GatewayClientError> {
    let mut failures = Vec::new();
    for listener in listeners.entries() {
        let limit = listeners.connect_timeout(listener, connection);
        let attempt = connect_async_inner(
            listener.as_str(),
            connection.use_hickory_dns,
            #[cfg(unix)]
            connection_fd_callback.clone(),
        );
        let failure = match tokio::time::timeout(limit, attempt).await {
            Ok(Ok(connected)) => return Ok(connected),
            Ok(Err(err)) => err.to_string(),
            Err(_) => format!("timed out after {limit:?}"),
        };
        tracing::warn!("could not connect to gateway listener {listener}: {failure}");
        failures.push(format!("{listener}: {failure}"));
    }
    Err(GatewayClientError::NoListenerConnected {
        failures: failures.join("; "),
    })
}
