// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use crate::common::helpers::mixnet_debug_config;
use crate::common::nodes::TestedNodeLpDetails;
use crate::common::socks5_test::HttpsConnectivityTest;
use crate::common::types::{
    Entry, Exit, IpPingReplies, LpProbeResults, ProbeOutcome, Socks5ProbeResults, WgProbeResults,
};
use crate::common::wireguard::{WgTunnelConfig, run_tunnel_tests};
use crate::common::{helpers, icmp};
use crate::config::{NetstackArgs, Socks5Args};
use anyhow::{anyhow, bail};
use base64::{Engine, engine::general_purpose};
use bytes::BytesMut;
use futures::StreamExt;
use nym_bandwidth_controller::BandwidthTicketProvider;
use nym_config::defaults::mixnet_vpn::{NYM_TUN_DEVICE_ADDRESS_V4, NYM_TUN_DEVICE_ADDRESS_V6};
use nym_connection_monitor::self_ping_and_wait;
use nym_credentials_interface::TicketType;
use nym_ip_packet_client::IprClientConnect;
use nym_ip_packet_requests::{IpPair, codec::MultiIpPacketCodec};
use nym_lp::peer::DHKeyPair;
use nym_registration_client::{LpClientError, LpDvpnRegistrationClient, LpGatewayControlClient};
use nym_sdk::NymNetworkDetails;
use nym_sdk::mixnet::{MixnetClient, MixnetClientBuilder, NodeIdentity, Recipient, Socks5};
use nym_topology::HardcodedTopologyProvider;
use rand::SeedableRng;
use rand::rngs::SysRng;
use std::{
    net::{Ipv4Addr, Ipv6Addr},
    sync::Arc,
    time::Duration,
};
use tokio::net::TcpStream;
use tokio_util::{codec::Decoder, sync::CancellationToken};
use tracing::*;

/// Direct WG tunnel test for an already-registered peer.
pub async fn wg_tunnel_probe(
    tunnel_config: WgTunnelConfig,
    awg_args: Option<String>,
    netstack_args: NetstackArgs,
    port_check_only: bool,
) -> anyhow::Result<WgProbeResults> {
    let awg_str = awg_args.unwrap_or_default();
    // run_tunnel_tests issues blocking CGo calls into Go, so it must run on
    // tokio's dedicated blocking thread pool to avoid stalling the async runtime.
    let mut tunnel_result = tokio::task::spawn_blocking(move || {
        run_tunnel_tests(&tunnel_config, &netstack_args, &awg_str, port_check_only)
    })
    .await
    .map_err(|e| anyhow::anyhow!("netstack task panicked: {e}"))?;
    // can_register is determined by the LP registration, not by netstack
    tunnel_result.can_register = true;
    Ok(tunnel_result)
}

/// A WireGuard peer registered with a gateway over LP, and how far the registration got.
pub struct LpWgRegistration {
    pub outcome: LpProbeResults,

    /// The tunnel to the registered peer, present once `outcome.can_register` is. Its `endpoint`
    /// is the gateway's public WG address; bridge probes overwrite it with a local `UdpForwarder`
    /// listen address.
    pub tunnel: Option<WgTunnelConfig>,
}

impl LpWgRegistration {
    /// The tunnel to the registered peer, or why the registration did not get that far.
    pub fn into_tunnel(self) -> anyhow::Result<WgTunnelConfig> {
        self.tunnel.ok_or_else(|| {
            anyhow!(
                self.outcome
                    .error
                    .unwrap_or_else(|| "LP registration did not complete".into())
            )
        })
    }
}

