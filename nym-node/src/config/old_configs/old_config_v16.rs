// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

use crate::config::{Config, ServiceProvidersConfig, persistence::ServiceProvidersPaths};
use crate::error::NymNodeError;
use nym_config::read_config_from_toml_file;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tracing::{debug, info, instrument};

#[allow(unused_imports)]
pub use unchanged_v16_types::*;

// (while some of those are technically unused, they might be needed in future migrations,
// thus allow them to exist)
#[allow(dead_code)]
pub mod unchanged_v16_types {
    use crate::config::Nyx;
    use crate::config::old_configs::old_config_v15::{
        AuthenticatorDebugV15, AuthenticatorPathsV15, AuthenticatorV15, DebugV15,
        DirectoryConfigV15, GatewayTasksConfigV15, HostV15, HttpV15, IpPacketRouterPathsV15,
        IpPacketRouterV15, LoggingSettingsV15, LpConfigV15, MetricsConfigV15, MixnetV15,
        NetworkRequesterPathsV15, NetworkRequesterV15, NodeModesV15, NymNodePathsV15,
        ServiceProvidersConfigV15, ServiceProvidersDebugV15, ServiceProvidersPathsV15, VerlocV15,
        WireguardV15,
    };

    // the v15 upgrade changed the nyx section, so v16 holds the current one
    pub type NyxV16 = Nyx;

    pub type NodeModesV16 = NodeModesV15;
    pub type HostV16 = HostV15;
    pub type MixnetV16 = MixnetV15;
    pub type NymNodePathsV16 = NymNodePathsV15;
    pub type HttpV16 = HttpV15;
    pub type VerlocV16 = VerlocV15;
    pub type WireguardV16 = WireguardV15;
    pub type LpConfigV16 = LpConfigV15;
    pub type GatewayTasksConfigV16 = GatewayTasksConfigV15;
    pub type ServiceProvidersConfigV16 = ServiceProvidersConfigV15;
    pub type ServiceProvidersPathsV16 = ServiceProvidersPathsV15;
    pub type NetworkRequesterV16 = NetworkRequesterV15;
    pub type IpPacketRouterV16 = IpPacketRouterV15;
    pub type ServiceProvidersDebugV16 = ServiceProvidersDebugV15;
    pub type NetworkRequesterPathsV16 = NetworkRequesterPathsV15;
    pub type IpPacketRouterPathsV16 = IpPacketRouterPathsV15;
    pub type AuthenticatorV16 = AuthenticatorV15;
    pub type AuthenticatorDebugV16 = AuthenticatorDebugV15;
    pub type AuthenticatorPathsV16 = AuthenticatorPathsV15;
    pub type MetricsConfigV16 = MetricsConfigV15;
    pub type DirectoryConfigV16 = DirectoryConfigV15;
    pub type LoggingSettingsV16 = LoggingSettingsV15;
    pub type DebugV16 = DebugV15;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigV16 {
    // additional metadata holding on-disk location of this config file
    #[serde(skip)]
    pub(crate) save_path: Option<PathBuf>,

    /// Human-readable ID of this particular node.
    pub id: String,

    /// Current modes of this nym-node.
    pub modes: NodeModesV16,

    pub host: HostV16,

    pub mixnet: MixnetV16,

    /// Storage paths to persistent nym-node data, such as its long term keys.
    pub storage_paths: NymNodePathsV16,

    #[serde(default)]
    pub nyx: NyxV16,

    #[serde(default)]
    pub http: HttpV16,

    #[serde(default)]
    pub verloc: VerlocV16,

    pub wireguard: WireguardV16,

    #[serde(default)]
    pub lp: LpConfigV16,

    #[serde(alias = "entry_gateway")]
    pub gateway_tasks: GatewayTasksConfigV16,

    #[serde(alias = "exit_gateway")]
    pub service_providers: ServiceProvidersConfigV16,

    #[serde(default)]
    pub metrics: MetricsConfigV16,

    #[serde(default)]
    pub directory: DirectoryConfigV16,

    #[serde(default)]
    pub logging: LoggingSettingsV16,

    #[serde(default)]
    pub debug: DebugV16,
}

impl ConfigV16 {
    // simple wrapper that reads config file and assigns path location
    fn read_from_path<P: AsRef<Path>>(path: P) -> Result<Self, NymNodeError> {
        let path = path.as_ref();
        let mut loaded: ConfigV16 =
            read_config_from_toml_file(path).map_err(|source| NymNodeError::ConfigLoadFailure {
                path: path.to_path_buf(),
                source,
            })?;
        loaded.save_path = Some(path.to_path_buf());
        debug!("loaded config file from {}", path.display());
        Ok(loaded)
    }
}

#[instrument(skip_all)]
pub async fn try_upgrade_config_v16<P: AsRef<Path>>(
    path: P,
    prev_config: Option<ConfigV16>,
) -> Result<Config, NymNodeError> {
    debug!("attempting to load v16 config...");

    let old_cfg = if let Some(prev_config) = prev_config {
        prev_config
    } else {
        ConfigV16::read_from_path(&path)?
    };

    info!("migrating the old config (v16)...");

    let cfg = Config {
        save_path: old_cfg.save_path,
        id: old_cfg.id,
        modes: old_cfg.modes,
        host: old_cfg.host,
        mixnet: old_cfg.mixnet,
        storage_paths: old_cfg.storage_paths,
        nyx: old_cfg.nyx,
        http: old_cfg.http,
        verloc: old_cfg.verloc,
        wireguard: old_cfg.wireguard,
        lp: old_cfg.lp,
        gateway_tasks: old_cfg.gateway_tasks,
        // \/ CHANGED: the authenticator section and its paths are dropped
        service_providers: ServiceProvidersConfig {
            storage_paths: ServiceProvidersPaths {
                clients_storage: old_cfg.service_providers.storage_paths.clients_storage,
                stats_storage: old_cfg.service_providers.storage_paths.stats_storage,
                network_requester: old_cfg.service_providers.storage_paths.network_requester,
                ip_packet_router: old_cfg.service_providers.storage_paths.ip_packet_router,
            },
            open_proxy: old_cfg.service_providers.open_proxy,
            upstream_exit_policy_url: old_cfg.service_providers.upstream_exit_policy_url,
            network_requester: old_cfg.service_providers.network_requester,
            ip_packet_router: old_cfg.service_providers.ip_packet_router,
            debug: old_cfg.service_providers.debug,
        },
        // /\ CHANGED
        metrics: old_cfg.metrics,
        directory: old_cfg.directory,
        logging: old_cfg.logging,
        debug: old_cfg.debug,
    };
    Ok(cfg)
}

#[cfg(test)]
pub(crate) mod tests {
    use crate::config::ConfigBuilder;
    use crate::config::upgrade_helpers::try_load_current_config;
    use nym_config::NymConfigTemplate;
    use std::path::Path;

