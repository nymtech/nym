// Copyright 2024 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use crate::BadGateway;
use nym_crypto::asymmetric::ed25519;
use nym_gateway_client::client::GatewayListeners;
use nym_gateway_requests::shared_key::SharedSymmetricKey;
use rand::CryptoRng;
use serde::{Deserialize, Serialize};
use std::fmt::{Display, Formatter};
use std::str::FromStr;
use std::sync::Arc;
use time::Duration;
use time::OffsetDateTime;
use url::Url;
use zeroize::{Zeroize, ZeroizeOnDrop};

pub const REMOTE_GATEWAY_TYPE: &str = "remote";
pub const CUSTOM_GATEWAY_TYPE: &str = "custom";
const GATEWAY_DETAILS_TTL: Duration = Duration::days(7);
const GENERATION_ID_SIZE: usize = 16;

#[derive(Debug, Clone, Default)]
pub struct ActiveGateway {
    pub registration: Option<GatewayRegistration>,
}

#[derive(Debug, Clone)]
pub struct GatewayRegistration {
    pub details: GatewayDetails,
    pub registration_timestamp: OffsetDateTime,
}

impl GatewayRegistration {
    pub fn gateway_id(&self) -> ed25519::PublicKey {
        self.details.gateway_id()
    }
}

impl<'a> From<&'a GatewayRegistration> for RawRegisteredGateway {
    fn from(value: &'a GatewayRegistration) -> Self {
        RawRegisteredGateway {
            gateway_id_bs58: value.details.gateway_id().to_base58_string(),
            registration_timestamp: value.registration_timestamp,
            gateway_type: value.details.typ().to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub enum GatewayDetails {
    /// Standard details of a remote gateway
    Remote(RemoteGatewayDetails),

    /// Custom gateway setup, such as for a client embedded inside gateway itself
    Custom(CustomGatewayDetails),
}

impl From<GatewayDetails> for GatewayRegistration {
    fn from(details: GatewayDetails) -> Self {
        GatewayRegistration {
            details,
            registration_timestamp: OffsetDateTime::now_utc(),
        }
    }
}

impl GatewayDetails {
    pub fn new_remote(
        gateway_id: ed25519::PublicKey,
        shared_key: Arc<SharedSymmetricKey>,
        published_data: GatewayPublishedData,
        generation_id: GenerationId,
    ) -> Self {
        GatewayDetails::Remote(RemoteGatewayDetails {
            gateway_id,
            shared_key,
            published_data,
            generation_id: Some(generation_id),
        })
    }

    pub fn new_custom(gateway_id: ed25519::PublicKey, data: Option<Vec<u8>>) -> Self {
        GatewayDetails::Custom(CustomGatewayDetails { gateway_id, data })
    }

    pub fn gateway_id(&self) -> ed25519::PublicKey {
        match self {
            GatewayDetails::Remote(details) => details.gateway_id,
            GatewayDetails::Custom(details) => details.gateway_id,
        }
    }

    pub fn shared_key(&self) -> Option<&SharedSymmetricKey> {
        match self {
            GatewayDetails::Remote(details) => Some(&details.shared_key),
            GatewayDetails::Custom(_) => None,
        }
    }

    pub fn generation_id(&self) -> Option<GenerationId> {
        match self {
            GatewayDetails::Remote(details) => details.generation_id,
            GatewayDetails::Custom(_) => None,
        }
    }

    pub fn details_exipration(&self) -> Option<OffsetDateTime> {
        match self {
            GatewayDetails::Remote(details) => Some(details.published_data.expiration_timestamp),
            GatewayDetails::Custom(_) => None,
        }
    }

    /// Whether a remote gateway's stored listeners are past their TTL.
    pub fn published_data_expired(&self) -> bool {
        self.details_exipration()
            .is_some_and(|expiration| OffsetDateTime::now_utc() > expiration)
    }

    pub fn is_custom(&self) -> bool {
        matches!(self, GatewayDetails::Custom(..))
    }

    pub fn typ(&self) -> GatewayType {
        match self {
            GatewayDetails::Remote(_) => GatewayType::Remote,
            GatewayDetails::Custom(_) => GatewayType::Custom,
        }
    }
}

#[derive(Debug, Copy, Clone, Default)]
pub enum GatewayType {
    #[default]
    Remote,

    Custom,
}

impl FromStr for GatewayType {
    type Err = BadGateway;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            REMOTE_GATEWAY_TYPE => Ok(GatewayType::Remote),
            CUSTOM_GATEWAY_TYPE => Ok(GatewayType::Custom),
            other => Err(BadGateway::InvalidGatewayType {
                typ: other.to_string(),
            }),
        }
    }
}

impl Display for GatewayType {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            GatewayType::Remote => REMOTE_GATEWAY_TYPE.fmt(f),
            GatewayType::Custom => CUSTOM_GATEWAY_TYPE.fmt(f),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "sqlx", derive(sqlx::FromRow))]