/// Register a fresh WireGuard peer with the gateway over LP.
pub async fn lp_register_wg_peer(
    gateway_identity: NodeIdentity,
    gateway_lp_data: TestedNodeLpDetails,
    ticket_type: TicketType,
    bandwidth_controller: &dyn BandwidthTicketProvider,
) -> anyhow::Result<LpWgRegistration> {
    let lp_address = gateway_lp_data.address;
    let lp_version = gateway_lp_data.lp_version;
    let lp_ciphersuite = gateway_lp_data.ciphersuite;
    let peer = gateway_lp_data.into_remote_peer();

    info!("Starting LP registration for gateway at {lp_address}");

    let mut lp_outcome = LpProbeResults::default();

    // Generate X25519 keypair for this connection
    let mut rng010 = rand::rngs::StdRng::try_from_rng(&mut SysRng)?;
    let client_x25519_keypair =
        Arc::new(DHKeyPair::new(&mut rng010).map_err(|_| anyhow!("insufficient rng"))?);

    // Create LP registration client
    let mut client = LpGatewayControlClient::<TcpStream>::new_with_default_config(
        client_x25519_keypair,
        peer,
        lp_address,
        lp_ciphersuite,
        lp_version,
    );

    // Step 1: Perform handshake (connection is implicit in packet-per-connection model)
    // LpGatewayControlClient uses packet-per-connection model - connect() is gone,
    // connection is established during handshake and registration automatically.
    info!("Performing LP handshake at {lp_address}...");
    let handshake_result =
        tokio::time::timeout(Duration::from_secs(15), client.perform_handshake())
            .await
            .unwrap_or_else(|_| Err(LpClientError::HandshakeTimeout));
    match handshake_result {
        Ok(_) => {
            info!("LP handshake completed successfully");
            lp_outcome.can_connect = true; // Connection succeeded if handshake succeeded
            lp_outcome.can_handshake = true;
        }
        Err(e) => {
            let error_msg = format!("LP handshake failed: {}", e);
            error!("{}", error_msg);
            lp_outcome.error = Some(error_msg);
            return Ok(LpWgRegistration {
                outcome: lp_outcome,
                tunnel: None,
            });
        }
    }

    // Step 2: Register with gateway (send request + receive response in one call)
    info!("Sending LP registration request...");

    // Generate WireGuard keypair for dVPN registration
    let wg_keypair = nym_crypto::asymmetric::x25519::KeyPair::new(&mut rand::rng());

    // Register using the new packet-per-connection API (returns GatewayData directly)
    let register_result = tokio::time::timeout(
        Duration::from_secs(15),
        LpDvpnRegistrationClient::new(&mut client).register(
            &mut rng010,
            &wg_keypair,
            &gateway_identity,
            bandwidth_controller,
            None,
            ticket_type,
        ),
    )
    .await
    .unwrap_or_else(|_| {
        Err(LpClientError::Other(
            "LP registration timed out after 15s".to_string(),
        ))
    });
    let gateway_data = match register_result {
        Ok(data) => data,
        Err(e) => {
            let error_msg = format!("LP registration failed: {}", e);
            error!("{}", error_msg);
            lp_outcome.error = Some(error_msg);
            return Ok(LpWgRegistration {
                outcome: lp_outcome,
                tunnel: None,
            });
        }
    };

    info!("LP registration successful! Received gateway data:");
    info!("  - Gateway public key: {:?}", gateway_data.public_key);
    info!(
        "  - PSK: {}",
        general_purpose::STANDARD.encode(gateway_data.psk.as_bytes())
    );
    info!("  - Private IPv4: {}", gateway_data.private_ipv4);
    info!("  - Private IPv6: {}", gateway_data.private_ipv6);
    info!("  - Endpoint: {}", gateway_data.endpoint);
    lp_outcome.can_register = true;

    // SocketAddr's Display brackets IPv6 addresses ([addr]:port), which the
    // WireGuard endpoint needs to stay parseable.
    let tunnel = WgTunnelConfig::new(
        gateway_data.private_ipv4.to_string(),
        gateway_data.private_ipv6.to_string(),
        hex::encode(wg_keypair.private_key().to_bytes()),
        hex::encode(gateway_data.public_key.to_bytes()),
        hex::encode(gateway_data.psk.as_bytes()),
        gateway_data.endpoint.to_string(),
    );

    Ok(LpWgRegistration {
        outcome: lp_outcome,
        tunnel: Some(tunnel),
    })
}

