// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! The client's LP control plane: how a session with a gateway comes to exist, and how a dead one is
//! noticed.
//!
//! Two parts. The [`LpGatewayDialer`] establishes sessions; the [session keeper](keepalive) pings
//! the ones this client wants at a regular interval, and removes them from the session store when
//! their gateway goes silent. There is no listener: a client is not dialled, it dials - a gateway reaches it
//! over the session it registered, not over a connection of its own.

use std::sync::Arc;

use nym_crypto::asymmetric::{ed25519, x25519};
use nym_sphinx::addressing::clients::ClientAddress;
use nym_task::{ShutdownToken, ShutdownTracker};
use tokio::net::TcpStream;

use crate::client::lp::data::input::LpOutboundMessageSender;
use crate::client::lp::data::shared::LpGatewaySessions;
use crate::client::topology_control::LpTopologyAccessor;
use crate::config::LewesProtocol;

pub mod dialer;
pub mod error;
pub mod keepalive;

pub use dialer::LpGatewayDialer;
pub use error::LpControlError;
pub use keepalive::LpSessionKeeper;

use dialer::LpDialerConfig;
use keepalive::{LpKeepalive, LpKeepaliveConfig};

/// The part of [`LewesProtocol`] the control plane reads, one section per component.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LpControlConfig {
    /// Defines all configuration options related to establishing sessions.
    pub(crate) dialer: LpDialerConfig,

    /// Defines all configuration options related to keep-alives.
    pub(crate) keepalive: LpKeepaliveConfig,
}

impl From<&LewesProtocol> for LpControlConfig {
    fn from(value: &LewesProtocol) -> Self {
        LpControlConfig {
            dialer: value.into(),
            keepalive: value.into(),
        }
    }
}

/// The control plane, built once and handed out by the handle.
///
/// Construct-then-consume like the node's `LpControlSetup`, minus the consuming: a dial spawns its
/// own task, and the keeper is started separately, once the data plane it sends its pings through
/// exists. What it owns is the wiring - which topology to resolve against, whose keys to handshake
/// with, where a finished session is filed - so that everything asking for a session asks the same
/// thing.
pub(crate) struct LpClientControlSetup<S = TcpStream> {
    dialer: LpGatewayDialer<S>,

    /// Where the dialer files sessions, which the keeper pings and removes when they die.
    sessions: LpGatewaySessions,

    /// What gateways know this client by, and what its pings say.
    client_address: ClientAddress,

    config: LpControlConfig,
}

impl LpClientControlSetup {
    pub(crate) fn new(
        config: &LewesProtocol,
        topology_accessor: LpTopologyAccessor,
        sessions: LpGatewaySessions,
        identity_keys: Arc<ed25519::KeyPair>,
        encryption_key: x25519::PublicKey,
        shutdown: ShutdownToken,
    ) -> Result<Self, LpControlError> {
        let config = LpControlConfig::from(config);

        Ok(LpClientControlSetup {
            // the same fingerprint a gateway computes when it registers us
            client_address: ClientAddress::from_keys(identity_keys.public_key(), &encryption_key),
            dialer: LpGatewayDialer::new(
                topology_accessor,
                sessions.clone(),
                identity_keys,
                encryption_key,
                config.dialer,
                shutdown,
            )?,
            sessions,
            config,
        })
    }

    /// Handle for asking for a session with a gateway to be established.
    pub(crate) fn dialer(&self) -> LpGatewayDialer {
        self.dialer.clone()
    }

    /// Start the keep-alives, pinging through `input_sender`, alongside what the client itself
    /// sends.
    ///
    /// It pings no gateway until told to with [`LpSessionKeeper::maintain`].
    pub(crate) fn start_keepalive(
        &self,
        input_sender: LpOutboundMessageSender,
        shutdown_tracker: &ShutdownTracker,
    ) -> LpSessionKeeper {
        let (keepalive, keeper) = LpKeepalive::new(
            self.sessions.clone(),
            input_sender,
            self.client_address,
            self.config.keepalive,
            shutdown_tracker.clone_shutdown_token(),
        );

        shutdown_tracker.try_spawn_named(keepalive.run(), "LP::SessionKeeper");

        keeper
    }
}
