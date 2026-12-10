// Copyright 2024 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use defguard_wireguard_rs::{
    InterfaceConfiguration, WGApi, WireguardInterfaceApi, error::WireguardInterfaceError,
    host::Peer, key::Key, net::IpAddrMask,
};
use nym_crypto::asymmetric::x25519::KeyPair;
use std::net::IpAddr;
use std::sync::Arc;
use tokio::sync::mpsc::{self, Receiver, Sender};
use tracing::{error, warn};

#[cfg(target_os = "linux")]
use nym_network_defaults::constants::WG_TUN_BASE_NAME;

pub mod error;
pub mod ip_pool;
pub mod peer_controller;
pub mod peer_handle;
pub mod peer_storage_manager;

pub use defguard_wireguard_rs::host::Peer as DefguardPeer;
pub use error::Error;
pub use ip_pool::{IpPool, IpPoolError};
pub use nym_wireguard_types::Config as WireguardConfig;
pub use peer_controller::{PeerControlRequest, PeerRegistrationData};

pub const CONTROL_CHANNEL_SIZE: usize = 256;

#[derive(Debug, thiserror::Error)]
pub enum WgApiWrapperError {
    #[error("WireGuard kernel implementation is not available on this platform")]
    KernelUnavailable,

    #[error("WireGuard userspace implementation is not available on this platform")]
    UserspaceUnavailable,

    #[error("WireGuard interface error: {0}")]
    Interface(#[from] WireguardInterfaceError),
}

type WgBackend = Box<dyn WireguardInterfaceApi + Sync + Send>;

pub struct WgApiWrapper {
    backend: WgBackend,
    /// The interface configuration with its peers stripped, applied right before the interface is removed.
    peerless_config: InterfaceConfiguration,
}

impl WgApiWrapper {
    /// Create new instance of `WgApiWrapper` choosing internal implementation based on `use_userspace` flag and platform availability.
    ///
    /// Falls back to userspace implementation when kernel implementation is requested but not available.
    pub fn new(
        ifname: &str,
        use_userspace: bool,
        config: &InterfaceConfiguration,
    ) -> Result<Self, WgApiWrapperError> {
        let backend = if use_userspace {
            Self::userspace(ifname)
        } else {
            Self::kernel(ifname).or_else(|err| {
                if matches!(err, WgApiWrapperError::KernelUnavailable) {
                    Self::userspace(ifname)
                } else {
                    Err(err)
                }
            })
        }?;
        Ok(Self::with_backend(backend, config))
    }

    fn with_backend(backend: WgBackend, config: &InterfaceConfiguration) -> Self {
        let peerless_config = InterfaceConfiguration {
            name: config.name.clone(),
            prvkey: config.prvkey.clone(),
            addresses: config.addresses.clone(),
            port: config.port,
            peers: Vec::new(),
            mtu: config.mtu,
        };
        Self {
            backend,
            peerless_config,
        }
    }

    /// Create userspace implementation
    fn userspace(_ifname: &str) -> Result<WgBackend, WgApiWrapperError> {
        #[cfg(any(
            target_os = "linux",
            target_os = "macos",
            target_os = "freebsd",
            target_os = "netbsd"
        ))]
        {
            let api = WGApi::<defguard_wireguard_rs::Userspace>::new(_ifname)?;
            Ok(Box::new(api))
        }

        #[cfg(not(any(
            target_os = "linux",
            target_os = "macos",
            target_os = "freebsd",
            target_os = "netbsd"
        )))]
        {
            Err(WgApiWrapperError::UserspaceUnavailable)
        }
    }

    /// Create kernel implementation if available.
    fn kernel(_ifname: &str) -> Result<WgBackend, WgApiWrapperError> {
        #[cfg(any(
            target_os = "linux",
            target_os = "windows",
            target_os = "freebsd",
            target_os = "netbsd"
        ))]
        {
            let api = WGApi::<defguard_wireguard_rs::Kernel>::new(_ifname)?;
            Ok(Box::new(api))
        }

        #[cfg(not(any(
            target_os = "linux",
            target_os = "windows",
            target_os = "freebsd",
            target_os = "netbsd"
        )))]
        {
            Err(WgApiWrapperError::KernelUnavailable)
        }
    }
}