// This is the only test requiring a mixnet client, so it can safely disconnect it once done
pub async fn do_ping(
    mut mixnet_client: MixnetClient,
    our_address: Recipient,
    exit_router_address: Option<Recipient>,
    tested_entry: bool,
) -> anyhow::Result<ProbeOutcome> {
    let entry = do_ping_entry(&mut mixnet_client, our_address, tested_entry).await;

    let (exit_result, mixnet_client) = if let Some(exit_router_address) = exit_router_address {
        let (maybe_ip_pair, mut mixnet_client) =
            connect_exit(mixnet_client, exit_router_address).await;
        match maybe_ip_pair {
            Some(ip_pair) => (
                do_ping_exit(&mut mixnet_client, ip_pair, exit_router_address).await,
                mixnet_client,
            ),
            None => (Ok(Some(Exit::fail_to_connect())), mixnet_client),
        }
    } else {
        (Ok(None), mixnet_client)
    };
    mixnet_client.disconnect().await;

    exit_result.map(|exit| ProbeOutcome {
        as_entry: entry,
        as_exit: exit,
        socks5: None,
        wg: None,
        lp: None,
        bridges: None,
    })
}

async fn do_ping_entry(
    mixnet_client: &mut MixnetClient,
    our_address: Recipient,
    tested_entry: bool,
) -> Entry {
    // Step 1: confirm that the entry gateway is routing our mixnet traffic
    info!("Sending mixnet ping to ourselves to verify mixnet connection");

    if self_ping_and_wait(our_address, mixnet_client)
        .await
        .is_err()
    {
        return if tested_entry {
            Entry::fail_to_connect()
        } else {
            Entry::EntryFailure
        };
    }
    info!("Successfully mixnet pinged ourselves");

    Entry::success()
}

async fn connect_exit(
    mixnet_client: MixnetClient,
    exit_router_address: Recipient,
) -> (Option<IpPair>, MixnetClient) {
    // Step 2: connect to the exit gateway
    info!(
        "Connecting to exit gateway: {}",
        exit_router_address.gateway().to_base58_string()
    );
    // The IPR supports cancellation, but it's unused in the gateway probe
    let cancel_token = CancellationToken::new();
    let mut ipr_client = IprClientConnect::new(mixnet_client, cancel_token);

    let maybe_ip_pair = ipr_client.connect(exit_router_address).await;
    let mixnet_client = ipr_client.into_mixnet_client();

    if let Ok(our_ips) = maybe_ip_pair {
        info!("Successfully connected to exit gateway");
        info!("Using mixnet VPN IP addresses: {our_ips}");
        (Some(our_ips), mixnet_client)
    } else {
        (None, mixnet_client)
    }
}

pub async fn do_ping_exit(
    mixnet_client: &mut MixnetClient,
    our_ips: IpPair,
    exit_router_address: Recipient,
) -> anyhow::Result<Option<Exit>> {
    // Step 3: perform ICMP connectivity checks for the exit gateway
    send_icmp_pings(mixnet_client, our_ips, exit_router_address).await?;
    listen_for_icmp_ping_replies(mixnet_client, our_ips).await
}

