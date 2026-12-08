// Copyright 2024 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use super::types::GatewayInfo;
use crate::cli_helpers::{CliClient, CliClientConfig};
use crate::client::base_client::non_wasm_helpers::setup_fs_gateways_storage;
use crate::client::base_client::storage::helpers::{
    get_active_gateway_identity, get_gateway_registrations,
};
use nym_client_core_gateways_storage::{GatewayDetails, GatewayType};
use serde::{Deserialize, Serialize};
use std::fmt::{Display, Formatter};

#[derive(clap::Args, Debug, Clone)]
pub struct CommonClientListGatewaysArgs {
    /// Id of client we want to list gateways for.
    #[clap(long)]
    pub id: String,
}

#[derive(Serialize, Deserialize)]
#[serde(transparent)]
pub struct RegisteredGateways(Vec<GatewayInfo>);

impl Display for RegisteredGateways {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        for (i, gateway) in self.0.iter().enumerate() {
            writeln!(f, "[{i}]: {gateway}")?;
        }
        Ok(())
    }
}

pub async fn list_gateways<C, A>(
    args: A,
    database_key: Option<&nym_sqlcipher::DatabaseKey>,
) -> Result<RegisteredGateways, C::Error>
where
    A: AsRef<CommonClientListGatewaysArgs>,
    C: CliClient,
{
    let common_args = args.as_ref();
    let id = &common_args.id;

    let config = C::try_load_current_config(id).await?;
    let paths = config.common_paths();

    let details_store =
        setup_fs_gateways_storage(&paths.gateway_registrations, database_key).await?;

    let active_gateway = get_active_gateway_identity(&details_store).await?;

    let gateways = get_gateway_registrations(&details_store).await?;
    let mut info = Vec::with_capacity(gateways.len());
    for gateway in gateways {
        match gateway.details {
            GatewayDetails::Remote(remote_details) => info.push(GatewayInfo {
                registration: gateway.registration_timestamp,
                identity: remote_details.gateway_id,
                active: active_gateway == Some(remote_details.gateway_id),
                typ: GatewayType::Remote.to_string(),
                endpoint: Some(remote_details.published_data.listeners.primary().clone()),
                fallback_endpoint: remote_details.published_data.listeners.fallback().cloned(),
                additional_endpoints: remote_details
                    .published_data
                    .listeners
                    .additional()
                    .to_vec(),
            }),
            GatewayDetails::Custom(_) => info.push(GatewayInfo {
                registration: gateway.registration_timestamp,
                identity: gateway.details.gateway_id(),
                active: active_gateway == Some(gateway.details.gateway_id()),
                typ: gateway.details.typ().to_string(),
                endpoint: None,
                fallback_endpoint: None,
                additional_endpoints: Vec::new(),
            }),
        };
    }

    Ok(RegisteredGateways(info))
}
