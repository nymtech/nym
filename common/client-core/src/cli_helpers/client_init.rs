// Copyright 2023-2024 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use crate::cli_helpers::traits::{CliClient, CliClientConfig};
use crate::config::AddressFamily;
use crate::error::ClientCoreError;
use crate::{
    client::{
        base_client::{
            non_wasm_helpers::setup_fs_gateways_storage, storage::helpers::set_active_gateway,
        },
        key_manager::persistence::{OnDiskKeys, Passphrase},
    },
    init::types::{GatewaySelectionSpecification, GatewaySetup, InitResults, ListenerOptions},
};
use nym_client_core_gateways_storage::GatewayDetails;
use nym_crypto::asymmetric::ed25519;
use nym_crypto::rng::os_rng;
use nym_sphinx::addressing::Recipient;
use nym_topology::NymTopology;
use nym_validator_client::UserAgent;
use std::path::PathBuf;
use strum::VariantNames;
use tracing::info;

// we can suppress this warning (as suggested by linter itself) since we're only using it in our own code
#[allow(async_fn_in_trait)]
pub trait InitialisableClient: CliClient {
    type InitArgs: AsRef<CommonClientInitArgs>;

    fn initialise_storage_paths(id: &str) -> Result<(), Self::Error>;

    fn default_config_path(id: &str) -> PathBuf;

    fn construct_config(init_args: &Self::InitArgs) -> Self::Config;
}

/// Parses an address family; the help and the error list the permitted values.
pub(crate) fn address_family_parser() -> impl clap::builder::TypedValueParser<Value = AddressFamily>
{
    use clap::builder::TypedValueParser;
    clap::builder::PossibleValuesParser::new(AddressFamily::VARIANTS)
        .try_map(|value| value.parse::<AddressFamily>())
}

#[derive(clap::Args, Debug, Clone)]
pub struct CommonClientInitArgs {
    /// Id of client we want to create config for.
    #[clap(long)]
    pub id: String,

    /// Id of the gateway we are going to connect to.
    #[clap(long)]
    pub gateway: Option<ed25519::PublicKey>,

    /// Specifies whether the client will attempt to enforce tls connection to the desired gateway.
    #[clap(long)]
    pub force_tls_gateway: bool,

    /// IP address families to dial on the gateway: ipv4-only (the default), ipv4-and-ipv6 (IPv6
    /// first) or ipv6-only. Saved in the client configuration.
    #[clap(long, value_parser = address_family_parser())]
    pub address_family: Option<AddressFamily>,

    /// Specifies whether the new gateway should be determined based by latency as opposed to being chosen
    /// uniformly.
    #[clap(long, conflicts_with = "gateway")]
    pub latency_based_selection: bool,

    /// Comma separated list of rest endpoints of the nyxd validators
    #[clap(long, alias = "nyxd_validators", value_delimiter = ',', hide = true)]
    pub nyxd_urls: Option<Vec<url::Url>>,

    /// Comma separated list of rest endpoints of the API validators
    #[clap(
        long,
        alias = "api_validators",
        value_delimiter = ',',
        group = "network"
    )]
    pub nym_apis: Option<Vec<url::Url>>,

    /// Path to .json file containing custom network specification.
    #[clap(long, group = "network", hide = true)]
    pub custom_mixnet: Option<PathBuf>,

    /// Set this client to work in a enabled credentials mode that would attempt to use gateway
    /// with bandwidth credential requirement.
    #[clap(long, hide = true)]
    pub enabled_credentials_mode: Option<bool>,

    /// Change the default minimum node performance used during initial node selection filtering.
    #[clap(long, hide = true)]
    pub minimum_gateway_performance: Option<u8>,

    /// Mostly debug-related option to increase default traffic rate so that you would not need to
    /// modify config post init
    #[clap(long, hide = true)]
    pub fastmode: bool,

    /// Disable loop cover traffic and the Poisson rate limiter (for debugging only)
    #[clap(long, hide = true)]
    pub no_cover: bool,

    /// Sets the address to report statistics
    #[clap(long, hide = true)]
    pub stats_reporting_address: Option<Recipient>,

    /// Sets the forget me flag
    #[clap(long, hide = true, default_value_t = false)]
    pub forget_me: bool,
}

pub struct InitResultsWithConfig<T> {
    pub config: T,
    pub init_results: InitResults,
}