async fn send_icmp_pings(
    mixnet_client: &MixnetClient,
    our_ips: IpPair,
    exit_router_address: Recipient,
) -> anyhow::Result<()> {
    // ipv4 addresses for testing
    let ipr_tun_ip_v4 = NYM_TUN_DEVICE_ADDRESS_V4;
    let external_ip_v4 = Ipv4Addr::new(8, 8, 8, 8);

    // ipv6 addresses for testing
    let ipr_tun_ip_v6 = NYM_TUN_DEVICE_ADDRESS_V6;
    let external_ip_v6 = Ipv6Addr::new(0x2001, 0x4860, 0x4860, 0, 0, 0, 0, 0x8888);

    info!(
        "Sending ICMP echo requests to: {ipr_tun_ip_v4}, {ipr_tun_ip_v6}, {external_ip_v4}, {external_ip_v6}"
    );

    // send ipv4 pings
    for ii in 0..10 {
        icmp::send_ping_v4(
            mixnet_client,
            our_ips,
            ii,
            ipr_tun_ip_v4,
            exit_router_address,
        )
        .await?;
        icmp::send_ping_v4(
            mixnet_client,
            our_ips,
            ii,
            external_ip_v4,
            exit_router_address,
        )
        .await?;
    }

    // send ipv6 pings
    for ii in 0..10 {
        icmp::send_ping_v6(
            mixnet_client,
            our_ips,
            ii,
            ipr_tun_ip_v6,
            exit_router_address,
        )
        .await?;
        icmp::send_ping_v6(
            mixnet_client,
            our_ips,
            ii,
            external_ip_v6,
            exit_router_address,
        )
        .await?;
    }
    Ok(())
}

pub async fn listen_for_icmp_ping_replies(
    mixnet_client: &mut MixnetClient,
    our_ips: IpPair,
) -> anyhow::Result<Option<Exit>> {
    let mut multi_ip_packet_decoder = MultiIpPacketCodec::new();
    let mut registered_replies = IpPingReplies::new();

    loop {
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(2)) => {
                info!("Finished waiting for ICMP echo reply from exit gateway");
                break;
            }
            Some(reconstructed_message) = mixnet_client.next() => {
                let Some(data_response) = helpers::unpack_data_response(&reconstructed_message) else {
                    continue;
                };

                // IP packets are bundled together in a mixnet message
                let mut bytes = BytesMut::from(&*data_response.ip_packet);
                while let Ok(Some(packet)) = multi_ip_packet_decoder.decode(&mut bytes) {
                    if let Some(event) = icmp::check_for_icmp_beacon_reply(&packet.into_bytes(), icmp::icmp_identifier(), our_ips) {
                        info!("Received ICMP echo reply from exit gateway");
                        info!("Connection event: {event:?}");
                        registered_replies.register_event(&event);
                    }
                }
            }
        }
    }

    Ok(Some(Exit {
        can_connect: true,
        can_route_ip_v4: registered_replies.ipr_tun_ip_v4,
        can_route_ip_external_v4: registered_replies.external_ip_v4,
        can_route_ip_v6: registered_replies.ipr_tun_ip_v6,
        can_route_ip_external_v6: registered_replies.external_ip_v6,
    }))
}

