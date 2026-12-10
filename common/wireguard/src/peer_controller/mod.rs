// Copyright 2024 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

pub use crate::ip_pool::IpPair;
use crate::ip_pool::allocated_ip_pair;
use crate::{
    IpPool,
    error::{Error, Result},
    peer_handle::SharedBandwidthStorageManager,
};
use crate::{peer_handle::PeerHandle, peer_storage_manager::CachedPeerManager};
use defguard_wireguard_rs::{
    WireguardInterfaceApi,
    host::{Host, Peer},
    key::Key,
};
use futures::channel::oneshot;
use nym_credential_verification::upgrade_mode::UpgradeModeStatus;
use nym_credential_verification::{
    BandwidthFlushingBehaviourConfig, ClientBandwidth, CredentialVerifier, TicketVerifier,
    bandwidth_storage_manager::BandwidthStorageManager, ecash::traits::EcashManager,
};
use nym_credentials_interface::CredentialSpendingData;
use nym_gateway_requests::models::CredentialSpendingRequest;
use nym_gateway_storage::traits::BandwidthGatewayStorage;
use nym_node_metrics::NymNodeMetrics;
use nym_node_metrics::prometheus_wrapper::{PROMETHEUS_METRICS, PrometheusMetric};
use nym_task::{ShutdownToken, ShutdownTracker};
use nym_wireguard_types::{
    DEFAULT_IP_CLEANUP_INTERVAL, DEFAULT_IP_STALE_AGE, DEFAULT_PEER_TIMEOUT_CHECK,
};
use std::{collections::HashMap, sync::Arc};
use std::{
    net::IpAddr,
    time::{Duration, SystemTime},
};
use tokio::sync::{RwLock, mpsc};
use tokio_stream::{StreamExt, wrappers::IntervalStream};
use tracing::{debug, error, info, trace};

#[cfg(feature = "mock")]
pub mod mock;

/// Registration data for a new peer (without pre-allocated IPs)
#[derive(Debug, Clone)]
pub struct PeerRegistrationData {
    pub public_key: Key,
    pub preshared_key: Key,
    // pub endpoint: Option<SocketAddr>,
    // pub persistent_keepalive_interval: Option<u16>,
}

impl PeerRegistrationData {
    pub fn new(public_key: Key, psk: Key) -> Self {
        Self {
            public_key,
            preshared_key: psk,
            // endpoint: None,
            // persistent_keepalive_interval: None,
        }
    }
    //
    // pub fn with_endpoint(mut self, endpoint: SocketAddr) -> Self {
    //     self.endpoint = Some(endpoint);
    //     self
    // }
    //
    // pub fn with_keepalive(mut self, interval: u16) -> Self {
    //     self.persistent_keepalive_interval = Some(interval);
    //     self
    // }
}

pub enum PeerControlRequest {
    /// Add a peer with pre-allocated IPs (for backwards compatibility)
    AddPeer {
        peer: Peer,
        response_tx: oneshot::Sender<AddPeerControlResponse>,
    },
    /// Update PSK for an existing peer, without changing its IP allocation
    UpdatePeerPsk {
        peer_key: Key,
        psk: Key,
        response_tx: oneshot::Sender<UpdatePeerPskControlResponse>,
    },
    /// Attempt to allocate an IP pair from the pool
    PreAllocateIpPair {
        response_tx: oneshot::Sender<AllocatePeerControlResponse>,
    },
    /// Attempt to return an IP pair back to the pool
    ReleaseIpPair {
        response_tx: oneshot::Sender<ReleaseIpPairControlResponse>,
        ip_pair: IpPair,
    },
    RemovePeer {
        key: Key,
        response_tx: oneshot::Sender<RemovePeerControlResponse>,
    },
    QueryPeer {
        key: Key,
        response_tx: oneshot::Sender<QueryPeerControlResponse>,
    },
    CheckActivePeer {
        key: Key,
        response_tx: oneshot::Sender<CheckActivePeerResponse>,
    },
    GetClientBandwidthByKey {
        key: Key,
        response_tx: oneshot::Sender<GetClientBandwidthControlResponse>,
    },
    GetClientBandwidthByIp {
        ip: IpAddr,
        response_tx: oneshot::Sender<GetClientBandwidthControlResponse>,
    },
    GetVerifierByKey {
        key: Key,
        credential: Box<CredentialSpendingData>,
        response_tx: oneshot::Sender<QueryVerifierControlResponse>,
    },
    GetVerifierByIp {
        ip: IpAddr,
        credential: Box<CredentialSpendingData>,
        response_tx: oneshot::Sender<QueryVerifierControlResponse>,
    },
}

