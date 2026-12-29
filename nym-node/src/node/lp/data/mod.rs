// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

use std::sync::Arc;

use crate::error::NymNodeError;
use crate::node::lp::active_sessions::LpPeer;
use crate::node::lp::constants::PACKET_BUFFER_SIZE;
use crate::node::lp::control::egress::dialer::LpDialer;
use crate::node::lp::data::handler::LpDataHandler;
use crate::node::lp::data::listener::LpDataListener;
use crate::node::lp::data::shared::{SharedGatewayLpDataState, SharedLpDataState};
use crate::node::shutdown::FatalErrorSender;

use nym_service_providers_common::embedded::ProviderOutputReceiver;
use nym_task::ShutdownTracker;
use tokio::sync::mpsc;
use tracing::error;

/// Maximum UDP packet size we'll accept
/// Sphinx packets are typically ~2KB, LP overhead is ~50 bytes, so 4KB is plenty
const MAX_UDP_PACKET_SIZE: usize = 4096;

pub mod handler;
mod listener;
pub mod shared;

pub struct LpDataSetup {
    listener: LpDataListener,

    handler: LpDataHandler,

    /// Shutdown coordination
    shutdown: ShutdownTracker,
}

impl LpDataSetup {
    pub(crate) fn new(
        shared_state: SharedLpDataState,
        gateway_state: Option<SharedGatewayLpDataState>,
        sessions_established_rx: mpsc::Receiver<LpPeer>,
        from_providers: ProviderOutputReceiver,
        dialer: LpDialer,
        shutdown: ShutdownTracker,
    ) -> Result<Self, NymNodeError> {
        let (input_tx, input_rx) = tokio::sync::mpsc::channel(PACKET_BUFFER_SIZE);
        let (output_tx, output_rx) = tokio::sync::mpsc::channel(PACKET_BUFFER_SIZE);

        let shared_state = Arc::new(shared_state);
        let gateway_state = gateway_state.map(Arc::new);

        let listener = LpDataListener::new(
            shared_state.clone(),
            input_tx,
            output_rx,
            shutdown.clone_shutdown_token(),
        );

        let handler = LpDataHandler::new(
            shared_state,
            gateway_state,
            input_rx,
            output_tx,
            sessions_established_rx,
            from_providers,
            dialer,
            &shutdown,
        )?;

        Ok(LpDataSetup {
            listener,
            handler,
            shutdown,
        })
    }

    pub(crate) fn start_tasks(mut self, fatal_errors: FatalErrorSender) {
        // Spawn the UDP data handler for LP data plane
        // The data handler listens on UDP port 51264 and processes LP-wrapped Sphinx packets
        // from registered clients. It decrypts the LP layer and forwards the Sphinx packets
        let shutdown_token = self.shutdown.clone_shutdown_token();
        let mut listener = self.listener;
        self.shutdown.try_spawn_named(
            async move {
                if let Err(err) = listener.run().await {
                    error!("LP data listener error: {err}");
                    fatal_errors.shutdown_with_error(err, &shutdown_token);
                }
            },
            "LP::LpDataListener",
        );

        self.shutdown
            .try_spawn_named(async move { self.handler.run().await }, "LP::LpDataHandler");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Sphinx packets are typically around 2KB
    // 4KB should be plenty with room to spare
    const _: () = {
        assert!(MAX_UDP_PACKET_SIZE >= 2048 + 100);
    };
}