impl Drop for WgApiWrapper {
    fn drop(&mut self) {
        // Deleting the interface tears its peers down after RTNL has been released, so each
        // peer's `netif_napi_del` waits a full `synchronize_rcu` grace period: ~5.7ms per peer,
        // i.e. ~4 minutes of uninterruptible sleep for the ~40k peers seen on sandbox.
        // Replacing the peers with none first runs the same teardown inside `wg_set_device`,
        // which holds RTNL and therefore gets `synchronize_rcu_expedited`: ~7µs per peer,
        // under a second for 40k.
        if let Err(e) = self.backend.configure_interface(&self.peerless_config) {
            warn!("Could not remove the wireguard peers before removing the interface: {e:?}");
        }
        if let Err(e) = self.backend.remove_interface() {
            error!("Could not remove the wireguard interface: {e:?}");
        }
    }
}

impl WireguardInterfaceApi for WgApiWrapper {
    fn create_interface(
        &mut self,
    ) -> Result<(), defguard_wireguard_rs::error::WireguardInterfaceError> {
        self.backend.create_interface()
    }

    fn assign_address(
        &self,
        address: &IpAddrMask,
    ) -> Result<(), defguard_wireguard_rs::error::WireguardInterfaceError> {
        self.backend.assign_address(address)
    }

    fn configure_peer_routing(
        &self,
        peers: &[Peer],
    ) -> Result<(), defguard_wireguard_rs::error::WireguardInterfaceError> {
        self.backend.configure_peer_routing(peers)
    }

    fn configure_interface(
        &self,
        config: &defguard_wireguard_rs::InterfaceConfiguration,
    ) -> Result<(), defguard_wireguard_rs::error::WireguardInterfaceError> {
        self.backend.configure_interface(config)
    }

    #[cfg(not(windows))]
    fn remove_interface(
        &self,
    ) -> Result<(), defguard_wireguard_rs::error::WireguardInterfaceError> {
        self.backend.remove_interface()
    }

    #[cfg(windows)]
    fn remove_interface(
        &mut self,
    ) -> Result<(), defguard_wireguard_rs::error::WireguardInterfaceError> {
        self.backend.remove_interface()
    }

    fn configure_peer(
        &self,
        peer: &Peer,
    ) -> Result<(), defguard_wireguard_rs::error::WireguardInterfaceError> {
        self.backend.configure_peer(peer)
    }

    fn remove_peer(
        &self,
        peer_pubkey: &Key,
    ) -> Result<(), defguard_wireguard_rs::error::WireguardInterfaceError> {
        self.backend.remove_peer(peer_pubkey)
    }

    fn read_interface_data(
        &self,
    ) -> Result<
        defguard_wireguard_rs::host::Host,
        defguard_wireguard_rs::error::WireguardInterfaceError,
    > {
        self.backend.read_interface_data()
    }

    fn configure_dns(
        &self,
        dns: &[IpAddr],
        search_domains: &[&str],
    ) -> Result<(), defguard_wireguard_rs::error::WireguardInterfaceError> {
        self.backend.configure_dns(dns, search_domains)
    }
}

#[derive(Clone)]
pub struct WireguardGatewayData {
    config: WireguardConfig,
    keypair: Arc<KeyPair>,
    peer_tx: Sender<PeerControlRequest>,
}

impl WireguardGatewayData {
    pub fn new(
        config: WireguardConfig,
        keypair: Arc<KeyPair>,
    ) -> (Self, Receiver<PeerControlRequest>) {
        let (peer_tx, peer_rx) = mpsc::channel(CONTROL_CHANNEL_SIZE);
        (
            WireguardGatewayData {
                config,
                keypair,
                peer_tx,
            },
            peer_rx,
        )
    }

    pub fn config(&self) -> WireguardConfig {
        self.config
    }

    pub fn keypair(&self) -> &Arc<KeyPair> {
        &self.keypair
    }

    pub fn peer_tx(&self) -> &Sender<PeerControlRequest> {
        &self.peer_tx
    }
}

pub struct WireguardData {
    pub inner: WireguardGatewayData,
    pub peer_rx: Receiver<PeerControlRequest>,
    pub use_userspace: bool,
}

