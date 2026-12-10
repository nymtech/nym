// Copyright 2024 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

use crate::models::WireguardPeer;
use time::OffsetDateTime;

#[derive(Clone)]
pub(crate) struct WgPeerManager {
    connection_pool: sqlx::SqlitePool,
}

impl WgPeerManager {
    /// Creates new instance of the `WgPeersManager` with the provided sqlite connection pool.
    ///
    /// # Arguments
    ///
    /// * `connection_pool`: database connection pool to use.
    pub(crate) fn new(connection_pool: sqlx::SqlitePool) -> Self {
        WgPeerManager { connection_pool }
    }

    /// Creates a new wireguard peer entry for its particular public key or
    /// overwrittes the peer entry data if it already existed.
    ///
    /// # Arguments
    ///
    /// * `peer`: peer information needed by wireguard interface.
    pub(crate) async fn insert_peer(&self, peer: &WireguardPeer) -> Result<(), sqlx::Error> {
        sqlx::query!(
            r#"
                INSERT OR IGNORE INTO wireguard_peer(public_key, allowed_ips, client_id)
                VALUES (?, ?, ?);

                UPDATE wireguard_peer 
                SET allowed_ips = ?, client_id = ?
                WHERE public_key = ?
            "#,
            peer.public_key,
            peer.allowed_ips,
            peer.client_id,
            peer.allowed_ips,
            peer.client_id,
            peer.public_key,
        )
        .execute(&self.connection_pool)
        .await?;
        Ok(())
    }

    /// Retrieve the wireguard peer with the provided public key from the storage.
    ///
    /// # Arguments
    ///
    /// * `public_key`: the unique public key of the wireguard peer.
    pub(crate) async fn retrieve_peer(
        &self,
        public_key: &str,
    ) -> Result<Option<WireguardPeer>, sqlx::Error> {
        sqlx::query_as!(
            WireguardPeer,
            r#"
                SELECT * FROM wireguard_peer
                WHERE public_key = ?
                LIMIT 1
            "#,
            public_key,
        )
        .fetch_optional(&self.connection_pool)
        .await
    }

    /// Retrieve all wireguard peers.
    pub(crate) async fn retrieve_all_peers(&self) -> Result<Vec<WireguardPeer>, sqlx::Error> {
        sqlx::query_as!(
            WireguardPeer,
            r#"
                    SELECT *
                    FROM wireguard_peer;
                "#,
        )
        .fetch_all(&self.connection_pool)
        .await
    }

    /// Remove the wireguard peer with the provided public key from the storage.
    ///
    /// # Arguments
    ///
    /// * `public_key`: the unique public key of the wireguard peer.
    pub(crate) async fn remove_peer(&self, public_key: &str) -> Result<(), sqlx::Error> {
        sqlx::query!(
            r#"
                DELETE FROM wireguard_peer
                WHERE public_key = ?
            "#,
            public_key,
        )
        .execute(&self.connection_pool)
        .await?;
        Ok(())
    }

    /// Remove every wireguard peer whose bandwidth expired before the given date.
    /// Returns the number of removed peers.
    pub(crate) async fn remove_peers_with_bandwidth_expired_before(
        &self,
        expired_before: OffsetDateTime,
    ) -> Result<u64, sqlx::Error> {
        let result = sqlx::query!(
            r#"
                DELETE FROM wireguard_peer
                WHERE client_id IN (
                    SELECT client_id FROM available_bandwidth
                    WHERE expiration < ?
                )
            "#,
            expired_before,
        )
        .execute(&self.connection_pool)
        .await?;
        Ok(result.rows_affected())
    }

    /// Update the stored PSK of the wireguard peer.
    ///
    /// # Arguments
    ///
    /// * `public_key`: the unique public key of the wireguard peer.
    /// * `psk`: the PSK of the wireguard peer.
    pub(crate) async fn update_peer_psk(
        &self,
        public_key: &str,
        psk: Option<&str>,
    ) -> Result<(), sqlx::Error> {
        sqlx::query!(
            r#"
                UPDATE wireguard_peer
                SET psk = ?
                WHERE public_key = ?
            "#,
            psk,
            public_key,
        )
        .execute(&self.connection_pool)
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use time::Duration;

    async fn setup() -> WgPeerManager {
        let pool = sqlx::SqlitePool::connect("sqlite::memory:")
            .await
            .expect("failed to create in-memory SQLite pool");
        let migrations_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
        sqlx::migrate::Migrator::new(migrations_path.as_path())
            .await
            .expect("failed to find migrations")
            .run(&pool)
            .await
            .expect("failed to run migrations");
        WgPeerManager::new(pool)
    }

    // stand in for a completed registration: a client, its peer row and its bandwidth row
    async fn insert_peer_with_expiration(
        manager: &WgPeerManager,
        public_key: &str,
        expiration: Option<OffsetDateTime>,
    ) {
        let client_id = sqlx::query!("INSERT INTO clients(client_type) VALUES ('entry_wireguard')")
            .execute(&manager.connection_pool)
            .await
            .unwrap()
            .last_insert_rowid();
        sqlx::query!(
            "INSERT INTO wireguard_peer(public_key, allowed_ips, client_id) VALUES (?, x'00', ?)",
            public_key,
            client_id
        )
        .execute(&manager.connection_pool)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO available_bandwidth(client_id, available, expiration) VALUES (?, 0, ?)",
            client_id,
            expiration
        )
        .execute(&manager.connection_pool)
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn only_peers_with_bandwidth_expired_before_the_cutoff_are_removed() {
        let manager = setup().await;
        let cutoff = OffsetDateTime::now_utc();
        insert_peer_with_expiration(&manager, "expired", Some(cutoff - Duration::days(1))).await;
        insert_peer_with_expiration(
            &manager,
            "never-topped-up",
            Some(OffsetDateTime::UNIX_EPOCH),
        )
        .await;
        insert_peer_with_expiration(&manager, "valid", Some(cutoff + Duration::days(1))).await;
        insert_peer_with_expiration(&manager, "unknown-expiration", None).await;

        let removed = manager
            .remove_peers_with_bandwidth_expired_before(cutoff)
            .await
            .unwrap();

        assert_eq!(2, removed);
        let mut remaining: Vec<String> = manager
            .retrieve_all_peers()
            .await
            .unwrap()
            .into_iter()
            .map(|peer| peer.public_key)
            .collect();
        remaining.sort();
        assert_eq!(vec!["unknown-expiration", "valid"], remaining);
    }
}