pub type AddPeerControlResponse = Result<()>;
pub type UpdatePeerPskControlResponse = Result<()>;
pub type AllocatePeerControlResponse = Result<IpPair>;
pub type ReleaseIpPairControlResponse = Result<()>;
pub type RemovePeerControlResponse = Result<()>;
pub type QueryPeerControlResponse = Result<Option<Peer>>;
pub type CheckActivePeerResponse = Result<bool>;
pub type GetClientBandwidthControlResponse = Result<ClientBandwidth>;
pub type QueryVerifierControlResponse = Result<Box<dyn TicketVerifier + Send + Sync>>;

pub struct PeerController {
    ecash_verifier: Arc<dyn EcashManager + Send + Sync>,

    // we have "all" metrics of a node, but they're behind a single Arc pointer,
    // so the overhead is minimal
    metrics: NymNodeMetrics,

    // IP address pool for peer allocation
    ip_pool: IpPool,

    // used to receive commands from individual handles too
    request_tx: mpsc::Sender<PeerControlRequest>,
    request_rx: mpsc::Receiver<PeerControlRequest>,
    wg_api: Arc<dyn WireguardInterfaceApi + Send + Sync>,
    host_information: Arc<RwLock<Host>>,
    bw_storage_managers: HashMap<Key, SharedBandwidthStorageManager>,
    timeout_check_interval: IntervalStream,
    ip_cleanup_interval: IntervalStream,

    /// Flag indicating whether the system is undergoing an upgrade and thus peers shouldn't be getting
    /// their bandwidth metered.
    upgrade_mode: UpgradeModeStatus,

    /// Peer handles are spawned on this tracker so that shutdown waits for their final storage sync.
    shutdown_tracker: ShutdownTracker,
    shutdown_token: ShutdownToken,
}