/// Start wireguard device
#[cfg(target_os = "linux")]
pub async fn start_wireguard(
    ecash_manager: Arc<dyn nym_credential_verification::ecash::traits::EcashManager + Send + Sync>,
    metrics: nym_node_metrics::NymNodeMetrics,
    peers: Vec<Peer>,
    upgrade_mode_status: nym_credential_verification::upgrade_mode::UpgradeModeStatus,
    shutdown_tracker: nym_task::ShutdownTracker,
    wireguard_data: WireguardData,
    use_userspace: bool,
) -> Result<std::sync::Arc<WgApiWrapper>, Box<dyn std::error::Error + Send + Sync + 'static>> {
    use base64::{Engine, prelude::BASE64_STANDARD};
    use ip_network::IpNetwork;
    use peer_controller::PeerController;
    use std::collections::HashMap;
    use tokio::sync::RwLock;
    use tracing::{info, warn};

    let ifname = String::from(WG_TUN_BASE_NAME);
    info!(
        "Initializing WireGuard interface '{}' with use_userspace={}",
        ifname, use_userspace
    );
    let mut peer_bandwidth_managers = HashMap::with_capacity(peers.len());
    let mut good_peers = Vec::with_capacity(peers.len());

    for peer in peers.into_iter() {
        let bandwidth_manager = match PeerController::generate_bandwidth_manager(
            ecash_manager.storage(),
            &peer.public_key,
        )
        .await
        {
            Ok(manager) => manager,
            Err(Error::MissingClientBandwidthEntry) => {
                // Left over from an unclean shutdown: the peer and its bandwidth
                // entry are supposed to be written together, but a crash between
                // the two writes can leave one without the other. Previously this
                // aborted the whole function via `?`, crashing the entire node
                // over a single corrupted client record. Remove the orphaned
                // record and continue starting up with the rest of the peers,
                // matching how build_wireguard_peers_and_networks already handles
                // a different persisted-peer corruption case (empty allowed_ips).
                let peer_identity = &peer.public_key;
                warn!(
                    "Peer {peer_identity} is missing its wireguard peer or bandwidth storage \
                     entry (likely left over from an unclean shutdown). Removing it and \
                     continuing startup instead of failing the whole node."
                );
                ecash_manager
                    .storage()
                    .remove_wireguard_peer(&peer_identity.to_string())
                    .await?;
                continue;
            }
            Err(e) => return Err(e.into()),
        };

        let bandwidth_manager = peer_handle::SharedBandwidthStorageManager::new(
            Arc::new(RwLock::new(bandwidth_manager)),
            peer.allowed_ips.clone(),
        );
        peer_bandwidth_managers.insert(peer.public_key.clone(), (bandwidth_manager, peer.clone()));
        good_peers.push(peer);
    }
    let peers = good_peers;

    // Initialize IP pool from configuration
    info!("Initializing IP pool for WireGuard peer allocation");
    let mut ip_pool = IpPool::new(
        wireguard_data.inner.config().private_ipv4,
        wireguard_data.inner.config().private_network_prefix_v4,
        wireguard_data.inner.config().private_ipv6,
        wireguard_data.inner.config().private_network_prefix_v6,
    )?;

    // Mark existing peer IPs as used in the pool
    for peer in &peers {
        if let Some(ip_pair) = crate::ip_pool::allocated_ip_pair(&peer.allowed_ips) {
            ip_pool.mark_used(ip_pair)?;
        }
    }

    let interface_config = InterfaceConfiguration {
        name: ifname.clone(),
        prvkey: BASE64_STANDARD.encode(wireguard_data.inner.keypair().private_key().to_bytes()),
        addresses: vec![IpAddrMask::host(IpAddr::from(
            wireguard_data.inner.config().private_ipv4,
        ))],
        port: wireguard_data.inner.config().announced_tunnel_port,
        peers,
        mtu: None,
    };
    let mut wg_api = WgApiWrapper::new(&ifname, use_userspace, &interface_config)?;
    wg_api.create_interface()?;
    info!(
        "attempting to configure wireguard interface '{ifname}': addresses=[{}], port={}",
        interface_config
            .addresses
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>()
            .join(", "),
        interface_config.port
    );

    info!("Configuring WireGuard interface...");
    wg_api
        .configure_interface(&interface_config)
        .inspect_err(|e| tracing::error!("Failed to configure WireGuard interface: {:?}", e))?;

    info!("Adding IPv6 address to interface...");
    std::process::Command::new("ip")
        .args([
            "-6",
            "addr",
            "add",
            &format!(
                "{}/{}",
                wireguard_data.inner.config().private_ipv6,
                wireguard_data.inner.config().private_network_prefix_v6
            ),
            "dev",
            (&ifname),
        ])
        .output()
        .inspect_err(|e| tracing::error!("Failed to add IPv6 address: {:?}", e))?;

    // Use a dummy peer to create routing rule for the entire network space
    let mut catch_all_peer = Peer::new(Key::new([0; 32]));
    let network_v4 = IpNetwork::new_truncate(
        wireguard_data.inner.config().private_ipv4,
        wireguard_data.inner.config().private_network_prefix_v4,
    )?;
    let network_v6 = IpNetwork::new_truncate(
        wireguard_data.inner.config().private_ipv6,
        wireguard_data.inner.config().private_network_prefix_v6,
    )?;
    catch_all_peer.set_allowed_ips(vec![
        IpAddrMask::new(network_v4.network_address(), network_v4.netmask()),
        IpAddrMask::new(network_v6.network_address(), network_v6.netmask()),
    ]);
    wg_api.configure_peer_routing(&[catch_all_peer])?;

    let host = wg_api.read_interface_data()?;

    let wg_api = std::sync::Arc::new(wg_api);
    let mut controller = PeerController::new(
        ecash_manager,
        metrics,
        ip_pool,
        wg_api.clone(),
        host,
        peer_bandwidth_managers,
        wireguard_data.inner.peer_tx.clone(),
        wireguard_data.peer_rx,
        upgrade_mode_status,
        shutdown_tracker.clone(),
    );
    shutdown_tracker.spawn(async move { controller.run().await });

    Ok(wg_api)
}

