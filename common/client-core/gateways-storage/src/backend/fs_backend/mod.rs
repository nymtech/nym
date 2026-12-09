// Copyright 2024 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use crate::{
    ActiveGateway, BadGateway, GatewayDetails, GatewayPublishedData, GatewayRegistration,
    GatewayType, GatewaysDetailsStore, GenerationId, StorageError,
};
use async_trait::async_trait;
use manager::StorageManager;
use nym_crypto::asymmetric::ed25519;
use nym_gateway_requests::shared_key::SharedSymmetricKey;
use std::path::Path;
use std::sync::Arc;
use zeroize::Zeroizing;

pub mod error;
mod manager;

#[derive(Clone)]
pub struct OnDiskGatewaysDetails {
    manager: StorageManager,
}

impl OnDiskGatewaysDetails {
    /// Opens the gateway registrations database at `database_path`. With `key`, it's encrypted
    /// with SQLCipher using the raw 256-bit key, and an existing plaintext database is encrypted in
    /// place first.
    pub async fn init<P: AsRef<Path>>(
        database_path: P,
        key: Option<&nym_sqlcipher::DatabaseKey>,
    ) -> Result<Self, StorageError> {
        Ok(OnDiskGatewaysDetails {
            manager: StorageManager::init(database_path, key).await?,
        })
    }
}

#[async_trait]
impl GatewaysDetailsStore for OnDiskGatewaysDetails {
    type StorageError = error::StorageError;

    async fn has_gateway_details(&self, gateway_id: &str) -> Result<bool, Self::StorageError> {
        Ok(self
            .manager
            .maybe_get_registered_gateway(gateway_id)
            .await?
            .is_some())
    }

    async fn active_gateway(&self) -> Result<ActiveGateway, Self::StorageError> {
        let raw_active = self.manager.get_active_gateway().await?;
        let registration = match raw_active.active_gateway_id_bs58 {
            None => None,
            Some(gateway_id) => Some(self.load_gateway_details(&gateway_id).await?),
        };

        Ok(ActiveGateway { registration })
    }

    async fn set_active_gateway(&self, gateway_id: &str) -> Result<(), Self::StorageError> {
        if !self.manager.has_registered_gateway(gateway_id).await? {
            return Err(StorageError::GatewayDoesNotExist {
                gateway_id: gateway_id.to_string(),
            });
        }
        Ok(self.manager.set_active_gateway(Some(gateway_id)).await?)
    }

    async fn all_gateways(&self) -> Result<Vec<GatewayRegistration>, Self::StorageError> {
        let identities = self.manager.registered_gateways().await?;
        let mut registered = Vec::with_capacity(identities.len());
        for gateway_id in identities {
            registered.push(self.load_gateway_details(&gateway_id).await?)
        }

        Ok(registered)
    }

    async fn all_gateways_identities(&self) -> Result<Vec<ed25519::PublicKey>, Self::StorageError> {
        Ok(self
            .manager
            .registered_gateways()
            .await?
            .into_iter()
            .map(|gateway_id| {
                gateway_id
                    .as_str()
                    .parse()
                    .map_err(|source| BadGateway::MalformedGatewayIdentity { gateway_id, source })
            })
            .collect::<Result<_, _>>()?)
    }

    async fn load_gateway_details(
        &self,
        gateway_id: &str,
    ) -> Result<GatewayRegistration, Self::StorageError> {
        let raw_registration = self.manager.must_get_registered_gateway(gateway_id).await?;
        let typ: GatewayType = raw_registration.gateway_type.parse()?;

        let details = match typ {
            GatewayType::Remote => {
                let raw_details = self.manager.get_remote_gateway_details(gateway_id).await?;
                GatewayDetails::Remote(raw_details.try_into()?)
            }
            GatewayType::Custom => {
                let raw_details = self.manager.get_custom_gateway_details(gateway_id).await?;
                GatewayDetails::Custom(raw_details.try_into()?)
            }
        };

        Ok(GatewayRegistration {
            details,
            registration_timestamp: raw_registration.registration_timestamp,
        })
    }

    async fn store_gateway_details(
        &self,
        details: &GatewayRegistration,
    ) -> Result<(), Self::StorageError> {
        let raw_registration = details.into();
        self.manager
            .set_registered_gateway(&raw_registration)
            .await?;

        match &details.details {
            GatewayDetails::Remote(remote_details) => {
                let raw_details = remote_details.into();
                self.manager
                    .set_remote_gateway_details(&raw_details)
                    .await?;
            }
            GatewayDetails::Custom(custom_details) => {
                let raw_details = custom_details.into();
                self.manager
                    .set_custom_gateway_details(&raw_details)
                    .await?;
            }
        }
        Ok(())
    }

