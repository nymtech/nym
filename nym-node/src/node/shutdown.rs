// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

//! Tells a shutdown caused by a fatal internal error apart from a requested one,
//! so that the process exits with a non-zero code only for the former.

use crate::error::NymNodeError;
use nym_task::cancellation::manager::ShutdownSignals;
use nym_task::{ShutdownManager, ShutdownToken};
use std::future::Future;
use tokio::sync::mpsc;
use tracing::info;

/// Used by tasks the node can't run without to report why they have stopped.
#[derive(Clone)]
pub(crate) struct FatalErrorSender(mpsc::Sender<NymNodeError>);

pub(crate) type FatalErrorReceiver = mpsc::Receiver<NymNodeError>;

/// Holds a single error: the first one is the cause of the shutdown.
pub(crate) fn fatal_error_channel() -> (FatalErrorSender, FatalErrorReceiver) {
    let (tx, rx) = mpsc::channel(1);
    (FatalErrorSender(tx), rx)
}

impl FatalErrorSender {
    /// Record the error and shut the whole node down.
    pub(crate) fn shutdown_with_error(&self, err: NymNodeError, shutdown: &ShutdownToken) {
        // an error seen once the node is already stopping is not what stopped it
        if !shutdown.is_cancelled() {
            // has to happen before the cancellation, as that's what makes the receiver look
            let _ = self.0.try_send(err);
        }
        shutdown.cancel();
    }
}