#[cfg(test)]
// unimplemented and unwraps are fine in test code
#[allow(clippy::unimplemented)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use defguard_wireguard_rs::host::Host;
    use std::sync::Mutex;

    /// Records the backend calls made by `Drop`. Only the two calls it is expected to make are
    /// implemented, so any other call panics and fails the test.
    struct RecordingWgApi {
        calls: Arc<Mutex<Vec<String>>>,
    }

    impl WireguardInterfaceApi for RecordingWgApi {
        fn create_interface(&mut self) -> Result<(), WireguardInterfaceError> {
            unimplemented!()
        }

        fn assign_address(&self, _address: &IpAddrMask) -> Result<(), WireguardInterfaceError> {
            unimplemented!()
        }

        fn configure_peer_routing(&self, _peers: &[Peer]) -> Result<(), WireguardInterfaceError> {
            unimplemented!()
        }

        fn configure_interface(
            &self,
            config: &InterfaceConfiguration,
        ) -> Result<(), WireguardInterfaceError> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("configure_interface({} peers)", config.peers.len()));
            Ok(())
        }

        #[cfg(not(windows))]
        fn remove_interface(&self) -> Result<(), WireguardInterfaceError> {
            self.calls.lock().unwrap().push("remove_interface".into());
            Ok(())
        }

        #[cfg(windows)]
        fn remove_interface(&mut self) -> Result<(), WireguardInterfaceError> {
            self.calls.lock().unwrap().push("remove_interface".into());
            Ok(())
        }

        fn configure_peer(&self, _peer: &Peer) -> Result<(), WireguardInterfaceError> {
            unimplemented!()
        }

        fn remove_peer(&self, _peer_pubkey: &Key) -> Result<(), WireguardInterfaceError> {
            unimplemented!()
        }

        fn read_interface_data(&self) -> Result<Host, WireguardInterfaceError> {
            unimplemented!()
        }

        fn configure_dns(
            &self,
            _dns: &[IpAddr],
            _search_domains: &[&str],
        ) -> Result<(), WireguardInterfaceError> {
            unimplemented!()
        }
    }

    /// Proves the shutdown stays off the per-peer `synchronize_rcu` path: the interface is
    /// reconfigured with zero peers (even though the wrapper was built from a config with peers)
    /// before it is removed, and nothing else is called.
    #[test]
    fn drop_removes_all_peers_before_removing_interface() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let config = InterfaceConfiguration {
            name: "wgtest".into(),
            prvkey: String::new(),
            addresses: Vec::new(),
            port: 0,
            peers: vec![Peer::new(Key::new([1; 32]))],
            mtu: None,
        };
        let backend = RecordingWgApi {
            calls: calls.clone(),
        };

        drop(WgApiWrapper::with_backend(Box::new(backend), &config));

        assert_eq!(
            *calls.lock().unwrap(),
            ["configure_interface(0 peers)", "remove_interface"]
        );
    }
}
