// Copyright 2024 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

//! Shared WireGuard tunnel testing via netstack.
//!
//! This module provides common functionality for testing WireGuard tunnels
//! that is shared between the probe's test modes.

use nym_config::defaults::{WG_METADATA_PORT, WG_TUN_DEVICE_IP_ADDRESS_V4};
use tracing::{error, info};

use crate::NetstackArgs;
use crate::common::netstack::{NetstackRequest, NetstackRequestGo, NetstackResult};
use crate::common::types::WgProbeResults;

/// Safe division that returns 0.0 when divisor is 0 (instead of NaN/Inf)
fn safe_ratio(received: u16, sent: u16) -> f32 {
    if sent == 0 {
        0.0
    } else {
        received as f32 / sent as f32
    }
}

/// WireGuard tunnel configuration for netstack testing.
///
/// Contains all the parameters needed to establish and test a WireGuard tunnel.
#[derive(Clone)]
pub struct WgTunnelConfig {
    /// Client's private IPv4 address in the tunnel
    pub private_ipv4: String,
    /// Client's private IPv6 address in the tunnel
    pub private_ipv6: String,
    /// Client's WireGuard private key (hex encoded)
    pub private_key_hex: String,
    /// Gateway's WireGuard public key (hex encoded)
    pub public_key_hex: String,
    /// Preshared key the client chose at registration (hex encoded)
    pub preshared_key_hex: String,
    /// WireGuard endpoint address (gateway_ip:port), or a local bridge
    /// forwarder listen address when traffic is sent through a BridgeConn.
    pub endpoint: String,
}

impl WgTunnelConfig {
    /// Create a new tunnel configuration.
    pub fn new(
        private_ipv4: impl Into<String>,
        private_ipv6: impl Into<String>,
        private_key_hex: impl Into<String>,
        public_key_hex: impl Into<String>,
        preshared_key_hex: impl Into<String>,
        endpoint: impl Into<String>,
    ) -> Self {
        Self {
            private_ipv4: private_ipv4.into(),
            private_ipv6: private_ipv6.into(),
            private_key_hex: private_key_hex.into(),
            public_key_hex: public_key_hex.into(),
            preshared_key_hex: preshared_key_hex.into(),
            endpoint: endpoint.into(),
        }
    }
}

/// Run WireGuard tunnel connectivity tests using netstack.
///
/// This function tests both IPv4 and IPv6 connectivity through the WireGuard tunnel:
/// - DNS resolution
/// - ICMP ping to specified hosts and IPs
/// - Optional download test
/// - Optional exit policy port check (TCP connect through tunnel)
///
/// **Important:** this function issues blocking FFI calls into Go (CGo) and MUST be
/// called via `tokio::task::spawn_blocking` at any async call site.  It returns a
/// fresh `WgProbeResults`; the caller sets `can_register` after verifying WG
/// registration succeeded.
///
/// # Arguments
/// * `config` - WireGuard tunnel configuration
/// * `netstack_args` - Netstack test parameters (DNS, hosts to ping, timeouts, etc.)
/// * `awg_args` - Amnezia WireGuard arguments (empty string for standard WG)
/// * `port_check_only` - If true, skip pings/download and only run TCP port checks
// This function extracts the shared netstack testing logic from wg_probe()
// to eliminate code duplication across probe modes.
pub fn run_tunnel_tests(
    config: &WgTunnelConfig,
    netstack_args: &NetstackArgs,
    awg_args: &str,
    port_check_only: bool,
) -> WgProbeResults {
    let mut wg_outcome = WgProbeResults::default();
    // Build the netstack request
    let netstack_request = NetstackRequest::new(
        &config.private_ipv4,
        &config.private_ipv6,
        &config.private_key_hex,
        &config.public_key_hex,
        &config.preshared_key_hex,
        &config.endpoint,
        &format!("http://{WG_TUN_DEVICE_IP_ADDRESS_V4}:{WG_METADATA_PORT}"),
        netstack_args.netstack_download_timeout_sec,
        awg_args,
        netstack_args.clone(),
        port_check_only,
    );

    // Perform IPv4 ping test (also carries port check results in port-check-only mode)
    info!("Testing IPv4 tunnel connectivity...");
    let ipv4_request = NetstackRequestGo::from_rust_v4(&netstack_request);

    match crate::common::netstack::ping(&ipv4_request) {
        Ok(NetstackResult::Response(netstack_response_v4)) => {
            info!(
                "WireGuard probe response for IPv4: {:#?}",
                netstack_response_v4
            );
            wg_outcome.can_query_metadata_v4 = netstack_response_v4.can_query_metadata;
            wg_outcome.can_handshake_v4 = netstack_response_v4.can_handshake;
            wg_outcome.can_resolve_dns_v4 = netstack_response_v4.can_resolve_dns;
            wg_outcome.ping_hosts_performance_v4 = safe_ratio(
                netstack_response_v4.received_hosts,
                netstack_response_v4.sent_hosts,
            );
            wg_outcome.ping_ips_performance_v4 = safe_ratio(
                netstack_response_v4.received_ips,
                netstack_response_v4.sent_ips,
            );

            wg_outcome.download_duration_sec_v4 = netstack_response_v4.download_duration_sec;
            wg_outcome.download_duration_milliseconds_v4 =
                netstack_response_v4.download_duration_milliseconds;
            wg_outcome.downloaded_file_size_bytes_v4 =
                netstack_response_v4.downloaded_file_size_bytes;
            wg_outcome.downloaded_file_v4 = netstack_response_v4.downloaded_file;
            wg_outcome.download_error_v4 = netstack_response_v4.download_error;

            // capture port check results (present when ports were requested)
            if netstack_response_v4.port_check_results.is_some() {
                wg_outcome.port_check_results = netstack_response_v4.port_check_results;
            }
        }
        Ok(NetstackResult::Error { error }) => {
            error!("Netstack runtime error (IPv4): {error}")
        }
        Err(error) => {
            error!("Internal error (IPv4): {error}")
        }
    }

    // in port-check-only mode, skip IPv6 tests — port checks ran through IPv4 above
    if port_check_only {
        info!("Port-check-only mode: skipping IPv6 tunnel tests");
        return wg_outcome;
    }

    // Perform IPv6 ping test
    info!("Testing IPv6 tunnel connectivity...");
    let ipv6_request = NetstackRequestGo::from_rust_v6(&netstack_request);

    match crate::common::netstack::ping(&ipv6_request) {
        Ok(NetstackResult::Response(netstack_response_v6)) => {
            info!(
                "WireGuard probe response for IPv6: {:#?}",
                netstack_response_v6
            );
            wg_outcome.can_handshake_v6 = netstack_response_v6.can_handshake;
            wg_outcome.can_resolve_dns_v6 = netstack_response_v6.can_resolve_dns;
            wg_outcome.ping_hosts_performance_v6 = safe_ratio(
                netstack_response_v6.received_hosts,
                netstack_response_v6.sent_hosts,
            );
            wg_outcome.ping_ips_performance_v6 = safe_ratio(
                netstack_response_v6.received_ips,
                netstack_response_v6.sent_ips,
            );

            wg_outcome.download_duration_sec_v6 = netstack_response_v6.download_duration_sec;
            wg_outcome.download_duration_milliseconds_v6 =
                netstack_response_v6.download_duration_milliseconds;
            wg_outcome.downloaded_file_size_bytes_v6 =
                netstack_response_v6.downloaded_file_size_bytes;
            wg_outcome.downloaded_file_v6 = netstack_response_v6.downloaded_file;
            wg_outcome.download_error_v6 = netstack_response_v6.download_error;
        }
        Ok(NetstackResult::Error { error }) => {
            error!("Netstack runtime error (IPv6): {error}")
        }
        Err(error) => {
            error!("Internal error (IPv6): {error}")
        }
    }

    wg_outcome
}