    /// `current`, a config file in the current format, with the two authenticator sections every
    /// file up to v16 carried, pointing at key files under `dir`.
    pub(crate) fn with_authenticator_sections(current: &str, dir: &Path) -> String {
        let authenticator_paths = dir.join("authenticator");
        let path = |file: &str| authenticator_paths.join(file).display().to_string();
        format!(
            "{current}
[service_providers.authenticator]

[service_providers.storage_paths.authenticator]
private_ed25519_identity_key_file = '{}'
public_ed25519_identity_key_file = '{}'
private_x25519_diffie_hellman_key_file = '{}'
public_x25519_diffie_hellman_key_file = '{}'
ack_key_file = '{}'
reply_surb_database = '{}'
gateway_registrations = '{}'
",
            path("ed25519_auth_identity"),
            path("ed25519_auth_identity.pub"),
            path("x25519_auth_dh"),
            path("x25519_auth_dh.pub"),
            path("aes128ctr_auth_ack"),
            path("auth_persistent_reply_store.sqlite"),
            path("auth_gateways_info_store.sqlite"),
        )
    }

    // Every config written while the authenticator still ran carries its two sections. Such a
    // file must still load, and come back written without them.
    #[tokio::test]
    async fn a_config_file_with_the_authenticator_sections_is_upgraded_on_load() {
        let dir = tempfile::tempdir().expect("the temp directory is creatable");
        let config_path = dir.path().join("config.toml");

        let cfg = ConfigBuilder::new(
            "test-node".to_string(),
            config_path.clone(),
            dir.path().to_path_buf(),
        )
        .build()
        .expect("the default config builds");

        let previous = with_authenticator_sections(&cfg.format_to_string(), dir.path());

        std::fs::write(&config_path, previous).expect("the temp directory is writable");

        let loaded = try_load_current_config(&config_path)
            .await
            .expect("a config with the authenticator sections must upgrade");
        let rewritten = std::fs::read_to_string(&config_path).expect("the config was saved");

        assert_eq!(cfg.id, loaded.id);
        assert!(
            !rewritten.contains("authenticator"),
            "the upgraded config still mentions the authenticator:\n{rewritten}"
        );
    }

    #[tokio::test]
    async fn a_kyoto_config_keeps_its_fallback_urls_through_the_upgrade() {
        let dir = tempfile::tempdir().expect("the temp directory is creatable");
        let config_path = dir.path().join("config.toml");

        let mut cfg = ConfigBuilder::new(
            "test-node".to_string(),
            config_path.clone(),
            dir.path().to_path_buf(),
        )
        .build()
        .expect("the default config builds");
        cfg.nyx.nyxd_urls = vec![
            "https://my-own-node.example:443"
                .parse()
                .expect("the url is valid"),
        ];
        cfg.nyx.nyxd_fallback_urls = vec![
            "https://my-fallback.example:443"
                .parse()
                .expect("the url is valid"),
        ];

        let previous = with_authenticator_sections(&cfg.format_to_string(), dir.path());
        std::fs::write(&config_path, previous).expect("the temp directory is writable");

        let loaded = try_load_current_config(&config_path)
            .await
            .expect("a kyoto config must upgrade");

        assert_eq!(cfg.nyx.nyxd_urls, loaded.nyx.nyxd_urls);
        assert_eq!(cfg.nyx.nyxd_fallback_urls, loaded.nyx.nyxd_fallback_urls);
    }
}