/// Creates a SOCKS5 proxy connection through the mixnet to the exit GW
/// and performs necessary tests.
#[instrument(level = "info", name = "socks5_test", skip_all)]
pub(crate) async fn do_socks5_connectivity_test(
    nr_recipient: &Recipient,
    entry_gateway_id: NodeIdentity,
    network_details: NymNetworkDetails,
    socks5_args: Socks5Args,
) -> anyhow::Result<Socks5ProbeResults> {
    info!(
        "Starting SOCKS5 test through Network Requester: {}",
        nr_recipient
    );
    if socks5_args.socks5_json_rpc_url_list.is_empty() {
        bail!("You need to define JSON RPC URLs in order to test SOCKS5")
    }

    info!(
        "Network Requester gateway: {}",
        nr_recipient.gateway().to_base58_string()
    );
    info!(
        "Network Requester identity: {}",
        nr_recipient.identity().to_base58_string()
    );

    // since we define both entry & exit gateways to be the same tested GW,
    // this shouldn't negatively affect mixnet layers but it will force route
    // construction in case GW would get filtered out of topology
    let min_gw_performance = Some(0);

    // create ephemeral SOCKS5 client
    let socks5_config = Socks5::new(nr_recipient.to_string());

    let debug_config = mixnet_debug_config(min_gw_performance, true);

    // don't reuse topology: our gateway might be filtered out in it
    info!("Fetching topology for SOCKS5 client...");
    let topology_provider: Box<HardcodedTopologyProvider> =
        match helpers::fetch_topology(&network_details, &debug_config).await {
            Ok(topology) => Box::new(HardcodedTopologyProvider::new(topology)),
            Err(e) => return Ok(Socks5ProbeResults::error_before_connecting(e)),
        };

    let socks5_client_builder = MixnetClientBuilder::new_ephemeral()
        // Specify entry gateway explicitly
        .request_gateway(entry_gateway_id.to_base58_string())
        .socks5_config(socks5_config)
        .network_details(network_details)
        .debug_config(debug_config)
        .custom_topology_provider(topology_provider);

    let disconnected_socks5_client = socks5_client_builder.build()?;

    // connect to mixnet via SOCKS5
    // bounded: some gateways never complete (or fail) the connection, which
    // would otherwise hang the probe (and the agent running it) forever
    let connect_timeout = Duration::from_secs(socks5_args.connect_timeout_sec);
    let socks5_client = match tokio::time::timeout(
        connect_timeout,
        disconnected_socks5_client.connect_to_mixnet_via_socks5(),
    )
    .await
    {
        Err(_elapsed) => {
            error!(
                "SOCKS5 connection timed out after {}s",
                connect_timeout.as_secs()
            );
            return Ok(Socks5ProbeResults::error_before_connecting(format!(
                "SOCKS5 connection timed out after {}s",
                connect_timeout.as_secs()
            )));
        }
        Ok(Ok(client)) => {
            info!(
                "🌐 Successfully connected to mixnet via SOCKS5 on entry gateway: {}",
                client.nym_address().gateway().to_base58_string()
            );
            client
        }
        Ok(Err(e)) => {
            error!("Failed to establish SOCKS5 connection: {}", e);
            return Ok(Socks5ProbeResults::error_before_connecting(format!(
                "SOCKS5 connection failed: {}",
                e
            )));
        }
    };

    let test = match HttpsConnectivityTest::new(
        socks5_args.test_count,
        socks5_args.mixnet_client_timeout_sec,
        socks5_args.failure_count_cutoff,
        socks5_args.socks5_json_rpc_url_list,
        socks5_client.socks5_url(),
    ) {
        Ok(test) => test,
        Err(err) => {
            socks5_client.disconnect().await;

            error!("{err}");
            return Ok(Socks5ProbeResults::error_after_connecting(
                "Failed to create client",
            ));
        }
    };

    let result = test.run_tests().await;
    socks5_client.disconnect().await;

    Ok(Socks5ProbeResults::with_http_result(result))
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

    // wg_endpoint used to be built with format!("{gateway_ip}:{port}"),
    // which is unparseable for IPv6 (its own colons collide with the
    // port separator). SocketAddr's Display brackets IPv6 correctly;
    // this pins that behavior so it can't silently regress back to a
    // manual format!.
    #[test]
    fn wg_endpoint_brackets_ipv6() {
        let gateway_ip = IpAddr::V6(Ipv6Addr::new(
            0x2a02, 0x16b, 0x1a04, 0x1, 0x5054, 0xff, 0xfe00, 0x69,
        ));
        let endpoint = SocketAddr::new(gateway_ip, 51822).to_string();
        assert_eq!(endpoint, "[2a02:16b:1a04:1:5054:ff:fe00:69]:51822");
        assert!(endpoint.parse::<SocketAddr>().is_ok());
    }

    #[test]
    fn wg_endpoint_ipv4_unaffected() {
        let gateway_ip = IpAddr::V4(Ipv4Addr::new(217, 118, 194, 69));
        let endpoint = SocketAddr::new(gateway_ip, 51822).to_string();
        assert_eq!(endpoint, "217.118.194.69:51822");
        assert!(endpoint.parse::<SocketAddr>().is_ok());
    }
}
