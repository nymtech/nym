// Copyright 2025 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

use nym_bandwidth_controller::requests::BandwidthControllerRequestSender;
use nym_registration_common::NymNodeInformation;
use nym_sdk::{
    DebugConfig, NymNetworkDetails, RememberMe, TopologyProvider, UserAgent,
    mixnet::{
        KeySecret, MixnetClient, MixnetClientBuilder, MixnetClientStorage, OnDiskPersistent,
        StoragePaths, x25519,
    },
};

#[cfg(unix)]
use std::os::fd::RawFd;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use time::Duration as TimeDuration;
use tokio_util::sync::CancellationToken;
use typed_builder::TypedBuilder;

use crate::{LpGatewayClientConfig, config::RegistrationMode};
use crate::{config::RegistrationClientConfig, error::RegistrationClientError};

const VPN_AVERAGE_PACKET_DELAY: Duration = Duration::from_millis(15);
const MIXNET_CLIENT_STARTUP_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub struct NymNodeWithKeys {
    pub node: NymNodeInformation,
    pub keys: Arc<x25519::KeyPair>,
}

#[derive(TypedBuilder)]
pub struct BuilderConfig {
    // For future reference
    // Common options
    pub entry_node: NymNodeWithKeys,
    pub exit_node: NymNodeWithKeys,
    pub data_path: PathBuf,
    /// Raw SQLCipher key encrypting the mixnet client databases in `data_path`: credentials,
    /// reply SURBs and gateway registrations. Plaintext databases get encrypted on first open
    /// with it. SQLCipher has to be linked in place of SQLite.
    #[builder(default)]
    pub database_key: Option<nym_sqlcipher::DatabaseKey>,
    /// Secret (passphrase or raw 256-bit key) encrypting the mixnet client private keys in
    /// `data_path`: identity, encryption and ack keys. Plaintext keys get encrypted on first load
    /// with it. Validating a passphrase (for instance rejecting an empty one) is the caller's job.
    #[builder(default)]
    pub keys_secret: Option<KeySecret>,
    pub mode: RegistrationMode,
    pub bandwidth_request_sender: BandwidthControllerRequestSender,
    /// Clock skew to apply to the system clock when timestamping bandwidth credentials spent
    /// during registration - `None` means the raw system clock is used as-is.
    #[builder(default)]
    pub spend_time_skew: Option<TimeDuration>,
    pub cancel_token: CancellationToken,

    // Mixnet based only option
    pub mixnet_client_config: MixnetClientConfig,
    #[builder(default = MIXNET_CLIENT_STARTUP_TIMEOUT)]
    pub mixnet_client_startup_timeout: Duration,
    /// Register the mixnet client again with the entry gateway under a new identity, instead of
    /// loading its stored registration. The new registration is stored before the client
    /// authenticates with it, so a connect that fails after that point still leaves the client
    /// on the new identity, and a retry with the flag set registers yet another one. Not used on
    /// the LP registration path, which builds no mixnet client.
    #[builder(default)]
    pub refresh_gateway_keys: bool,
    pub user_agent: UserAgent,
    pub custom_topology_provider: Box<dyn TopologyProvider + Send + Sync>,
    /// Shared with the caller, so that what it learned about unreachable nym-api addresses carries
    /// over to the mixnet client.
    #[builder(default)]
    pub nym_api_client: Option<nym_http_api_client::Client>,
    pub network_env: NymNetworkDetails,
    #[cfg(unix)]
    pub connection_fd_callback: Arc<dyn Fn(RawFd) + Send + Sync>,

    // LP based only option
    #[builder(default)]
    pub lp_registration_config: LpGatewayClientConfig,
}

#[derive(Clone, Default, Debug, Eq, PartialEq)]
pub struct MixnetClientConfig {
    /// Disable Poission process rate limiting of outbound traffic.
    pub disable_real_traffic_poisson_process: bool,

    /// Disable constant rate background loop cover traffic
    pub disable_background_cover_traffic: bool,

    /// The minimum performance of mixnodes to use.
    pub min_mixnode_performance: Option<u8>,

    /// The minimum performance of gateways to use.
    pub min_gateway_performance: Option<u8>,

    /// Setting optionally the poisson rate for cover traffic stream
    pub loop_cover_traffic_average_delay: Option<Duration>,

    /// Average packet delay in milliseconds.
    pub average_packet_delay: Option<Duration>,

    /// Average message sending delay in milliseconds.
    pub message_sending_average_delay: Option<Duration>,
}
impl BuilderConfig {
    pub fn mixnet_client_debug_config(&self) -> DebugConfig {
        match self.mode {
            // Mixnet mode uses 5-hop configuration
            RegistrationMode::Mixnet => mixnet_debug_config(&self.mixnet_client_config),
            // Wireguard and LP both use 2-hop configuration
            RegistrationMode::Wireguard => two_hop_debug_config(&self.mixnet_client_config),
        }
    }

