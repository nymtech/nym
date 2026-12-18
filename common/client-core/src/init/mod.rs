// Copyright 2022-2024 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! Collection of initialization steps used by client implementations

use crate::client::base_client::storage::helpers::{
    has_gateway_details, load_active_gateway_details, load_client_keys, load_gateway_details,
    store_gateway_details, update_stored_gateway_keys, update_stored_published_data_gateway,
};
use crate::client::key_manager::ClientKeys;
use crate::client::key_manager::gateway_keys::GatewayClientKeys;
use crate::client::key_manager::persistence::KeyStore;
use crate::error::ClientCoreError;
use crate::init::helpers::{
    choose_gateway_by_latency, get_specified_gateway, uniformly_random_gateway,
};
use crate::init::types::{
    GatewaySelectionSpecification, GatewaySetup, InitialisationResult, ListenerOptions,
    SelectedGateway, connect_listeners, gateway_listeners, key_refresh_published_data,
};
use nym_client_core_gateways_storage::{GatewayDetails, GatewayRegistration};
use nym_client_core_gateways_storage::{GatewayPublishedData, GatewaysDetailsStore, GenerationId};
use nym_crypto::rng::os_rng;
use nym_gateway_client::client::InitGatewayClient;
use nym_topology::node::RoutingNode;
use rand::CryptoRng;
use serde::Serialize;
use std::time::Duration;
#[cfg(unix)]
use std::{os::fd::RawFd, sync::Arc};

pub mod helpers;
pub mod types;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod websockets;

// helpers for error wrapping

pub async fn generate_new_client_keys<K, R>(
    rng: &mut R,
    key_store: &K,
) -> Result<(), ClientCoreError>
where
    R: CryptoRng,
    K: KeyStore,
{
    ClientKeys::generate_new(rng)
        .persist_keys(key_store)
        .await
        .map_err(|source| ClientCoreError::KeyStoreError {
            source: Box::new(source),
        })
}

async fn setup_new_gateway<K, D>(
    key_store: &K,
    details_store: &D,
    selection_specification: GatewaySelectionSpecification,
    available_gateways: Vec<RoutingNode>,
    listener_connect_timeout: Duration,
    #[cfg(unix)] connection_fd_callback: Option<Arc<dyn Fn(RawFd) + Send + Sync>>,
) -> Result<InitialisationResult, ClientCoreError>
where
    K: KeyStore,
    D: GatewaysDetailsStore,
{
    tracing::trace!("Setting up new gateway");

    // if we're setting up new gateway, we must have had generated long-term client keys before
    let client_keys = load_client_keys(key_store).await?;

    // the OS rng rather than `rand::rng()`: this is held across the `.await`s below, and
    // rand 0.10's `ThreadRng` is not `Send`.
    let mut rng = os_rng();

    let selected_gateway = match selection_specification {
        GatewaySelectionSpecification::UniformRemote { options } => {
            let gateway = uniformly_random_gateway(&mut rng, &available_gateways, options)?;
            SelectedGateway::from_topology_node(gateway, options)?
        }
        GatewaySelectionSpecification::RemoteByLatency { options } => {
            let gateway = choose_gateway_by_latency(&mut rng, &available_gateways, options).await?;
            SelectedGateway::from_topology_node(gateway, options)?
        }
        GatewaySelectionSpecification::Specified { options, identity } => {
            let gateway = get_specified_gateway(&identity, &available_gateways)?;
            SelectedGateway::from_topology_node(gateway, options)?
        }
        GatewaySelectionSpecification::Custom {
            gateway_identity,
            additional_data,
        } => SelectedGateway::custom(gateway_identity, additional_data)?,
    };

    // check if we already have details associated with this particular gateway
    // and if so, see if we can overwrite it
    let selected_id = selected_gateway.gateway_id().to_base58_string();
    if has_gateway_details(details_store, &selected_id).await? {
        return Err(ClientCoreError::AlreadyRegistered {
            gateway_id: selected_id,
        });
    }

    let (gateway_details, gateway_keys, authenticated_ephemeral_client) = match selected_gateway {
        SelectedGateway::Remote {
            gateway_id,

            gateway_listeners,
        } => {
            // if we're using a 'normal' gateway setup, do register.
            // random even for a first registration, so registering again never brings back an
            // identity the gateway has seen before
            let generation_id = GenerationId::new_random(&mut rng);
            let gateway_keys = client_keys.gateway_keys(gateway_id, Some(generation_id));

            let registration = helpers::register_with_gateway(
                gateway_id,
                gateway_listeners.clone(),
                gateway_keys.identity_keypair(),
                listener_connect_timeout,
                #[cfg(unix)]
                connection_fd_callback,
            )
            .await?;
            (
                GatewayDetails::new_remote(
                    gateway_id,
                    registration.shared_keys,
                    GatewayPublishedData::new(gateway_listeners),
                    generation_id,
                ),
                gateway_keys,
                Some(registration.authenticated_ephemeral_client),
            )
        }
        SelectedGateway::Custom {
            gateway_id,
            additional_data,
        } => (
            GatewayDetails::new_custom(gateway_id, additional_data),
            client_keys.gateway_keys(gateway_id, None),
            None,
        ),
    };

    let gateway_registration = gateway_details.into();

    // persist gateway details
    store_gateway_details(details_store, &gateway_registration).await?;

    Ok(InitialisationResult {
        gateway_registration,
        gateway_keys,
        authenticated_ephemeral_client,
    })
}

