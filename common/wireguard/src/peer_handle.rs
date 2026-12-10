// Copyright 2024 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use crate::error::Error;
use crate::peer_controller::PeerControlRequest;
use crate::peer_storage_manager::{CachedPeerManager, PeerInformation};
use defguard_wireguard_rs::{host::Host, key::Key, net::IpAddrMask};
use futures::channel::oneshot;
use nym_credential_verification::OutOfBandwidthResultExt;
use nym_credential_verification::bandwidth_storage_manager::BandwidthStorageManager;
use nym_credential_verification::upgrade_mode::UpgradeModeStatus;
use nym_task::ShutdownToken;
use nym_wireguard_types::DEFAULT_PEER_TIMEOUT_CHECK;
use std::fmt::Display;
use std::sync::Arc;
use tokio::sync::{RwLock, mpsc};
use tokio_stream::{StreamExt, wrappers::IntervalStream};
use tracing::{debug, error, trace, warn};

#[derive(Clone)]
pub(crate) struct SharedBandwidthStorageManager {
    inner: Arc<RwLock<BandwidthStorageManager>>,
    allowed_ips: Vec<IpAddrMask>,
}

impl SharedBandwidthStorageManager {
    pub(crate) fn new(
        inner: Arc<RwLock<BandwidthStorageManager>>,
        allowed_ips: Vec<IpAddrMask>,
    ) -> Self {
        Self { inner, allowed_ips }
    }

    pub(crate) fn inner(&self) -> &RwLock<BandwidthStorageManager> {
        &self.inner
    }

    pub(crate) fn allowed_ips(&self) -> &[IpAddrMask] {
        &self.allowed_ips
    }
}

pub struct PeerHandle {
    public_key: Key,
    host_information: Arc<RwLock<Host>>,
    cached_peer: CachedPeerManager,
    bandwidth_storage_manager: SharedBandwidthStorageManager,
    request_tx: mpsc::Sender<PeerControlRequest>,
    timeout_check_interval: IntervalStream,

    /// Flag indicating whether the system is undergoing an upgrade and thus peers shouldn't be getting
    /// their bandwidth metered.
    upgrade_mode: UpgradeModeStatus,
    shutdown_token: ShutdownToken,
}

impl Display for PeerHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "peer {}", self.public_key)
    }
}

impl PeerHandle {
    pub(crate) fn new(
        public_key: Key,
        host_information: Arc<RwLock<Host>>,
        cached_peer: CachedPeerManager,
        bandwidth_storage_manager: SharedBandwidthStorageManager,
        request_tx: mpsc::Sender<PeerControlRequest>,
        upgrade_mode: UpgradeModeStatus,
        shutdown_token: &ShutdownToken,
    ) -> Self {
        let timeout_check_interval =
            IntervalStream::new(tokio::time::interval(DEFAULT_PEER_TIMEOUT_CHECK));
        let shutdown_token = shutdown_token.clone();
        PeerHandle {
            public_key,
            host_information,
            cached_peer,
            bandwidth_storage_manager,
            request_tx,
            timeout_check_interval,
            upgrade_mode,
            shutdown_token,
        }
    }

    async fn expired_bandwidth(&self) -> bool {
        self.bandwidth_storage_manager
            .inner
            .read()
            .await
            .expired()
            .await
    }

    /// Attempt to use the specified amount of bandwidth and update internal cache.
    /// Returns the amount of bandwidth remaining
    async fn try_use_bandwidth(&self, spent: i64) -> nym_credential_verification::Result<i64> {
        self.bandwidth_storage_manager
            .inner
            .write()
            .await
            .try_use_bandwidth(spent)
            .await
    }

    async fn remove_peer(&self) -> Result<bool, Error> {
        let (response_tx, response_rx) = oneshot::channel();
        self.request_tx
            .send(PeerControlRequest::RemovePeer {
                key: self.public_key.clone(),
                response_tx,
            })
            .await
            .map_err(|_| Error::Internal("peer controller shut down".to_string()))?;
        let success = response_rx
            .await
            .map_err(|_| Error::Internal("peer controller didn't respond".to_string()))?
            .inspect_err(|err| tracing::error!("Could not remove peer: {err:?}"))
            .is_ok();
        Ok(success)
    }

    async fn active_peer(&mut self, kernel_peer: PeerInformation) -> Result<bool, Error> {
        let Some(cached_peer) = self.cached_peer.get_peer() else {
            debug!("{self} not in storage anymore, shutting down handle");
            return Ok(false);
        };

        let spent_bandwidth = kernel_peer.consumed_kernel_bandwidth(&cached_peer);
        self.cached_peer.update(kernel_peer);

        // clients cannot obtain tickets during an upgrade, so neither expiry nor usage counts
        if self.upgrade_mode.enabled() {
            if spent_bandwidth > 0 {
                debug!("we're in upgrade mode - {self} is not going to get its bandwidth deducted");
            }
            return Ok(true);
        }

        if self.expired_bandwidth().await {
            debug!("{self} has expired bandwidth, removing it");
            return self.remove_peer_or_retry().await;
        }

        if spent_bandwidth > 0 {
            trace!("{self} has used {spent_bandwidth} of bandwidth");
            if self
                .try_use_bandwidth(spent_bandwidth)
                .await
                .is_out_of_bandwidth()
            {
                debug!("{self} is out of bandwidth, removing it");
                return self.remove_peer_or_retry().await;
            }
        }

        Ok(true)
    }