/// Complete the startup and run until shutdown.
/// Returns an error if the shutdown was caused by a fatal error of one of the tasks.
pub(crate) async fn run_until_shutdown(
    startup: impl Future<Output = Result<ShutdownManager, NymNodeError>>,
    mut shutdown_signals: ShutdownSignals,
    mut fatal_errors: FatalErrorReceiver,
) -> Result<(), NymNodeError> {
    // listen for shutdown signal in case we received it when attempting to spawn all the tasks
    tokio::select! {
        _ = shutdown_signals.wait_for_signal() => {
            info!("received shutdown signal during setup - exiting");
            // ideally we'd also do some cleanup here, but currently there's no easy way to access the handles
        }
        startup_result = startup => {
            let mut shutdown_manager = startup_result?;
            shutdown_manager.replace_shutdown_signals(shutdown_signals);
            shutdown_manager.run_until_shutdown().await;
        }
    }

    match fatal_errors.try_recv() {
        Ok(err) => Err(err),
        Err(_) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::LpConfig;
    use crate::node::key_rotation::active_keys::ActiveSphinxKeys;
    use crate::node::key_rotation::key::SphinxPrivateKey;
    use crate::node::lp::active_sessions::ActiveLpSessions;
    use crate::node::lp::control::LpControlSetup;
    use crate::node::lp::data::LpDataSetup;
    use crate::node::lp::data::shared::{ProcessingConfig, SharedLpDataState};
    use crate::node::lp::directory::LpNodes;
    use crate::node::lp::state::SharedLpControlState;
    use crate::node::replay_protection::bloomfilter::ReplayProtectionBloomfilters;
    use crate::node::routing_filter::network_filter::NetworkRoutingFilter;
    use nym_lp::peer::mock_peers;
    use nym_service_providers_common::embedded::provider_output_channel;
    use nym_test_utils::helpers::deterministic_rng;
    use nym_test_utils::traits::Timeboxed;
    use std::future::pending;
    use std::net::SocketAddr;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;
    use tokio::net::{TcpListener, UdpSocket};
    use tokio::sync::oneshot;

    /// Only reached if the node fails to stop.
    const DEADLINE: Duration = Duration::from_secs(5);

    fn any_port() -> SocketAddr {
        SocketAddr::from(([127, 0, 0, 1], 0))
    }

    fn lp_control(manager: &ShutdownManager, control_bind_address: SocketAddr) -> LpControlSetup {
        let (_, local_lp_peer) = mock_peers();
        let state = SharedLpControlState {
            local_lp_peer,
            nodes: LpNodes::new_empty(),
            sessions: ActiveLpSessions::new(mpsc::channel(100).0),
            metrics: Default::default(),
            lp_config: LpConfig {
                control_bind_address,
                ..Default::default()
            },
        };
        let tracker = manager.shutdown_tracker_owned();
        LpControlSetup::new(state, None, Default::default(), tracker).unwrap()
    }

    fn lp_data(manager: &ShutdownManager, data_bind_address: SocketAddr) -> LpDataSetup {
        let (sessions_tx, sessions_rx) = mpsc::channel(100);
        let state = SharedLpDataState {
            lp_config: LpConfig {
                data_bind_address,
                ..Default::default()
            },
            processing_config: ProcessingConfig {
                maximum_packet_delay: Duration::from_secs(10),
                client_forwarding_enabled: false,
            },
            sphinx_keys: ActiveSphinxKeys::new_loaded(
                SphinxPrivateKey::new(&mut deterministic_rng(), 0),
                None,
            ),
            replay_protection_filter: ReplayProtectionBloomfilters::new_disabled(),
            message_reconstructor: Default::default(),
            routing_filter: NetworkRoutingFilter::new_empty(true),
            sessions: ActiveLpSessions::new(sessions_tx),
            clients: Default::default(),
            metrics: Default::default(),
            shutdown_token: manager.clone_shutdown_token(),
        };
        LpDataSetup::new(
            state,
            None,
            sessions_rx,
            provider_output_channel(1).1,
            lp_control(manager, any_port()).dialer(),
            manager.shutdown_tracker_owned(),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn lp_control_port_in_use_during_setup_is_an_error() -> anyhow::Result<()> {
        let occupied = TcpListener::bind(any_port()).await?;
        let address = occupied.local_addr()?;
        let mut manager = ShutdownManager::new_without_signals();
        let signals = manager.detach_shutdown_signals();
        let (fatal_tx, fatal_rx) = fatal_error_channel();

        let startup = async {
            lp_control(&manager, address).start_tasks(fatal_tx);
            // the remaining setup never gets to complete
            pending().await
        };

        let res = run_until_shutdown(startup, signals, fatal_rx)
            .execute_with_deadline(DEADLINE)
            .await?;
        assert!(matches!(res, Err(NymNodeError::LpBindFailure { .. })));
        Ok(())
    }

    #[tokio::test]
    async fn lp_control_port_in_use_after_setup_is_an_error() -> anyhow::Result<()> {
        let occupied = TcpListener::bind(any_port()).await?;
        let mut manager = ShutdownManager::new_without_signals();
        let signals = manager.detach_shutdown_signals();
        let (fatal_tx, fatal_rx) = fatal_error_channel();

        // stands in for any task that has to clean up, such as the bloomfilter flush
        let cleaned_up = Arc::new(AtomicBool::new(false));
        let cleaned_up_task = cleaned_up.clone();
        let token = manager.clone_shutdown_token();
        manager.spawn(async move {
            token.cancelled().await;
            tokio::time::sleep(Duration::from_millis(20)).await;
            cleaned_up_task.store(true, Ordering::SeqCst);
        });

        lp_control(&manager, occupied.local_addr()?).start_tasks(fatal_tx);

        let res = run_until_shutdown(async { Ok(manager) }, signals, fatal_rx)
            .execute_with_deadline(DEADLINE)
            .await?;
        assert!(matches!(res, Err(NymNodeError::LpBindFailure { .. })));
        assert!(cleaned_up.load(Ordering::SeqCst));
        Ok(())
    }

    #[tokio::test]
    async fn lp_data_port_in_use_is_an_error() -> anyhow::Result<()> {
        let occupied = UdpSocket::bind(any_port()).await?;
        let mut manager = ShutdownManager::new_without_signals();
        let signals = manager.detach_shutdown_signals();
        let (fatal_tx, fatal_rx) = fatal_error_channel();

        lp_data(&manager, occupied.local_addr()?).start_tasks(fatal_tx);

        let res = run_until_shutdown(async { Ok(manager) }, signals, fatal_rx)
            .execute_with_deadline(DEADLINE)
            .await?;
        assert!(matches!(res, Err(NymNodeError::LpDataSocketFailure { .. })));
        Ok(())
    }

    #[tokio::test]
    async fn requested_shutdown_is_ok() -> anyhow::Result<()> {
        // once the node is up...
        let (request, requested) = oneshot::channel::<()>();
        let mut manager = ShutdownManager::new_without_signals().with_shutdown(async move {
            let _ = requested.await;
        });
        let signals = manager.detach_shutdown_signals();
        let (fatal_tx, fatal_rx) = fatal_error_channel();
        lp_control(&manager, any_port()).start_tasks(fatal_tx.clone());
        lp_data(&manager, any_port()).start_tasks(fatal_tx);

        let startup = async {
            let _ = request.send(());
            Ok(manager)
        };
        run_until_shutdown(startup, signals, fatal_rx)
            .execute_with_deadline(DEADLINE)
            .await??;

        // ... and while it's still being set up
        let mut manager = ShutdownManager::new_without_signals().with_shutdown(async {});
        let signals = manager.detach_shutdown_signals();
        let (_fatal_tx, fatal_rx) = fatal_error_channel();
        run_until_shutdown(pending(), signals, fatal_rx)
            .execute_with_deadline(DEADLINE)
            .await??;
        Ok(())
    }

    #[tokio::test]
    async fn error_after_requested_shutdown_is_ok() -> anyhow::Result<()> {
        let mut manager = ShutdownManager::new_without_signals();
        let signals = manager.detach_shutdown_signals();
        let (fatal_tx, fatal_rx) = fatal_error_channel();

        let token = manager.clone_shutdown_token();
        token.cancel();
        fatal_tx.shutdown_with_error(NymNodeError::ShutdownReceived, &token);

        run_until_shutdown(async { Ok(manager) }, signals, fatal_rx)
            .execute_with_deadline(DEADLINE)
            .await??;
        Ok(())
    }
}