impl PeerController {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        ecash_verifier: Arc<dyn EcashManager + Send + Sync>,
        metrics: NymNodeMetrics,
        ip_pool: IpPool,
        wg_api: Arc<dyn WireguardInterfaceApi + Send + Sync>,
        initial_host_information: Host,
        bw_storage_managers: HashMap<Key, (SharedBandwidthStorageManager, Peer)>,
        request_tx: mpsc::Sender<PeerControlRequest>,
        request_rx: mpsc::Receiver<PeerControlRequest>,
        upgrade_mode: UpgradeModeStatus,
        shutdown_tracker: ShutdownTracker,
    ) -> Self {
        let timeout_check_interval =
            IntervalStream::new(tokio::time::interval(DEFAULT_PEER_TIMEOUT_CHECK));
        let ip_cleanup_interval =
            IntervalStream::new(tokio::time::interval(DEFAULT_IP_CLEANUP_INTERVAL));
        let host_information = Arc::new(RwLock::new(initial_host_information));
        let shutdown_token = shutdown_tracker.clone_shutdown_token();
        for (public_key, (bandwidth_storage_manager, peer)) in bw_storage_managers.iter() {
            let cached_peer_manager = CachedPeerManager::new(peer);
            let mut handle = PeerHandle::new(
                public_key.clone(),
                host_information.clone(),
                cached_peer_manager,
                bandwidth_storage_manager.clone(),
                request_tx.clone(),
                upgrade_mode.clone(),
                &shutdown_token,
            );
            let public_key = public_key.clone();
            shutdown_tracker.spawn(async move {
                handle.run().await;
                debug!("Peer handle shut down for {public_key}");
            });
        }
        let bw_storage_managers = bw_storage_managers
            .into_iter()
            .map(|(k, (m, _))| (k, m))
            .collect();

        PeerController {
            ecash_verifier,
            metrics,
            ip_pool,
            wg_api,
            host_information,
            bw_storage_managers,
            request_tx,
            request_rx,
            timeout_check_interval,
            ip_cleanup_interval,
            upgrade_mode,
            shutdown_tracker,
            shutdown_token,
        }
    }

    // Function that should be used for peer removal, to handle both storage and kernel interaction
    pub async fn remove_peer(&mut self, key: &Key) -> Result<()> {
        nym_metrics::inc!("wg_peer_removal_attempts");

        self.ecash_verifier
            .storage()
            .remove_wireguard_peer(&key.to_string())
            .await?;

        if let Err(err) = self.wg_api.remove_peer(key) {
            nym_metrics::inc!("wg_peer_removal_failed");
            error!(
                "Wireguard peer could not be removed from wireguard kernel module. Process should be restarted so that the interface is reset."
            );
            return Err(err.into());
        }
        nym_metrics::inc!("wg_peer_removal_success");

        // only now does the kernel no longer route the pair, so only now can it be handed out again;
        // the bandwidth manager carries the allowed ips, and the storage row is already gone
        if let Some(bandwidth_manager) = self.bw_storage_managers.remove(key)
            && let Some(ip_pair) = allocated_ip_pair(bandwidth_manager.allowed_ips())
        {
            self.ip_pool.release(ip_pair)
        }
        Ok(())
    }

    pub async fn generate_bandwidth_manager(
        storage: Arc<dyn BandwidthGatewayStorage + Send + Sync>,
        public_key: &Key,
    ) -> Result<BandwidthStorageManager> {
        let client_id = storage
            .get_wireguard_peer(&public_key.to_string())
            .await?
            .ok_or(Error::MissingClientBandwidthEntry)?
            .client_id;

        let bandwidth = storage
            .get_available_bandwidth(client_id)
            .await?
            .ok_or(Error::MissingClientBandwidthEntry)?;

        Ok(BandwidthStorageManager::new(
            storage,
            ClientBandwidth::new(bandwidth.into()),
            client_id,
            BandwidthFlushingBehaviourConfig::default(),
            true,
        ))
    }

    async fn handle_add_request(&mut self, peer: &Peer) -> Result<()> {
        // observation will get automatically added once dropped
        let _metric_timer =
            PROMETHEUS_METRICS.start_timer(PrometheusMetric::WireguardDefguardPeerCreation);

        nym_metrics::inc!("wg_peer_addition_attempts");

        // confirm ip allocation so that it wouldn't be released for as long as the peer exists
        let Some(ip_pair) = allocated_ip_pair(&peer.allowed_ips) else {
            return Err(Error::Internal(
                "could not determine ip pair allocated to the peer".to_string(),
            ));
        };

        // Try to configure WireGuard peer
        if let Err(e) = self.wg_api.configure_peer(peer) {
            nym_metrics::inc!("wg_peer_addition_failed");
            nym_metrics::inc!("wg_config_errors_total");
            return Err(e.into());
        }

        let bandwidth_storage_manager = SharedBandwidthStorageManager::new(
            Arc::new(RwLock::new(
                Self::generate_bandwidth_manager(self.ecash_verifier.storage(), &peer.public_key)
                    .await?,
            )),
            peer.allowed_ips.clone(),
        );
        let cached_peer_manager = CachedPeerManager::new(peer);
        let mut handle = PeerHandle::new(
            peer.public_key.clone(),
            self.host_information.clone(),
            cached_peer_manager,
            bandwidth_storage_manager.clone(),
            self.request_tx.clone(),
            self.upgrade_mode.clone(),
            &self.shutdown_token,
        );
        self.bw_storage_managers
            .insert(peer.public_key.clone(), bandwidth_storage_manager);
        // try to immediately update the host information, to eliminate races
        if let Ok(host_information) = self.wg_api.read_interface_data() {
            *self.host_information.write().await = host_information;
        }
        let public_key = peer.public_key.clone();

        self.ip_pool.confirm_allocation(ip_pair)?;

        self.shutdown_tracker.spawn(async move {
            handle.run().await;
            debug!("Peer handle shut down for {public_key}");
        });

        nym_metrics::inc!("wg_peer_addition_success");
        Ok(())
    }

    async fn handle_update_peer_psk_request(&mut self, peer_key: &Key, psk: Key) -> Result<()> {
        // observation will get automatically added once dropped
        let _metric_timer =
            PROMETHEUS_METRICS.start_timer(PrometheusMetric::WireguardDefguardPeerPskUpdate);

        nym_metrics::inc!("wg_peer_update_psk_attempts");

        let Ok(Some(mut peer)) = self.handle_query_peer_by_key(peer_key).await else {
            return Ok(());
        };
        let encoded_psk = psk.to_lower_hex();
        peer.preshared_key = Some(psk);

        // Account for bandwidth used so far *before* reconfiguring: `configure_peer`
        // isn't guaranteed to preserve the kernel rx/tx counters, so fold the
        // accrued bytes into the metrics first to avoid losing them on a reset.
        if let Ok(host) = self.wg_api.read_interface_data() {
            self.update_metrics(&host).await;
            *self.host_information.write().await = host;
        }

        // Try to update WireGuard peer
        if let Err(e) = self.wg_api.configure_peer(&peer) {
            nym_metrics::inc!("wg_peer_update_psk_failed");
            nym_metrics::inc!("wg_config_errors_total");
            return Err(e.into());
        };

        // Persist the new PSK to disk so it survives a restart. Kernel-first: a
        // failure here leaves the live session working, only risking drift on restart.
        self.ecash_verifier
            .storage()
            .update_peer_psk(&peer_key.to_string(), Some(&encoded_psk))
            .await?;

        // Refresh again so the cached host information reflects the post-update state
        if let Ok(host) = self.wg_api.read_interface_data() {
            *self.host_information.write().await = host;
        }

        nym_metrics::inc!("wg_peer_update_psk_success");
        Ok(())
    }

    /// Allocate IP pair from pool for a new peer registration
    ///
    /// This only allocates IPs - the caller must handle database storage and
    /// then call AddPeer with a complete Peer struct.
    fn handle_ip_allocation_request(&mut self) -> Result<IpPair> {
        nym_metrics::inc!("wg_ip_allocation_attempts");

        // Allocate IP pair from pool
        let ip_pair = self.ip_pool.pre_allocate()?;

        nym_metrics::inc!("wg_ip_allocation_success");
        tracing::debug!("Allocated IP pair: {ip_pair}");

        Ok(ip_pair)
    }

    /// Return IP pair back to the pool
    fn handle_ip_release(&mut self, ip_pair: IpPair) {
        self.ip_pool.release(ip_pair)
    }

    async fn ip_to_key(&self, ip: IpAddr) -> Result<Option<Key>> {
        Ok(self
            .bw_storage_managers
            .iter()
            .find_map(|(key, bw_manager)| {
                bw_manager
                    .allowed_ips()
                    .iter()
                    .find(|ip_mask| ip_mask.address == ip)
                    .and(Some(key.clone()))
            }))
    }

    async fn handle_query_peer_by_key(&self, key: &Key) -> Result<Option<Peer>> {
        Ok(self
            .ecash_verifier
            .storage()
            .get_wireguard_peer(&key.to_string())
            .await?
            .map(Peer::try_from)
            .transpose()?)
    }

    async fn handle_get_client_bandwidth_by_key(&self, key: &Key) -> Result<ClientBandwidth> {
        let bandwidth_storage_manager = self
            .bw_storage_managers
            .get(key)
            .ok_or(Error::MissingClientBandwidthEntry)?;

        Ok(bandwidth_storage_manager
            .inner()
            .read()
            .await
            .client_bandwidth())
    }

    fn check_active_peer(&self, key: Key) -> Result<bool> {
        // peer is active as long as we still have an entry inside the bandwidth storage manager,
        // as it is removed upon peer removal
        Ok(self.bw_storage_managers.contains_key(&key))
    }

    async fn handle_get_client_bandwidth_by_ip(&self, ip: IpAddr) -> Result<ClientBandwidth> {
        let Some(key) = self.ip_to_key(ip).await? else {
            return Err(Error::MissingClientKernelEntry(ip.to_string()));
        };

        self.handle_get_client_bandwidth_by_key(&key).await
    }

    async fn handle_query_verifier_by_key(
        &self,
        key: &Key,
        credential: CredentialSpendingData,
    ) -> Result<Box<dyn TicketVerifier + Send + Sync>> {
        let storage = self.ecash_verifier.storage();
        let client_id = storage
            .get_wireguard_peer(&key.to_string())
            .await?
            .ok_or(Error::MissingClientBandwidthEntry)?
            .client_id;
        let Some(bandwidth_storage_manager) = self.bw_storage_managers.get(key) else {
            return Err(Error::MissingClientBandwidthEntry);
        };
        let client_bandwidth = bandwidth_storage_manager
            .inner()
            .read()
            .await
            .client_bandwidth();
        let verifier = CredentialVerifier::new(
            CredentialSpendingRequest::new(credential),
            self.ecash_verifier.clone(),
            BandwidthStorageManager::new(
                storage,
                client_bandwidth,
                client_id,
                BandwidthFlushingBehaviourConfig::default(),
                true,
            ),
        );
        Ok(Box::new(verifier))
    }

    async fn handle_query_verifier_by_ip(
        &self,
        ip: IpAddr,
        credential: CredentialSpendingData,
    ) -> Result<Box<dyn TicketVerifier + Send + Sync>> {
        let Some(key) = self.ip_to_key(ip).await? else {
            return Err(Error::MissingClientKernelEntry(ip.to_string()));
        };

        self.handle_query_verifier_by_key(&key, credential).await
    }

    async fn update_metrics(&self, new_host: &Host) {
        let now = SystemTime::now();
        const ACTIVITY_THRESHOLD: Duration = Duration::from_secs(180);

        let old_host = self.host_information.read().await;

        let total_peers = new_host.peers.len();
        let mut active_peers = 0;
        let mut new_rx = 0;
        let mut new_tx = 0;

        for (peer_key, peer) in new_host.peers.iter() {
            match old_host.peers.get(peer_key) {
                // only consider pre-existing peers for the purposes of bandwidth accounting,
                // so that the value would always be increasing.
                Some(prior) => {
                    // 1. determine bandwidth changes
                    let delta_rx = peer.rx_bytes.saturating_sub(prior.rx_bytes);
                    let delta_tx = peer.tx_bytes.saturating_sub(prior.tx_bytes);

                    new_rx += delta_rx;
                    new_tx += delta_tx;

                    // 2. attempt to determine if the peer is still active

                    // 2.1. if there were bytes sent and received on the link since last it was called,
                    // the peer is definitely still active
                    if delta_rx > 0 && delta_tx > 0 {
                        active_peers += 1;
                        continue;
                    }

                    // 2.2. otherwise attempt to look at time since last handshake -
                    // if no handshake occurred in the last 3min, we assume the connection might be dead
                    let Some(last_handshake) = peer.last_handshake else {
                        continue;
                    };
                    let Ok(elapsed) = now.duration_since(last_handshake) else {
                        continue;
                    };
                    if elapsed < ACTIVITY_THRESHOLD {
                        active_peers += 1;
                    }
                }
                None => {
                    // if it's a brand-new peer, and it hasn't repeated the handshake in the last 3 min,
                    // we assume the connection might be dead
                    let Some(last_handshake) = peer.last_handshake else {
                        continue;
                    };
                    let Ok(elapsed) = now.duration_since(last_handshake) else {
                        continue;
                    };
                    if elapsed < ACTIVITY_THRESHOLD {
                        active_peers += 1;
                    }
                }
            }
        }

        #[allow(clippy::expect_used)]
        self.metrics.wireguard.update(
            // if the conversion fails it means we're running not running on a 64bit system
            // and that's a reason enough for this failure.
            new_rx.try_into().expect(
                "failed to convert bytes from u64 to usize - are you running on non 64bit system?",
            ),
            new_tx.try_into().expect(
                "failed to convert bytes from u64 to usize - are you running on non 64bit system?",
            ),
            total_peers,
            active_peers,
        );
    }

    async fn handle_peer_control_request(&mut self, msg: PeerControlRequest) {
        match msg {
            PeerControlRequest::AddPeer { peer, response_tx } => {
                response_tx.send(self.handle_add_request(&peer).await).ok();
            }
            PeerControlRequest::UpdatePeerPsk {
                peer_key,
                psk,
                response_tx,
            } => {
                response_tx
                    .send(self.handle_update_peer_psk_request(&peer_key, psk).await)
                    .ok();
            }
            PeerControlRequest::PreAllocateIpPair { response_tx } => {
                response_tx.send(self.handle_ip_allocation_request()).ok();
            }
            PeerControlRequest::ReleaseIpPair {
                response_tx,
                ip_pair,
            } => {
                self.handle_ip_release(ip_pair);
                response_tx.send(Ok(())).ok();
            }
            PeerControlRequest::RemovePeer { key, response_tx } => {
                response_tx.send(self.remove_peer(&key).await).ok();
            }
            PeerControlRequest::QueryPeer { key, response_tx } => {
                response_tx
                    .send(self.handle_query_peer_by_key(&key).await)
                    .ok();
            }
            PeerControlRequest::GetClientBandwidthByKey { key, response_tx } => {
                response_tx
                    .send(self.handle_get_client_bandwidth_by_key(&key).await)
                    .ok();
            }
            PeerControlRequest::GetClientBandwidthByIp { ip, response_tx } => {
                response_tx
                    .send(self.handle_get_client_bandwidth_by_ip(ip).await)
                    .ok();
            }
            PeerControlRequest::GetVerifierByKey {
                key,
                credential,
                response_tx,
            } => {
                response_tx
                    .send(self.handle_query_verifier_by_key(&key, *credential).await)
                    .ok();
            }
            PeerControlRequest::GetVerifierByIp {
                ip,
                credential,
                response_tx,
            } => {
                response_tx
                    .send(self.handle_query_verifier_by_ip(ip, *credential).await)
                    .ok();
            }
            PeerControlRequest::CheckActivePeer { key, response_tx } => {
                response_tx.send(self.check_active_peer(key)).ok();
            }
        }
    }

    pub async fn run(&mut self) {
        info!("started wireguard peer controller");
        loop {
            tokio::select! {
                _ = self.timeout_check_interval.next() => {
                    let Ok(host) = self.wg_api.read_interface_data() else {
                        error!("Can't read wireguard kernel data");
                        continue;
                    };
                    self.update_metrics(&host).await;

                    *self.host_information.write().await = host;
                }
                _ = self.ip_cleanup_interval.next() => {
                    // Periodically cleanup stale IP allocations
                    let freed = self.ip_pool.cleanup_stale(DEFAULT_IP_STALE_AGE);
                    if freed > 0 {
                        nym_metrics::inc_by!("wg_stale_ips_cleaned", freed as u64);
                        info!("Cleaned up {} stale IP allocations", freed);
                    }
                }
                _ = self.shutdown_token.cancelled() => {
                    trace!("PeerController handler: Received shutdown");
                    break;
                }
                msg = self.request_rx.recv() => {
                    match msg {
                        Some(request) => self.handle_peer_control_request(request).await,
                        None => {
                            trace!("PeerController [main loop]: stopping since channel closed");
                            break;
                        }
                    }
                }
            }
        }
    }
}

