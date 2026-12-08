// Copyright 2024 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use nym_client_core::client::base_client::storage::gateways_storage::{
    BadGateway, GatewayDetails, GatewayPublishedData, GatewayRegistration, RawGatewayPublishedData,
    RawRemoteGatewayDetails, RemoteGatewayDetails,
};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use zeroize::Zeroize;

// a more nested struct since we only have a single gateway type in wasm (no 'custom')
#[derive(Debug, Clone, Serialize, Deserialize, Zeroize)]
pub struct WasmRawRegisteredGateway {
    pub gateway_id_bs58: String,

    #[zeroize(skip)]
    pub registration_timestamp: OffsetDateTime,

    #[serde(default)]
    pub derived_aes256_gcm_siv_key: Vec<u8>,

    /// None for a registration that uses the client's root keys, including any stored without this field.
    #[serde(default)]
    pub generation_id: Option<Vec<u8>>,

    #[zeroize(skip)]
    pub published_data: WasmRawGatewayPublishedData,
}

impl TryFrom<WasmRawRegisteredGateway> for GatewayRegistration {
    type Error = BadGateway;

    fn try_from(value: WasmRawRegisteredGateway) -> Result<Self, Self::Error> {
        // offload some parsing to an existing impl
        let raw_remote = RawRemoteGatewayDetails {
            gateway_id_bs58: value.gateway_id_bs58,
            derived_aes256_gcm_siv_key: value.derived_aes256_gcm_siv_key,
            generation_id: value.generation_id,
            published_data: RawGatewayPublishedData {
                gateway_listener: value.published_data.gateway_listener,
                fallback_listener: value.published_data.fallback_listener,
                additional_listeners: value.published_data.additional_listeners,
                expiration_timestamp: value.published_data.expiration_timestamp,
            },
        };
        let remote: RemoteGatewayDetails = raw_remote.try_into()?;

        Ok(GatewayRegistration {
            details: GatewayDetails::Remote(remote),
            registration_timestamp: value.registration_timestamp,
        })
    }
}

impl<'a> From<&'a GatewayRegistration> for WasmRawRegisteredGateway {
    fn from(value: &'a GatewayRegistration) -> Self {
        let GatewayDetails::Remote(remote_details) = &value.details else {
            panic!("somehow obtained custom gateway registration in wasm!")
        };

        let derived_aes256_gcm_siv_key = remote_details.shared_key.to_bytes().to_vec();

        WasmRawRegisteredGateway {
            gateway_id_bs58: remote_details.gateway_id.to_string(),
            registration_timestamp: value.registration_timestamp,
            derived_aes256_gcm_siv_key,
            generation_id: remote_details
                .generation_id
                .map(|id| id.as_bytes().to_vec()),
            published_data: (&remote_details.published_data).into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WasmRawGatewayPublishedData {
    pub gateway_listener: String,

    pub fallback_listener: Option<String>,

    /// Listeners 3 to 6, separated by single spaces. Absent in records an older client wrote.
    #[serde(default)]
    pub additional_listeners: Option<String>,

    pub expiration_timestamp: OffsetDateTime,
}

impl<'a> From<&'a GatewayPublishedData> for WasmRawGatewayPublishedData {
    fn from(value: &'a GatewayPublishedData) -> Self {
        let raw = RawGatewayPublishedData::from(value);
        WasmRawGatewayPublishedData {
            gateway_listener: raw.gateway_listener,
            fallback_listener: raw.fallback_listener,
            additional_listeners: raw.additional_listeners,
            expiration_timestamp: raw.expiration_timestamp,
        }
    }
}