pub struct RawActiveGateway {
    pub active_gateway_id_bs58: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "sqlx", derive(sqlx::FromRow))]
pub struct RawRegisteredGateway {
    pub gateway_id_bs58: String,

    // not necessarily needed but is nice for display purposes
    pub registration_timestamp: OffsetDateTime,

    pub gateway_type: String,
}

#[derive(Debug, Clone, Copy)]
pub struct RegisteredGateway {
    pub gateway_id: ed25519::PublicKey,

    pub registration_timestamp: OffsetDateTime,

    pub gateway_type: GatewayType,
}

#[derive(Debug, Clone)]
pub struct GatewayPublishedData {
    pub listeners: GatewayListeners,
    pub expiration_timestamp: OffsetDateTime,
}

impl GatewayPublishedData {
    pub fn new(listeners: GatewayListeners) -> GatewayPublishedData {
        GatewayPublishedData {
            listeners,
            expiration_timestamp: OffsetDateTime::now_utc() + GATEWAY_DETAILS_TTL,
        }
    }
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[cfg_attr(feature = "sqlx", derive(sqlx::FromRow))]
pub struct RawGatewayPublishedData {
    pub gateway_listener: String,
    pub fallback_listener: Option<String>,
    /// Listeners 3 to 6, separated by single spaces.
    #[serde(default)]
    pub additional_listeners: Option<String>,
    pub expiration_timestamp: OffsetDateTime,
}

impl<'a> From<&'a GatewayPublishedData> for RawGatewayPublishedData {
    fn from(value: &'a GatewayPublishedData) -> Self {
        let additional = value.listeners.additional();
        let additional_listeners = (!additional.is_empty()).then(|| {
            additional
                .iter()
                .map(Url::as_str)
                .collect::<Vec<_>>()
                .join(" ")
        });
        Self {
            gateway_listener: value.listeners.primary().to_string(),
            fallback_listener: value.listeners.fallback().map(|uri| uri.to_string()),
            additional_listeners,
            expiration_timestamp: value.expiration_timestamp,
        }
    }
}

fn parse_listener(raw_listener: &str) -> Result<Url, BadGateway> {
    Url::parse(raw_listener).map_err(|source| BadGateway::MalformedListenerNoId {
        raw_listener: raw_listener.to_owned(),
        source,
    })
}

impl TryFrom<RawGatewayPublishedData> for GatewayPublishedData {
    type Error = BadGateway;

    fn try_from(value: RawGatewayPublishedData) -> Result<Self, Self::Error> {
        let raw_listeners = std::iter::once(value.gateway_listener.as_str())
            .chain(value.fallback_listener.as_deref())
            .chain(
                value
                    .additional_listeners
                    .as_deref()
                    .into_iter()
                    .flat_map(str::split_whitespace),
            );
        let listeners = raw_listeners
            .map(parse_listener)
            .collect::<Result<Vec<_>, _>>()?;

        Ok(GatewayPublishedData {
            listeners: GatewayListeners::new(listeners)
                .map_err(|source| BadGateway::InvalidListenerList { source })?,
            expiration_timestamp: value.expiration_timestamp,
        })
    }
}

#[derive(Debug, Zeroize, ZeroizeOnDrop, Serialize, Deserialize)]
#[cfg_attr(feature = "sqlx", derive(sqlx::FromRow))]
pub struct RawRemoteGatewayDetails {
    pub gateway_id_bs58: String,
    pub derived_aes256_gcm_siv_key: Vec<u8>,
    pub generation_id: Option<Vec<u8>>,
    #[zeroize(skip)]
    #[cfg_attr(feature = "sqlx", sqlx(flatten))]
    pub published_data: RawGatewayPublishedData,
}

impl TryFrom<RawRemoteGatewayDetails> for RemoteGatewayDetails {
    type Error = BadGateway;