    async fn update_gateway_published_data(
        &self,
        gateway_id: &ed25519::PublicKey,
        published_data: &GatewayPublishedData,
    ) -> Result<(), Self::StorageError> {
        self.manager
            .update_remote_gateway_published_data(
                &gateway_id.to_base58_string(),
                &published_data.into(),
            )
            .await?;
        Ok(())
    }

    async fn update_gateway_keys(
        &self,
        gateway_id: &ed25519::PublicKey,
        generation_id: GenerationId,
        shared_key: Arc<SharedSymmetricKey>,
    ) -> Result<(), Self::StorageError> {
        let shared_key = Zeroizing::new(shared_key.to_bytes());
        self.manager
            .update_remote_gateway_keys(
                &gateway_id.to_base58_string(),
                generation_id.as_bytes(),
                &shared_key,
            )
            .await?;
        Ok(())
    }

    // ideally all of those should be run under a storage tx to ensure storage consistency,
    // but at that point it's fine
    async fn remove_gateway_details(&self, gateway_id: &str) -> Result<(), Self::StorageError> {
        let active = self.manager.get_active_gateway().await?;
        if let Some(currently_active) = &active.active_gateway_id_bs58 {
            if currently_active == gateway_id {
                self.manager.set_active_gateway(None).await?;
            }
        }

        // just try remove it from all tables even if it doesn't actually exist; the details rows
        // reference the registered one, so they go first
        self.manager
            .remove_remote_gateway_details(gateway_id)
            .await?;
        self.manager
            .remove_custom_gateway_details(gateway_id)
            .await?;
        self.manager.remove_registered_gateway(gateway_id).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RemoteGatewayDetails;
    use nym_gateway_client::client::GatewayListeners;
    use nym_test_utils::helpers::{deterministic_rng, dummy_ed25519_keypair};

    async fn in_memory_store() -> OnDiskGatewaysDetails {
        let connection_pool = sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap();
        manager::migrator().run(&connection_pool).await.unwrap();
        OnDiskGatewaysDetails {
            manager: StorageManager { connection_pool },
        }
    }

    fn shared_key(byte: u8) -> Arc<SharedSymmetricKey> {
        Arc::new(SharedSymmetricKey::try_from_bytes(&[byte; 32]).unwrap())
    }

    fn remote_registration(
        gateway_seed: u64,
        generation_id: Option<GenerationId>,
    ) -> GatewayRegistration {
        let listeners = GatewayListeners::single("ws://127.0.0.1:9000".parse().unwrap());
        GatewayDetails::Remote(RemoteGatewayDetails {
            gateway_id: *dummy_ed25519_keypair(gateway_seed).public_key(),
            shared_key: shared_key(1),
            published_data: GatewayPublishedData::new(listeners),
            generation_id,
        })
        .into()
    }

    #[tokio::test]
    async fn generation_id_round_trips() {
        let store = in_memory_store().await;
        let generation_ids = [
            None,
            Some(GenerationId::new_random(&mut deterministic_rng())),
        ];

        for (gateway_seed, generation_id) in (1..).zip(generation_ids) {
            let registration = remote_registration(gateway_seed, generation_id);
            store.store_gateway_details(&registration).await.unwrap();

            let loaded = store
                .load_gateway_details(&registration.gateway_id().to_base58_string())
                .await
                .unwrap();
            assert_eq!(loaded.details.generation_id(), generation_id);
        }
    }

    #[tokio::test]
    async fn updating_gateway_keys_keeps_the_gateway_registered_and_active() {
        let store = in_memory_store().await;
        let mut rng = deterministic_rng();
        let registration = remote_registration(1, Some(GenerationId::new_random(&mut rng)));
        let gateway_id = registration.gateway_id();
        store.store_gateway_details(&registration).await.unwrap();
        store
            .set_active_gateway(&gateway_id.to_base58_string())
            .await
            .unwrap();

        let generation_id = GenerationId::new_random(&mut rng);
        store
            .update_gateway_keys(&gateway_id, generation_id, shared_key(2))
            .await
            .unwrap();

        let active = store.active_gateway().await.unwrap().registration.unwrap();
        assert_eq!(active.gateway_id(), gateway_id);
        assert_eq!(active.details.generation_id(), Some(generation_id));
        assert_eq!(active.details.shared_key(), Some(&*shared_key(2)));
    }

    #[tokio::test]
    async fn removing_the_active_gateway_leaves_no_registration() {
        let store = in_memory_store().await;
        let registration = remote_registration(1, None);
        let gateway_id = registration.gateway_id().to_base58_string();
        store.store_gateway_details(&registration).await.unwrap();
        store.set_active_gateway(&gateway_id).await.unwrap();

        store.remove_gateway_details(&gateway_id).await.unwrap();

        assert!(!store.has_gateway_details(&gateway_id).await.unwrap());
        assert!(store.active_gateway().await.unwrap().registration.is_none());
    }

    #[tokio::test]
    async fn six_listeners_round_trip_through_sqlite() {
        let store = in_memory_store().await;
        let listeners = [
            "wss://[2001:db8::1]:9001/",
            "wss://1.2.3.4:9001/",
            "wss://gateway.example:9001/",
            "ws://[2001:db8::1]:9000/",
            "ws://1.2.3.4:9000/",
            "ws://gateway.example:9000/",
        ];
        let registration: GatewayRegistration = GatewayDetails::Remote(RemoteGatewayDetails {
            gateway_id: *dummy_ed25519_keypair(1).public_key(),
            shared_key: shared_key(1),
            published_data: GatewayPublishedData::new(
                GatewayListeners::new(listeners.iter().map(|url| url.parse().unwrap()).collect())
                    .unwrap(),
            ),
            generation_id: None,
        })
        .into();
        store.store_gateway_details(&registration).await.unwrap();

        let gateway_id = registration.gateway_id().to_base58_string();
        let GatewayDetails::Remote(loaded) = store
            .load_gateway_details(&gateway_id)
            .await
            .unwrap()
            .details
        else {
            panic!("expected a remote gateway")
        };
        let loaded: Vec<&str> = loaded
            .published_data
            .listeners
            .entries()
            .map(url::Url::as_str)
            .collect();
        assert_eq!(loaded, listeners);

        // the columns an older client reads hold the first two entries
        let (gateway_listener, fallback_listener): (String, Option<String>) = sqlx::query_as(
            "SELECT gateway_listener, fallback_listener FROM remote_gateway_details WHERE gateway_id_bs58 = ?",
        )
        .bind(&gateway_id)
        .fetch_one(&store.manager.connection_pool)
        .await
        .unwrap();
        assert_eq!(gateway_listener, listeners[0]);
        assert_eq!(fallback_listener.as_deref(), Some(listeners[1]));
    }

    #[tokio::test]
    async fn a_row_written_without_additional_listeners_loads_as_its_pair() {
        let store = in_memory_store().await;
        let registration = remote_registration(1, None);
        store.store_gateway_details(&registration).await.unwrap();
        let gateway_id = registration.gateway_id().to_base58_string();

        // what an older client writes: no value in the new column
        sqlx::query(
            "UPDATE remote_gateway_details SET gateway_listener = ?, fallback_listener = ?, additional_listeners = NULL WHERE gateway_id_bs58 = ?",
        )
        .bind("wss://1.2.3.4:9001")
        .bind("ws://1.2.3.4:9000")
        .bind(&gateway_id)
        .execute(&store.manager.connection_pool)
        .await
        .unwrap();

        let GatewayDetails::Remote(loaded) = store
            .load_gateway_details(&gateway_id)
            .await
            .unwrap()
            .details
        else {
            panic!("expected a remote gateway")
        };
        let loaded: Vec<&str> = loaded
            .published_data
            .listeners
            .entries()
            .map(url::Url::as_str)
            .collect();
        assert_eq!(loaded, ["wss://1.2.3.4:9001/", "ws://1.2.3.4:9000/"]);
    }

    #[tokio::test]
    async fn a_database_migrated_by_a_newer_binary_still_opens() {
        let store = in_memory_store().await;
        let pool = &store.manager.connection_pool;

        // a migration that only a newer binary knows
        sqlx::query(
            "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time) VALUES (?, ?, TRUE, ?, 0)",
        )
        .bind(99_991_231_000_000_i64)
        .bind("from a newer binary")
        .bind(vec![0_u8; 48])
        .execute(pool)
        .await
        .unwrap();

        assert!(sqlx::migrate!("./fs_gateways_migrations")
            .run(pool)
            .await
            .is_err());
        manager::migrator().run(pool).await.unwrap();
    }
}