    pub fn registration_client_config(&self) -> RegistrationClientConfig {
        RegistrationClientConfig {
            entry: self.entry_node.clone(),
            exit: self.exit_node.clone(),
            mode: self.mode,
            lp_registration_config: self.lp_registration_config,
            spend_time_skew: self.spend_time_skew,
        }
    }

    pub async fn setup_mixnet_client_storage(
        &self,
    ) -> Result<OnDiskPersistent, RegistrationClientError> {
        tracing::debug!(
            "Using custom mixnet client storage path: {}",
            self.data_path.display()
        );

        let storage_paths = mixnet_client_storage_paths(
            &self.data_path,
            self.database_key.clone(),
            self.keys_secret.clone(),
        )?;

        let mixnet_client_storage = storage_paths
            .initialise_persistent_storage(&self.mixnet_client_debug_config())
            .await
            .map_err(|err| RegistrationClientError::StorageInitialization(Box::new(err)))?;

        Ok(mixnet_client_storage)
    }

    pub async fn build_and_connect_mixnet_client<S>(
        self,
        builder: MixnetClientBuilder<S>,
    ) -> Result<MixnetClient, RegistrationClientError>
    where
        S: MixnetClientStorage + Clone + 'static,
    {
        let debug_config = self.mixnet_client_debug_config();
        let remember_me = match self.mode {
            RegistrationMode::Mixnet => RememberMe::new_mixnet(),
            RegistrationMode::Wireguard => RememberMe::new_vpn(),
        };

        let identity = self.entry_node.node.identity.to_string();
        let builder = builder
            .with_user_agent(self.user_agent)
            .request_gateway(identity.clone())
            .refresh_gateway_keys(self.refresh_gateway_keys)
            .network_details(self.network_env)
            .debug_config(debug_config)
            .credentials_mode(true)
            .no_hostname(true)
            .with_remember_me(remember_me)
            .custom_topology_provider(self.custom_topology_provider)
            .with_custom_bandwidth_provider(Box::new(self.bandwidth_request_sender));

        let builder = match self.nym_api_client {
            Some(nym_api_client) => builder.with_nym_api_client(nym_api_client),
            None => builder,
        };

        #[cfg(unix)]
        let builder = builder.with_connection_fd_callback(self.connection_fd_callback);

        builder
            .build()
            .inspect(|_| tracing::debug!("successfully built reg client for {}", identity))
            .inspect_err(|e| tracing::debug!("failed to build reg client for {}: {e}", identity))
            .map_err(|err| RegistrationClientError::BuildMixnetClient(Box::new(err)))?
            .connect_to_mixnet()
            .await
            .inspect(|_| tracing::debug!("successfully connected reg client for {}", identity))
            .inspect_err(|e| tracing::debug!("failed to connect reg client for {}: {e}", identity))
            .map_err(|err| RegistrationClientError::ConnectToMixnet(Box::new(err)))
    }
}

/// Gives the mixnet client stored under `data_path` a new identity: new root keys, no gateway
/// registrations and no stored replies. Its ticketbooks are kept. No client built from
/// `data_path` may be running. `database_key` and `keys_secret` are the client's own, as set
/// on [`BuilderConfig`].
pub async fn reset_client_identity(
    data_path: &Path,
    database_key: Option<nym_sqlcipher::DatabaseKey>,
    keys_secret: Option<KeySecret>,
) -> Result<(), RegistrationClientError> {
    mixnet_client_storage_paths(data_path, database_key, keys_secret)?
        .reset_client_identity()
        .await
        .map_err(|err| RegistrationClientError::ResetClientIdentity(Box::new(err)))
}

fn mixnet_client_storage_paths(
    data_path: &Path,
    database_key: Option<nym_sqlcipher::DatabaseKey>,
    keys_secret: Option<KeySecret>,
) -> Result<StoragePaths, RegistrationClientError> {
    Ok(StoragePaths::new_from_dir(data_path)
        .map_err(|err| RegistrationClientError::StorageInitialization(Box::new(err)))?
        .with_database_key(database_key)
        .with_key_secret(keys_secret))
}