/// Registers again with a gateway that has a stored registration, legacy or derived, under the
/// keys of a newly drawn generation id. It dials the gateway's current topology entry under the
/// current rules, or the stored listeners when the gateway is not in `available_gateways`, and
/// stores the list it dialled.
async fn refresh_gateway_keys<K, D>(
    key_store: &K,
    details_store: &D,
    gateway_id: Option<String>,
    available_gateways: Vec<RoutingNode>,
    options: ListenerOptions,
    listener_connect_timeout: Duration,
    #[cfg(unix)] connection_fd_callback: Option<Arc<dyn Fn(RawFd) + Send + Sync>>,
) -> Result<InitialisationResult, ClientCoreError>
where
    K: KeyStore,
    D: GatewaysDetailsStore,
{
    tracing::trace!("Refreshing gateway keys");

    let registration = load_gateway_registration(details_store, gateway_id).await?;
    let gateway_id = registration.gateway_id();
    let GatewayDetails::Remote(details) = registration.details else {
        return Err(ClientCoreError::CustomGatewayKeyRefresh {
            gateway_id: gateway_id.to_base58_string(),
        });
    };

    let topology_node = available_gateways
        .iter()
        .find(|node| node.identity_key == gateway_id);
    let published_data =
        key_refresh_published_data(&details.published_data, topology_node, options).ok_or_else(
            || ClientCoreError::NoUsableListener {
                gateway_id: gateway_id.to_base58_string(),
            },
        )?;

    let client_keys = load_client_keys(key_store).await?;
    let generation_id = GenerationId::new_random(&mut os_rng());
    let gateway_keys = client_keys.gateway_keys(gateway_id, Some(generation_id));

    let new_registration = helpers::register_with_gateway(
        gateway_id,
        published_data.listeners.clone(),
        gateway_keys.identity_keypair(),
        listener_connect_timeout,
        #[cfg(unix)]
        connection_fd_callback,
    )
    .await?;

    // replaced only once the new registration has succeeded, so a failed refresh leaves the old
    // one usable
    update_stored_gateway_keys(
        details_store,
        &gateway_id,
        generation_id,
        new_registration.shared_keys.clone(),
    )
    .await?;
    update_stored_published_data_gateway(details_store, &gateway_id, &published_data).await?;

    let gateway_registration = GatewayRegistration {
        details: GatewayDetails::new_remote(
            gateway_id,
            new_registration.shared_keys,
            published_data,
            generation_id,
        ),
        registration_timestamp: registration.registration_timestamp,
    };

    Ok(InitialisationResult {
        gateway_registration,
        gateway_keys,
        authenticated_ephemeral_client: Some(new_registration.authenticated_ephemeral_client),
    })
}

/// Stores the listeners of the gateway's current topology entry under the current settings. A
/// stored list without a `ws://` entry keeps TLS required, as at start and at key refresh.
pub async fn refresh_gateway_published_data<D>(
    details_store: &D,
    registration: GatewayRegistration,
    available_gateways: Vec<RoutingNode>,
    options: ListenerOptions,
) -> Result<(), ClientCoreError>
where
    D: GatewaysDetailsStore,
{
    let gateway_id = registration.gateway_id().to_base58_string();
    tracing::trace!("Updating gateway details : {gateway_id}");

    let gateway = get_specified_gateway(&gateway_id, &available_gateways)?;
    let new_listeners = match &registration.details {
        GatewayDetails::Remote(details) => {
            connect_listeners(&details.published_data.listeners, &gateway, options).ok_or_else(
                || ClientCoreError::NoUsableListener {
                    gateway_id: gateway_id.clone(),
                },
            )?
        }
        _ => gateway_listeners(&gateway, options)?,
    };
    let new_published_data = GatewayPublishedData::new(new_listeners);

    // update gateway details
    update_stored_published_data_gateway(
        details_store,
        &registration.gateway_id(),
        &new_published_data,
    )
    .await?;

    Ok(())
}