pub async fn initialise_client<C>(
    init_args: C::InitArgs,
    user_agent: Option<UserAgent>,
    key_passphrase: Option<Passphrase>,
    database_key: Option<&nym_sqlcipher::DatabaseKey>,
) -> Result<InitResultsWithConfig<C::Config>, C::Error>
where
    C: InitialisableClient,
    <C as CliClient>::Config: std::fmt::Debug,
    <C as InitialisableClient>::InitArgs: std::fmt::Debug,
{
    info!("initialising {} client", C::NAME);

    let common_args = init_args.as_ref();
    let id = &common_args.id;

    if C::default_config_path(id).exists() {
        eprintln!("{} client \"{id}\" was already initialised before", C::NAME);
        return Err(ClientCoreError::AlreadyInitialised {
            client_id: id.to_string(),
        }
        .into());
    }

    C::initialise_storage_paths(id)?;

    // Attempt to use a user-provided gateway, if possible
    let user_chosen_gateway_id = common_args.gateway;
    tracing::debug!("User chosen gateway id: {user_chosen_gateway_id:?}");

    // Load and potentially override config
    tracing::debug!("Init arguments: {init_args:#?}");
    let config = C::construct_config(&init_args);
    tracing::debug!("Constructed config: {config:#?}");
    let paths = config.common_paths();
    let core = config.core_config();

    let selection_spec = GatewaySelectionSpecification::new(
        user_chosen_gateway_id.map(|id| id.to_base58_string()),
        Some(common_args.latency_based_selection),
        ListenerOptions {
            address_family: core.debug.gateway_connection.address_family,
            no_hostname: false,
            plain_ws: !common_args.force_tls_gateway,
        },
    );
    tracing::debug!("Gateway selection specification: {selection_spec:?}");

    tracing::info!(
        "Using nym-api: {}",
        core.client
            .nym_api_urls
            .iter()
            .map(|url| url.as_str())
            .collect::<Vec<&str>>()
            .join(",")
    );

    let key_store = OnDiskKeys::with_passphrase(paths.keys.clone(), key_passphrase);
    let details_store =
        setup_fs_gateways_storage(&paths.gateway_registrations, database_key).await?;

    // `ThreadRng` is not `Send`, and this rng is passed into an async fn
    let mut rng = os_rng();
    crate::init::generate_new_client_keys(&mut rng, &key_store).await?;

    // Setup gateway by either registering a new one, or creating a new config from the selected
    // one but with keys kept, or reusing the gateway configuration.
    let available_gateways = if let Some(custom_mixnet) = common_args.custom_mixnet.as_ref() {
        let hardcoded_topology = NymTopology::new_from_file(custom_mixnet).map_err(|source| {
            ClientCoreError::CustomTopologyLoadFailure {
                file_path: custom_mixnet.clone(),
                source,
            }
        })?;
        hardcoded_topology.entry_capable_nodes().cloned().collect()
    } else {
        let minimum_performance = common_args
            .minimum_gateway_performance
            .unwrap_or(core.debug.topology.minimum_gateway_performance);

        crate::init::helpers::gateways_for_init(
            &core.client.nym_api_urls,
            user_agent,
            minimum_performance,
            core.debug.topology.ignore_ingress_epoch_role,
            None,
        )
        .await?
    };

    let gateway_setup = GatewaySetup::New {
        specification: selection_spec,
        available_gateways,
        listener_connect_timeout: core.debug.gateway_connection.listener_connect_timeout,
        #[cfg(unix)]
        connection_fd_callback: None,
    };

    let init_details =
        crate::init::setup_gateway(gateway_setup, &key_store, &details_store).await?;

    // TODO: ask the service provider we specified for its interface version and set it in the config
    let config_save_location = config.default_store_location();
    if let Err(err) = config.save_to(&config_save_location) {
        return Err(ClientCoreError::ConfigSaveFailure {
            typ: C::NAME.to_string(),
            id: id.to_string(),
            path: config_save_location,
            source: err,
        }
        .into());
    }

    eprintln!(
        "Saved configuration file to {}",
        config_save_location.display()
    );

    let address = init_details.client_address();

    let GatewayDetails::Remote(gateway_details) = init_details.gateway_registration.details else {
        return Err(ClientCoreError::UnexpectedPersistedCustomGatewayDetails)?;
    };

    let init_results = InitResults::new(
        config.core_config(),
        address,
        &gateway_details,
        init_details.gateway_registration.registration_timestamp,
    );

    set_active_gateway(&details_store, &init_results.gateway_id).await?;

    Ok(InitResultsWithConfig {
        config,
        init_results,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct Cli {
        #[clap(long, value_parser = address_family_parser())]
        address_family: Option<AddressFamily>,
    }

    #[test]
    fn the_address_family_argument_lists_the_permitted_values() {
        let parsed = Cli::try_parse_from(["cli", "--address-family", "ipv4-and-ipv6"]).unwrap();
        assert_eq!(parsed.address_family, Some(AddressFamily::Ipv4AndIpv6));

        let Err(err) = Cli::try_parse_from(["cli", "--address-family", "ipv6"]) else {
            panic!("expected an error")
        };
        let err = err.to_string();
        assert!(err.contains("ipv4-only, ipv4-and-ipv6, ipv6-only"), "{err}");
    }
}