/// Outcome of a slim WireGuard pass through a bridge forwarder.
#[derive(Debug, Clone, Copy, Default)]
pub struct BridgeTunnelOutcome {
    pub can_handshake: bool,
    pub ping_ips_performance: f32,
}

/// Handshake + IP ping through a bridge forwarder (IPv4 netstack only).
///
/// Slim pass: no metadata, download, DNS host pings, or port checks. `Err` is
/// a netstack failure after the transport dial already succeeded.
pub fn run_bridge_tunnel_tests(
    config: &WgTunnelConfig,
    netstack_args: &NetstackArgs,
    awg_args: &str,
) -> Result<BridgeTunnelOutcome, String> {
    let mut args = netstack_args.clone();
    args.netstack_ping_hosts_v4.clear();
    args.netstack_ping_hosts_v6.clear();
    args.netstack_ping_ips_v6.clear();
    args.port_check_ports.clear();
    if args.netstack_ping_ips_v4.is_empty() {
        args.netstack_ping_ips_v4.push("1.1.1.1".to_string());
    } else {
        args.netstack_ping_ips_v4.truncate(1);
    }
    // `0` sends no traffic; Go then reports no handshake.
    args.netstack_num_ping = args.netstack_num_ping.clamp(1, 2);

    // `for_bridge_forward` sets skip_download. Do not use download_timeout_sec
    // = 0: Go's http.Client treats that as "no timeout".
    let mut netstack_request = NetstackRequest::new(
        &config.private_ipv4,
        &config.private_ipv6,
        &config.private_key_hex,
        &config.public_key_hex,
        &config.preshared_key_hex,
        &config.endpoint,
        "",
        args.netstack_download_timeout_sec,
        awg_args,
        args,
        false,
    );
    netstack_request.for_bridge_forward();

    info!(
        "Testing WireGuard through bridge endpoint {}...",
        config.endpoint
    );
    let ipv4_request = NetstackRequestGo::from_rust_v4(&netstack_request);
    match crate::common::netstack::ping(&ipv4_request) {
        Ok(NetstackResult::Response(response)) => {
            info!(
                "bridge tunnel handshake={} ping_ips={}/{}",
                response.can_handshake, response.received_ips, response.sent_ips
            );
            Ok(BridgeTunnelOutcome {
                can_handshake: response.can_handshake,
                ping_ips_performance: safe_ratio(response.received_ips, response.sent_ips),
            })
        }
        Ok(NetstackResult::Error { error }) => {
            error!("Netstack runtime error (bridge tunnel): {error}");
            Err(format!("netstack runtime error: {error}"))
        }
        Err(error) => {
            error!("Internal error (bridge tunnel): {error}");
            Err(format!("netstack internal error: {error}"))
        }
    }
}
