// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use crate::cli_helpers::types::RefreshedGatewayKeys;
use crate::cli_helpers::{CliClient, CliClientConfig};
use crate::client::base_client::non_wasm_helpers::setup_fs_gateways_storage;
use crate::client::key_manager::persistence::{OnDiskKeys, Passphrase};
use crate::error::ClientCoreError;
use crate::init::setup_gateway;
use crate::init::types::{GatewaySetup, ListenerOptions};
use nym_crypto::asymmetric::ed25519;
use nym_topology::NymTopology;
use std::path::PathBuf;

#[derive(clap::Args, Debug, Clone)]
pub struct CommonClientRefreshGatewayKeysArgs {
    /// Id of the client whose keys at a gateway should be refreshed.
    #[clap(long)]
    pub id: String,

    /// Id of the gateway to register with again under new keys.
    /// If unspecified, the active gateway is used.
    #[clap(long, alias = "gateway")]
    pub gateway_id: Option<ed25519::PublicKey>,

    /// Path to .json file containing custom network specification.
    #[clap(long, hide = true)]
    pub custom_mixnet: Option<PathBuf>,
}

pub async fn refresh_gateway_keys<C, A>(
    args: A,
    key_passphrase: Option<Passphrase>,
    database_key: Option<&nym_sqlcipher::DatabaseKey>,
) -> Result<RefreshedGatewayKeys, C::Error>
where
    A: AsRef<CommonClientRefreshGatewayKeysArgs>,
    C: CliClient,
{
    let common_args = args.as_ref();

    let config = C::try_load_current_config(&common_args.id).await?;
    let core = config.core_config();
    let paths = config.common_paths();

    let key_store = OnDiskKeys::with_passphrase(paths.keys.clone(), key_passphrase);
    let details_store =
        setup_fs_gateways_storage(&paths.gateway_registrations, database_key).await?;

    let available_gateways = if let Some(custom_mixnet) = common_args.custom_mixnet.as_ref() {
        let hardcoded_topology = NymTopology::new_from_file(custom_mixnet).map_err(|source| {
            ClientCoreError::CustomTopologyLoadFailure {
                file_path: custom_mixnet.clone(),
                source,
            }
        })?;
        hardcoded_topology.entry_capable_nodes().cloned().collect()
    } else {
        crate::init::helpers::gateways_for_init(
            &core.client.nym_api_urls,
            None,
            core.debug.topology.minimum_gateway_performance,
            core.debug.topology.ignore_ingress_epoch_role,
            None,
        )
        .await
        .unwrap_or_else(|err| {
            tracing::warn!("could not get the gateways for the key refresh: {err}");
            Vec::new()
        })
    };

    // a stored list without `ws://` already keeps TLS required, and these clients store no
    // hostname rule, so only the address family setting applies
    let gateway_connection = &core.debug.gateway_connection;
    let gateway_setup = GatewaySetup::RefreshKeys {
        gateway_id: common_args.gateway_id.map(|id| id.to_base58_string()),
        available_gateways,
        options: ListenerOptions {
            address_family: gateway_connection.address_family,
            ..ListenerOptions::default()
        },
        listener_connect_timeout: gateway_connection.listener_connect_timeout,
        #[cfg(unix)]
        connection_fd_callback: None,
    };
    let init_details = setup_gateway(gateway_setup, &key_store, &details_store).await?;

    Ok(RefreshedGatewayKeys {
        gateway: init_details.gateway_id(),
        address: init_details.client_address(),
    })
}
