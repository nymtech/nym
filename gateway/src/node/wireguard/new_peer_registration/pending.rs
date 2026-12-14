// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use defguard_wireguard_rs::key::Key;
use nym_lp_data::packet::header::LpReceiverIndex;
use nym_registration_common::{LpRegistrationResponse, WireguardRegistrationData};
use nym_wireguard_types::PeerPublicKey;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::RwLock;

const DEFAULT_PENDING_REGISTRATION_TTL: Duration = Duration::from_secs(120); // 2 minutes

#[derive(Clone)]
pub struct PendingRegistration {
    pub(super) requested_on: Instant,
    pub(super) data: PendingRegistrationData,
}

#[derive(Clone)]
pub struct PendingRegistrationData {
    pub(super) peer_key: PeerPublicKey,

    pub(super) psk: Key,

    pub(super) wireguard_config: WireguardRegistrationData,
}

impl PendingRegistration {
    pub(crate) fn to_pending_lp_response(&self) -> LpRegistrationResponse {
        LpRegistrationResponse::request_dvpn_credential()
    }

    pub(crate) fn to_registered_lp_response(
        &self,
        upgrade_mode_enabled: bool,
    ) -> LpRegistrationResponse {
        LpRegistrationResponse::success_dvpn(self.data.wireguard_config, upgrade_mode_enabled)
    }
}

#[derive(Clone, Default)]
pub(crate) struct PendingRegistrations {
    /// Registrations in progress received from the LP Listener via the
    /// `LpConnectionHandler` and handle through `LpHandlerState`
    pub(crate) lp: Arc<RwLock<HashMap<LpReceiverIndex, PendingRegistration>>>,
}

impl PendingRegistrations {
    pub(crate) async fn remove_lp(&self, receiver_index: LpReceiverIndex) {
        self.lp.write().await.remove(&receiver_index);
    }

    pub(crate) async fn check_lp(
        &self,
        receiver_index: LpReceiverIndex,
    ) -> Option<PendingRegistration> {
        self.lp.read().await.get(&receiver_index).cloned()
    }

    pub(crate) async fn remove_stale_registrations(&self) {
        // note: `IpPool` will release stale pre-allocated addresses by itself during the cleanup,
        // so there's no need to send explicit messages over
        let now = Instant::now();
        self.lp.write().await.retain(|_, pending| {
            now.duration_since(pending.requested_on) < DEFAULT_PENDING_REGISTRATION_TTL
        });
    }
}