#[cfg(feature = "mock")]
#[derive(Default)]
struct MockWgApi {
    peers: std::sync::RwLock<HashMap<Key, Peer>>,
    /// While set, every peer removal fails as a kernel refusal would.
    refuse_removals: std::sync::atomic::AtomicBool,
}

#[cfg(all(test, feature = "mock"))]
impl MockWgApi {
    fn set_refuse_removals(&self, refuse: bool) {
        self.refuse_removals
            .store(refuse, std::sync::atomic::Ordering::Release);
    }
}

#[cfg(feature = "mock")]
// unwraps, etc. are fine in test code
#[allow(clippy::unwrap_used)]
#[allow(clippy::todo)]
impl WireguardInterfaceApi for MockWgApi {
    fn create_interface(
        &mut self,
    ) -> std::result::Result<(), defguard_wireguard_rs::error::WireguardInterfaceError> {
        todo!()
    }

    fn assign_address(
        &self,
        _address: &defguard_wireguard_rs::net::IpAddrMask,
    ) -> std::result::Result<(), defguard_wireguard_rs::error::WireguardInterfaceError> {
        todo!()
    }

    fn configure_peer_routing(
        &self,
        _peers: &[Peer],
    ) -> std::result::Result<(), defguard_wireguard_rs::error::WireguardInterfaceError> {
        todo!()
    }