/// Loads the registration with the given gateway, or with the active one when none is given.
async fn load_gateway_registration<D>(
    details_store: &D,
    gateway_id: Option<String>,
) -> Result<GatewayRegistration, ClientCoreError>
where
    D: GatewaysDetailsStore,
{
    if let Some(gateway_id) = gateway_id {
        load_gateway_details(details_store, &gateway_id).await
    } else {
        load_active_gateway_details(details_store)
            .await?
            .registration
            .ok_or(ClientCoreError::NoActiveGatewaySet)
    }
}

async fn use_loaded_gateway_details<K, D>(
    key_store: &K,
    details_store: &D,
    gateway_id: Option<String>,
) -> Result<InitialisationResult, ClientCoreError>
where
    K: KeyStore,
    D: GatewaysDetailsStore,
{
    let loaded_details = load_gateway_registration(details_store, gateway_id).await?;
    let loaded_keys = load_client_keys(key_store).await?;

    // no need to persist anything as we got everything from the storage
    Ok(InitialisationResult::new_loaded(
        loaded_details,
        &loaded_keys,
    ))
}

fn reuse_gateway_connection(
    authenticated_ephemeral_client: InitGatewayClient,
    gateway_registration: GatewayRegistration,
    gateway_keys: GatewayClientKeys,
) -> InitialisationResult {
    InitialisationResult {
        gateway_registration,
        gateway_keys,
        authenticated_ephemeral_client: Some(authenticated_ephemeral_client),
    }
}

pub async fn setup_gateway<K, D>(
    setup: GatewaySetup,
    key_store: &K,
    details_store: &D,
) -> Result<InitialisationResult, ClientCoreError>
where
    K: KeyStore,
    D: GatewaysDetailsStore,
{
    tracing::debug!("Setting up gateway");
    match setup {
        GatewaySetup::MustLoad { gateway_id } => {
            tracing::debug!("GatewaySetup::MustLoad with id: {gateway_id:?}");
            use_loaded_gateway_details(key_store, details_store, gateway_id).await
        }
        GatewaySetup::RefreshKeys {
            gateway_id,
            available_gateways,
            options,
            listener_connect_timeout,
            #[cfg(unix)]
            connection_fd_callback,
        } => {
            tracing::debug!("GatewaySetup::RefreshKeys with id: {gateway_id:?}");
            refresh_gateway_keys(
                key_store,
                details_store,
                gateway_id,
                available_gateways,
                options,
                listener_connect_timeout,
                #[cfg(unix)]
                connection_fd_callback,
            )
            .await
        }
        GatewaySetup::New {
            specification,
            available_gateways,
            listener_connect_timeout,
            #[cfg(unix)]
            connection_fd_callback,
        } => {
            tracing::debug!("GatewaySetup::New with spec: {specification:?}");
            setup_new_gateway(
                key_store,
                details_store,
                specification,
                available_gateways,
                listener_connect_timeout,
                #[cfg(unix)]
                connection_fd_callback,
            )
            .await
        }
        GatewaySetup::ReuseConnection {
            authenticated_ephemeral_client,
            gateway_details,
            gateway_keys,
        } => {
            tracing::debug!("GatewaySetup::ReuseConnection");
            Ok(reuse_gateway_connection(
                *authenticated_ephemeral_client,
                *gateway_details,
                gateway_keys,
            ))
        }
    }
}

pub fn output_to_json<T: Serialize>(init_results: &T, output_file: &str) {
    match std::fs::File::create(output_file) {
        Ok(file) => match serde_json::to_writer_pretty(file, init_results) {
            Ok(_) => println!("Saved: {output_file}"),
            Err(err) => eprintln!("Could not save {output_file}: {err}"),
        },
        Err(err) => eprintln!("Could not save {output_file}: {err}"),
    }
}