// r[impl delay.named-settings]
fn two_hop_debug_config(mixnet_client_config: &MixnetClientConfig) -> DebugConfig {
    let mut debug_config = DebugConfig::default();

    debug_config.traffic.average_packet_delay = VPN_AVERAGE_PACKET_DELAY;

    // We disable mix hops for the mixnet connection.
    debug_config.traffic.disable_mix_hops = true;
    // Always disable poisson process for outbound traffic in wireguard.
    debug_config
        .traffic
        .disable_main_poisson_packet_distribution = true;
    // Always disable background cover traffic in wireguard.
    debug_config.cover_traffic.disable_loop_cover_traffic_stream = true;

    if let Some(min_mixnode_performance) = mixnet_client_config.min_mixnode_performance {
        debug_config.topology.minimum_mixnode_performance = min_mixnode_performance;
    }

    if let Some(min_gateway_performance) = mixnet_client_config.min_gateway_performance {
        debug_config.topology.minimum_gateway_performance = min_gateway_performance;
    }

    log_mixnet_client_config(&debug_config);
    debug_config
}

fn mixnet_debug_config(mixnet_client_config: &MixnetClientConfig) -> DebugConfig {
    let mut debug_config = DebugConfig::default();
    debug_config.traffic.average_packet_delay = VPN_AVERAGE_PACKET_DELAY;

    if let Some(min_mixnode_performance) = mixnet_client_config.min_mixnode_performance {
        debug_config.topology.minimum_mixnode_performance = min_mixnode_performance;
    }

    if let Some(min_gateway_performance) = mixnet_client_config.min_gateway_performance {
        debug_config.topology.minimum_gateway_performance = min_gateway_performance;
    }
    if let Some(avg_packet_ms) = mixnet_client_config.average_packet_delay {
        debug_config.traffic.average_packet_delay = avg_packet_ms;
        debug_config.acknowledgements.average_ack_delay = avg_packet_ms;
    }

    // Disable real-traffic Poisson if explicitly disabled OR delay is 0ms
    debug_config
        .traffic
        .disable_main_poisson_packet_distribution = mixnet_client_config
        .disable_real_traffic_poisson_process
        || mixnet_client_config
            .message_sending_average_delay
            .is_some_and(|d| d.is_zero());

    if let Some(delay) = mixnet_client_config.message_sending_average_delay {
        debug_config.traffic.message_sending_average_delay = delay;
    }

    // Disable loop cover traffic if explicitly disabled OR delay is 0ms
    debug_config.cover_traffic.disable_loop_cover_traffic_stream = mixnet_client_config
        .disable_background_cover_traffic
        || mixnet_client_config
            .loop_cover_traffic_average_delay
            .is_some_and(|d| d.is_zero());

    if let Some(delay) = mixnet_client_config.loop_cover_traffic_average_delay {
        debug_config.cover_traffic.loop_cover_traffic_average_delay = delay;
    }

    log_mixnet_client_config(&debug_config);
    debug_config
}

fn log_mixnet_client_config(debug_config: &DebugConfig) {
    tracing::info!(
        "mixnet client poisson rate limiting: {}",
        true_to_disabled(
            debug_config
                .traffic
                .disable_main_poisson_packet_distribution
        )
    );

    tracing::info!(
        "mixnet client background loop cover traffic stream: {}",
        true_to_disabled(debug_config.cover_traffic.disable_loop_cover_traffic_stream)
    );

    tracing::info!(
        "mixnet client minimum mixnode performance: {}",
        debug_config.topology.minimum_mixnode_performance,
    );

    tracing::info!(
        "mixnet client minimum gateway performance: {}",
        debug_config.topology.minimum_gateway_performance,
    );
    if !debug_config.cover_traffic.disable_loop_cover_traffic_stream {
        tracing::info!(
            "mixnet client loop cover traffic average delay: {} ms",
            debug_config
                .cover_traffic
                .loop_cover_traffic_average_delay
                .as_millis()
        );
    }

    tracing::info!(
        "mixnet client average packet delay: {} ms",
        debug_config.traffic.average_packet_delay.as_millis()
    );
    if !debug_config
        .traffic
        .disable_main_poisson_packet_distribution
    {
        tracing::info!(
            "mixnet client message sending average delay: {} ms",
            debug_config
                .traffic
                .message_sending_average_delay
                .as_millis()
        );
    }
}

fn true_to_disabled(val: bool) -> &'static str {
    if val { "disabled" } else { "enabled" }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mixnet_client_config_default_values() {
        let config = MixnetClientConfig::default();
        assert!(!config.disable_real_traffic_poisson_process);
        assert!(!config.disable_background_cover_traffic);
        assert_eq!(config.min_mixnode_performance, None);
        assert_eq!(config.min_gateway_performance, None);
    }

    // r[verify delay.named-settings]
    // r[verify cover.defaults-and-settings]
    #[test]
    fn the_two_hop_config_has_no_mix_hops_and_no_cover() {
        let debug_config = two_hop_debug_config(&MixnetClientConfig::default());
        assert!(debug_config.traffic.disable_mix_hops);
        assert!(
            debug_config
                .traffic
                .disable_main_poisson_packet_distribution
        );
        assert!(debug_config.cover_traffic.disable_loop_cover_traffic_stream);
    }
}