    fn configure_interface(
        &self,
        _config: &defguard_wireguard_rs::InterfaceConfiguration,
    ) -> std::result::Result<(), defguard_wireguard_rs::error::WireguardInterfaceError> {
        todo!()
    }

    #[cfg(not(windows))]
    fn remove_interface(
        &self,
    ) -> std::result::Result<(), defguard_wireguard_rs::error::WireguardInterfaceError> {
        todo!()
    }

    #[cfg(windows)]
    fn remove_interface(
        &mut self,
    ) -> std::result::Result<(), defguard_wireguard_rs::error::WireguardInterfaceError> {
        todo!()
    }

    fn configure_peer(
        &self,
        peer: &Peer,
    ) -> std::result::Result<(), defguard_wireguard_rs::error::WireguardInterfaceError> {
        self.peers
            .write()
            .unwrap()
            .insert(peer.public_key.clone(), peer.clone());
        Ok(())
    }

    fn remove_peer(
        &self,
        peer_pubkey: &Key,
    ) -> std::result::Result<(), defguard_wireguard_rs::error::WireguardInterfaceError> {
        if self
            .refuse_removals
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Err(
                defguard_wireguard_rs::error::WireguardInterfaceError::NetlinkError(
                    "mock refused the removal".to_string(),
                ),
            );
        }
        self.peers.write().unwrap().remove(peer_pubkey);
        Ok(())
    }

    fn read_interface_data(
        &self,
    ) -> std::result::Result<Host, defguard_wireguard_rs::error::WireguardInterfaceError> {
        let mut host = Host::default();
        host.peers = self.peers.read().unwrap().clone();
        Ok(host)
    }

    fn configure_dns(
        &self,
        _dns: &[std::net::IpAddr],
        _search_domains: &[&str],
    ) -> std::result::Result<(), defguard_wireguard_rs::error::WireguardInterfaceError> {
        todo!()
    }
}