    fn try_from(value: RawRemoteGatewayDetails) -> Result<Self, Self::Error> {
        let gateway_id =
            ed25519::PublicKey::from_base58_string(&value.gateway_id_bs58).map_err(|source| {
                BadGateway::MalformedGatewayIdentity {
                    gateway_id: value.gateway_id_bs58.clone(),
                    source,
                }
            })?;

        let shared_key = SharedSymmetricKey::try_from_bytes(&value.derived_aes256_gcm_siv_key)
            .map_err(|source| BadGateway::MalformedSharedKeys {
                gateway_id: value.gateway_id_bs58.clone(),
                source,
            })?;

        let generation_id = value
            .generation_id
            .as_deref()
            .map(|bytes| {
                bytes
                    .try_into()
                    .map(GenerationId)
                    .map_err(|_| BadGateway::MalformedGenerationId {
                        gateway_id: value.gateway_id_bs58.clone(),
                        length: bytes.len(),
                    })
            })
            .transpose()?;

        Ok(RemoteGatewayDetails {
            gateway_id,
            shared_key: Arc::new(shared_key),
            published_data: value.published_data.clone().try_into()?,
            generation_id,
        })
    }
}

impl<'a> From<&'a RemoteGatewayDetails> for RawRemoteGatewayDetails {
    fn from(value: &'a RemoteGatewayDetails) -> Self {
        RawRemoteGatewayDetails {
            gateway_id_bs58: value.gateway_id.to_base58_string(),
            derived_aes256_gcm_siv_key: value.shared_key.to_bytes(),
            generation_id: value.generation_id.map(|id| id.0.to_vec()),
            published_data: (&value.published_data).into(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct RemoteGatewayDetails {
    pub gateway_id: ed25519::PublicKey,

    pub shared_key: Arc<SharedSymmetricKey>,

    pub published_data: GatewayPublishedData,

    /// None for a registration that uses the client's root keys.
    pub generation_id: Option<GenerationId>,
}

/// Selects the generation of the keys a client derives for one gateway registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GenerationId([u8; GENERATION_ID_SIZE]);

impl GenerationId {
    /// A fresh random generation id; every registration, refresh and LP start draws it from the OS random generator.
    pub fn new_random<R: CryptoRng>(rng: &mut R) -> GenerationId {
        let mut bytes = [0; GENERATION_ID_SIZE];
        rng.fill_bytes(&mut bytes);
        GenerationId(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; GENERATION_ID_SIZE] {
        &self.0
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "sqlx", derive(sqlx::FromRow))]
pub struct RawCustomGatewayDetails {
    pub gateway_id_bs58: String,
    pub data: Option<Vec<u8>>,
}

impl TryFrom<RawCustomGatewayDetails> for CustomGatewayDetails {
    type Error = BadGateway;

    fn try_from(value: RawCustomGatewayDetails) -> Result<Self, Self::Error> {
        let gateway_id =
            ed25519::PublicKey::from_base58_string(&value.gateway_id_bs58).map_err(|source| {
                BadGateway::MalformedGatewayIdentity {
                    gateway_id: value.gateway_id_bs58.clone(),
                    source,
                }
            })?;

        Ok(CustomGatewayDetails {
            gateway_id,
            data: value.data,
        })
    }
}

impl<'a> From<&'a CustomGatewayDetails> for RawCustomGatewayDetails {
    fn from(value: &'a CustomGatewayDetails) -> Self {
        RawCustomGatewayDetails {
            gateway_id_bs58: value.gateway_id.to_base58_string(),
            // I don't know what to feel about that clone here given it might contain possibly sensitive data
            data: value.data.clone(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct CustomGatewayDetails {
    pub gateway_id: ed25519::PublicKey,
    pub data: Option<Vec<u8>>,
}

impl CustomGatewayDetails {
    pub fn new(gateway_id: ed25519::PublicKey) -> CustomGatewayDetails {
        Self {
            gateway_id,
            data: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nym_test_utils::helpers::dummy_ed25519_keypair;

    #[test]
    fn generation_id_of_wrong_length_is_rejected() {
        let raw = RawRemoteGatewayDetails {
            gateway_id_bs58: dummy_ed25519_keypair(1).public_key().to_base58_string(),
            derived_aes256_gcm_siv_key: vec![1; 32],
            generation_id: Some(vec![0; GENERATION_ID_SIZE - 1]),
            published_data: RawGatewayPublishedData {
                gateway_listener: "ws://127.0.0.1:9000".to_string(),
                fallback_listener: None,
                additional_listeners: None,
                expiration_timestamp: OffsetDateTime::now_utc(),
            },
        };

        assert!(matches!(
            RemoteGatewayDetails::try_from(raw),
            Err(BadGateway::MalformedGenerationId { length, .. }) if length == GENERATION_ID_SIZE - 1
        ));
    }

    fn published_data(listeners: &[&str]) -> GatewayPublishedData {
        GatewayPublishedData::new(
            GatewayListeners::new(listeners.iter().map(|url| url.parse().unwrap()).collect())
                .unwrap(),
        )
    }

    #[test]
    fn six_listeners_round_trip_with_the_first_two_in_the_old_columns() {
        let listeners = [
            "wss://[2001:db8::1]:9001/",
            "wss://1.2.3.4:9001/",
            "wss://gateway.example:9001/",
            "ws://[2001:db8::1]:9000/",
            "ws://1.2.3.4:9000/",
            "ws://gateway.example:9000/",
        ];
        let raw = RawGatewayPublishedData::from(&published_data(&listeners));
        assert_eq!(raw.gateway_listener, listeners[0]);
        assert_eq!(raw.fallback_listener.as_deref(), Some(listeners[1]));
        assert_eq!(
            raw.additional_listeners.as_deref(),
            Some(listeners[2..].join(" ").as_str())
        );

        let loaded = GatewayPublishedData::try_from(raw).unwrap();
        let loaded: Vec<&str> = loaded.listeners.entries().map(Url::as_str).collect();
        assert_eq!(loaded, listeners);
    }

    #[test]
    fn two_listeners_leave_the_new_column_empty() {
        let raw = RawGatewayPublishedData::from(&published_data(&[
            "wss://1.2.3.4:9001/",
            "ws://1.2.3.4:9000/",
        ]));
        assert_eq!(raw.additional_listeners, None);
    }

    #[test]
    fn a_row_from_an_older_client_reads_as_its_pair() {
        let raw = RawGatewayPublishedData {
            gateway_listener: "wss://gateway.example:9001".to_string(),
            fallback_listener: Some("ws://1.2.3.4:9000".to_string()),
            additional_listeners: None,
            expiration_timestamp: OffsetDateTime::now_utc(),
        };
        let loaded = GatewayPublishedData::try_from(raw).unwrap();
        assert_eq!(
            loaded.listeners.primary().as_str(),
            "wss://gateway.example:9001/"
        );
        assert_eq!(
            loaded.listeners.fallback().map(Url::as_str),
            Some("ws://1.2.3.4:9000/")
        );
        assert!(loaded.listeners.additional().is_empty());
    }

    #[test]
    fn a_malformed_additional_listener_is_rejected() {
        let raw = RawGatewayPublishedData {
            gateway_listener: "wss://1.2.3.4:9001".to_string(),
            fallback_listener: Some("ws://1.2.3.4:9000".to_string()),
            additional_listeners: Some("not-a-url".to_string()),
            expiration_timestamp: OffsetDateTime::now_utc(),
        };
        assert!(matches!(
            GatewayPublishedData::try_from(raw),
            Err(BadGateway::MalformedListenerNoId { .. })
        ));
    }
}