    /// Removes the peer and stops the handle; after a failed removal the handle keeps checking so it retries.
    async fn remove_peer_or_retry(&mut self) -> Result<bool, Error> {
        if self.remove_peer().await? {
            self.cached_peer.remove_peer();
            return Ok(false);
        }
        warn!("could not remove {self}, retrying on the next check");
        Ok(true)
    }

    async fn continue_checking(&mut self) -> Result<bool, Error> {
        let kernel_peer = self
            .host_information
            .read()
            .await
            .peers
            .get(&self.public_key)
            .ok_or(Error::MissingClientKernelEntry(self.public_key.to_string()))?
            .into();
        if !self.active_peer(kernel_peer).await? {
            debug!("{self} is not active anymore, shutting down handle",);
            Ok(false)
        } else {
            Ok(true)
        }
    }

    pub async fn run(&mut self) {
        loop {
            tokio::select! {
                biased;
                _ = self.shutdown_token.cancelled() => {
                    trace!("PeerHandle: Received shutdown");
                    if let Err(e) = self.bandwidth_storage_manager.inner().write().await.sync_storage_bandwidth().await {
                        error!("Storage sync failed - {e}, unaccounted bandwidth might have been consumed");
                    }

                    trace!("PeerHandle: Finished shutdown");
                    break;
                }
                _ = self.timeout_check_interval.next() => {
                    match self.continue_checking().await {
                        Ok(true) => continue,
                        Ok(false) => return,
                        Err(err) => {
                            match self.remove_peer().await {
                                Ok(true) => {
                                    debug!("Removed peer due to error {err}");
                                    return;
                                }
                                _ => {
                                    warn!("Could not remove peer yet, we'll try again later. If this message persists, the gateway might need to be restarted");
                                    continue;
                                }
                            }
                        },
                    }
                }
            }
        }
    }
}

#[cfg(test)]
// unwraps and panics are fine in test code
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::peer_controller::RemovePeerControlResponse;
    use defguard_wireguard_rs::host::Peer;
    use nym_credential_verification::{BandwidthFlushingBehaviourConfig, ClientBandwidth};
    use nym_credentials_interface::AvailableBandwidth;
    use nym_gateway_storage::traits::mock::MockGatewayStorage;
    use nym_task::ShutdownManager;

    fn handle_with_expired_bandwidth(
        upgrade_mode: UpgradeModeStatus,
    ) -> (PeerHandle, mpsc::Receiver<PeerControlRequest>) {
        let peer = Peer::new(Key::new([1u8; 32]));
        let storage = Arc::new(RwLock::new(MockGatewayStorage::default()));
        // the default allowance is empty and expired at the unix epoch
        let bandwidth_storage_manager = BandwidthStorageManager::new(
            storage,
            ClientBandwidth::new(AvailableBandwidth::default()),
            1,
            BandwidthFlushingBehaviourConfig::default(),
            true,
        );
        let (request_tx, request_rx) = mpsc::channel(1);
        let shutdown_manager = ShutdownManager::empty_mock();
        let handle = PeerHandle::new(
            peer.public_key.clone(),
            Default::default(),
            CachedPeerManager::new(&peer),
            SharedBandwidthStorageManager::new(
                Arc::new(RwLock::new(bandwidth_storage_manager)),
                peer.allowed_ips.clone(),
            ),
            request_tx,
            upgrade_mode,
            &shutdown_manager.child_shutdown_token(),
        );
        (handle, request_rx)
    }

    fn idle_kernel_peer() -> PeerInformation {
        PeerInformation {
            tx_bytes: 0,
            rx_bytes: 0,
        }
    }

    async fn respond_to_removal(
        request_rx: &mut mpsc::Receiver<PeerControlRequest>,
        response: RemovePeerControlResponse,
    ) {
        match request_rx.recv().await {
            Some(PeerControlRequest::RemovePeer { response_tx, .. }) => {
                response_tx.send(response).ok();
            }
            _ => panic!("expected a peer removal request"),
        }
    }

    #[tokio::test]
    async fn expired_bandwidth_is_not_checked_during_upgrade_mode() {
        let upgrade_mode = UpgradeModeStatus::default();
        upgrade_mode.enable();
        let (mut handle, mut request_rx) = handle_with_expired_bandwidth(upgrade_mode);

        assert!(handle.active_peer(idle_kernel_peer()).await.unwrap());
        assert!(request_rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn expired_peer_is_removed_and_its_handle_stopped() {
        let (mut handle, mut request_rx) =
            handle_with_expired_bandwidth(UpgradeModeStatus::default());

        let (keep_checking, _) = tokio::join!(
            handle.active_peer(idle_kernel_peer()),
            respond_to_removal(&mut request_rx, Ok(())),
        );

        assert!(!keep_checking.unwrap());
    }

    #[tokio::test]
    async fn failed_removal_keeps_the_handle_checking() {
        let (mut handle, mut request_rx) =
            handle_with_expired_bandwidth(UpgradeModeStatus::default());

        let (keep_checking, _) = tokio::join!(
            handle.active_peer(idle_kernel_peer()),
            respond_to_removal(
                &mut request_rx,
                Err(Error::Internal("kernel refused".to_string()))
            ),
        );

        assert!(keep_checking.unwrap());
        assert!(handle.cached_peer.get_peer().is_some());
    }
}