#[cfg(feature = "mock")]
fn mock_controller(
    request_tx: mpsc::Sender<PeerControlRequest>,
    request_rx: mpsc::Receiver<PeerControlRequest>,
) -> (
    PeerController,
    Arc<MockWgApi>,
    Arc<RwLock<nym_gateway_storage::traits::mock::MockGatewayStorage>>,
    nym_task::ShutdownManager,
) {
    use std::net::{Ipv4Addr, Ipv6Addr};
    use std::sync::Arc;

    let storage = Arc::new(RwLock::new(
        nym_gateway_storage::traits::mock::MockGatewayStorage::default(),
    ));
    let ecash_manager = Arc::new(nym_credential_verification::ecash::MockEcashManager::new(
        storage.clone(),
    ));
    let wg_api = Arc::new(MockWgApi::default());

    // Create IP pool for testing
    #[allow(clippy::expect_used)]
    let ip_pool = IpPool::new(
        Ipv4Addr::new(10, 0, 0, 0),
        24,
        Ipv6Addr::new(0xfd00, 0, 0, 0, 0, 0, 0, 0),
        112,
    )
    .expect("Failed to create IP pool for testing");

    let shutdown_manager = nym_task::ShutdownManager::empty_mock();
    let peer_controller = PeerController::new(
        ecash_manager,
        Default::default(),
        ip_pool,
        wg_api.clone(),
        Default::default(),
        Default::default(),
        request_tx,
        request_rx,
        UpgradeModeStatus::default(),
        shutdown_manager.shutdown_tracker_owned(),
    );

    (peer_controller, wg_api, storage, shutdown_manager)
}

#[cfg(feature = "mock")]
pub fn start_controller(
    request_tx: mpsc::Sender<PeerControlRequest>,
    request_rx: mpsc::Receiver<PeerControlRequest>,
) -> (
    Arc<RwLock<nym_gateway_storage::traits::mock::MockGatewayStorage>>,
    nym_task::ShutdownManager,
) {
    let (mut peer_controller, _, storage, shutdown_manager) =
        mock_controller(request_tx, request_rx);
    shutdown_manager
        .shutdown_tracker()
        .spawn(async move { peer_controller.run().await });

    (storage, shutdown_manager)
}

#[cfg(feature = "mock")]
// unwraps are fine in test code
#[allow(clippy::unwrap_used)]
pub async fn stop_controller(mut shutdown_manager: nym_task::ShutdownManager) {
    shutdown_manager.send_cancellation();
    shutdown_manager.run_until_shutdown().await;
}

#[cfg(all(test, feature = "mock"))]
// unwraps are fine in test code
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn start_and_stop() {
        let (request_tx, request_rx) = mpsc::channel(1);
        let (_, shutdown_manager) = start_controller(request_tx.clone(), request_rx);
        stop_controller(shutdown_manager).await;
    }

    // stand in for a completed registration: ip pair allocated, rows written, peer added
    async fn add_registered_peer(
        controller: &mut PeerController,
        storage: &RwLock<nym_gateway_storage::traits::mock::MockGatewayStorage>,
    ) -> Peer {
        use defguard_wireguard_rs::net::IpAddrMask;
        use std::str::FromStr;

        let ip_pair = controller.handle_ip_allocation_request().unwrap();
        let mut peer = Peer::new(Key::new([1u8; 32]));
        peer.set_allowed_ips(vec![
            IpAddrMask::host(ip_pair.ipv4.into()),
            IpAddrMask::host(ip_pair.ipv6.into()),
        ]);
        let client_id = storage
            .insert_wireguard_peer(&peer, FromStr::from_str("entry_wireguard").unwrap())
            .await
            .unwrap();
        storage.create_bandwidth_entry(client_id).await.unwrap();

        controller.handle_add_request(&peer).await.unwrap();
        assert_eq!(1, controller.ip_pool.allocated_count());
        peer
    }

    // the storage row is deleted before the ips are released, so the release must not depend on it
    #[tokio::test]
    async fn removing_a_peer_releases_its_ip_pair() {
        let (request_tx, request_rx) = mpsc::channel(1);
        let (mut controller, _, storage, _shutdown_manager) =
            mock_controller(request_tx, request_rx);
        let peer = add_registered_peer(&mut controller, &storage).await;

        controller.remove_peer(&peer.public_key).await.unwrap();
        assert_eq!(0, controller.ip_pool.allocated_count());
    }

    // while the kernel still routes the pair it must stay reserved, or a new peer could be given it
    #[tokio::test]
    async fn failed_kernel_removal_keeps_the_ip_pair_reserved() {
        let (request_tx, request_rx) = mpsc::channel(1);
        let (mut controller, wg_api, storage, _shutdown_manager) =
            mock_controller(request_tx, request_rx);
        let peer = add_registered_peer(&mut controller, &storage).await;

        wg_api.set_refuse_removals(true);
        assert!(controller.remove_peer(&peer.public_key).await.is_err());
        assert_eq!(1, controller.ip_pool.allocated_count());
        assert!(
            controller
                .bw_storage_managers
                .contains_key(&peer.public_key)
        );

        // the handle retries; once the kernel cooperates the pair is released
        wg_api.set_refuse_removals(false);
        controller.remove_peer(&peer.public_key).await.unwrap();
        assert_eq!(0, controller.ip_pool.allocated_count());
        assert!(
            !controller
                .bw_storage_managers
                .contains_key(&peer.public_key)
        );
    }
}
