// Copyright 2023-2024 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use crate::client::key_manager::ClientKeys;
use crate::client::key_manager::gateway_keys::GatewayClientKeys;
use crate::client::key_manager::persistence::KeyStore;
use crate::config::Config;
use crate::error::ClientCoreError;
use crate::init::{setup_gateway, use_loaded_gateway_details};
use nym_client_core_gateways_storage::{
    GatewayRegistration, GatewaysDetailsStore, RemoteGatewayDetails,
};
use nym_crypto::asymmetric::ed25519;
use nym_gateway_client::SharedSymmetricKey;
use nym_gateway_client::client::config::Connection;
use nym_gateway_client::client::{GatewayListeners, InitGatewayClient, listener_ip};
use nym_sphinx::addressing::clients::Recipient;
use nym_topology::node::{
    AddressFamily, ListenerOptions, PLAIN_WS_LISTENERS_PERMITTED, RoutingNode,
};
use nym_validator_client::client::IdentityKey;
use serde::Serialize;
use std::fmt::{Debug, Display};
#[cfg(unix)]
use std::os::fd::RawFd;
use std::sync::Arc;
use std::time::Duration;
use time::OffsetDateTime;
use url::Url;

pub enum SelectedGateway {
    Remote {
        gateway_id: ed25519::PublicKey,

        gateway_listeners: GatewayListeners,
    },
    Custom {
        gateway_id: ed25519::PublicKey,
        additional_data: Option<Vec<u8>>,
    },
}

/// The listener rules for a client: `must_use_tls` leaves out the `ws://` entries, as phase 5 of
/// the move to TLS on every gateway will for every client.
pub fn listener_options(
    must_use_tls: bool,
    no_hostname: bool,
    address_family: AddressFamily,
) -> ListenerOptions {
    ListenerOptions {
        address_family,
        no_hostname,
        plain_ws: !must_use_tls && PLAIN_WS_LISTENERS_PERMITTED,
    }
}

/// Applies the current rules to a stored listener list: the address family setting and the
/// `ws://` rule may have changed since the client stored it. `None` when no entry is left.
pub fn apply_listener_rules(
    listeners: &GatewayListeners,
    options: ListenerOptions,
) -> Option<GatewayListeners> {
    let rank = |url: &Url| options.listener_rank(url.scheme() == "wss", listener_ip(url));
    let mut kept: Vec<Url> = listeners
        .entries()
        .filter(|url| rank(url).is_some())
        .cloned()
        .collect();
    kept.sort_by_key(|url| rank(url));
    GatewayListeners::new(kept).ok()
}

/// The listeners a client dials to connect to its stored gateway: the gateway's current topology
/// entry under the current settings, so the list follows a changed address family setting and a
/// changed gateway address. A stored list without a `ws://` entry means that the client registered
/// with TLS required, so the list then has no `ws://` entry either. `None` when no listener of the
/// entry fits the settings.
pub fn connect_listeners(
    stored: &GatewayListeners,
    topology_node: &RoutingNode,
    force_tls: bool,
    no_hostname: bool,
    address_family: AddressFamily,
) -> Option<GatewayListeners> {
    let must_use_tls = force_tls || !stored.has_plain_ws();
    let options = listener_options(must_use_tls, no_hostname, address_family);
    let listeners = topology_node
        .entry_listeners(options)
        .into_iter()
        .filter_map(|raw_listener| {
            Url::parse(&raw_listener)
                .inspect_err(|err| {
                    tracing::warn!("ignoring the malformed listener {raw_listener}: {err}")
                })
                .ok()
        })
        .collect();
    GatewayListeners::new(listeners).ok()
}

impl SelectedGateway {
    pub fn from_topology_node(
        node: RoutingNode,
        must_use_tls: bool,
        no_hostname: bool,
        address_family: AddressFamily,
    ) -> Result<Self, ClientCoreError> {
        let gateway_id = node.identity_key.to_base58_string();
        let raw_listeners =
            node.entry_listeners(listener_options(must_use_tls, no_hostname, address_family));
        if raw_listeners.is_empty() {
            return Err(if must_use_tls {
                ClientCoreError::UnsupportedWssProtocol {
                    gateway: gateway_id,
                }
            } else {
                ClientCoreError::UnsupportedEntry {
                    id: node.node_id,
                    identity: gateway_id,
                }
            });
        }

        let listeners = raw_listeners
            .into_iter()
            .map(|raw_listener| {
                Url::parse(&raw_listener).map_err(|source| ClientCoreError::MalformedListener {
                    gateway_id: gateway_id.clone(),
                    raw_listener,
                    source,
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let gateway_listeners = GatewayListeners::new(listeners)
            .map_err(|source| ClientCoreError::InvalidListenerList { gateway_id, source })?;

        Ok(SelectedGateway::Remote {
            gateway_id: node.identity_key,
            gateway_listeners,
        })
    }

    pub fn custom(
        gateway_id: String,
        additional_data: Option<Vec<u8>>,
    ) -> Result<Self, ClientCoreError> {
        let gateway_id = ed25519::PublicKey::from_base58_string(&gateway_id)
            .map_err(|source| ClientCoreError::MalformedGatewayIdentity { gateway_id, source })?;

        Ok(SelectedGateway::Custom {
            gateway_id,
            additional_data,
        })
    }

    pub fn gateway_id(&self) -> &ed25519::PublicKey {
        match self {
            SelectedGateway::Remote { gateway_id, .. } => gateway_id,
            SelectedGateway::Custom { gateway_id, .. } => gateway_id,
        }
    }
}

/// Result of registering with a gateway:
/// - shared keys derived between ourselves and the node
/// - an authenticated handle of an ephemeral handle created for the purposes of registration
pub struct RegistrationResult {
    pub shared_keys: Arc<SharedSymmetricKey>,
    pub authenticated_ephemeral_client: InitGatewayClient,
}

/// Result of fully initialising a client:
/// - details of the associated gateway
/// - the keys the client uses with that gateway
/// - an optional authenticated handle of an ephemeral gateway handle created for the purposes of registration,
///   if this was the first time this client registered
pub struct InitialisationResult {
    pub gateway_registration: GatewayRegistration,
    pub gateway_keys: GatewayClientKeys,
    pub authenticated_ephemeral_client: Option<InitGatewayClient>,
}

impl InitialisationResult {
    /// Resolves the keys from the registration's gateway and generation.
    pub fn new_loaded(gateway_registration: GatewayRegistration, client_keys: &ClientKeys) -> Self {
        let details = &gateway_registration.details;
        let gateway_keys = client_keys.gateway_keys(details.gateway_id(), details.generation_id());
        InitialisationResult {
            gateway_registration,
            gateway_keys,
            authenticated_ephemeral_client: None,
        }
    }

    pub async fn try_load<K, D>(key_store: &K, details_store: &D) -> Result<Self, ClientCoreError>
    where
        K: KeyStore,
        D: GatewaysDetailsStore,
    {
        use_loaded_gateway_details(key_store, details_store, None).await
    }

    pub fn client_address(&self) -> Recipient {
        Recipient::new(
            *self.gateway_keys.identity_keypair().public_key(),
            *self.gateway_keys.encryption_keypair().public_key(),
            // TODO: below only works under assumption that gateway address == gateway id
            // (which currently is true)
            self.gateway_id(),
        )
    }

    pub fn gateway_id(&self) -> ed25519::PublicKey {
        self.gateway_registration.details.gateway_id()
    }

    // indicates if the remote gateway details TTL has expired
    pub fn exipred_details(&self) -> bool {
        self.gateway_registration.details.published_data_expired()
    }
}

#[derive(Clone, Debug)]
pub enum GatewaySelectionSpecification {
    /// Uniformly choose a random remote gateway.
    UniformRemote {
        must_use_tls: bool,
        no_hostname: bool,
        address_family: AddressFamily,
    },

    /// Should the new, remote, gateway be selected based on latency.
    RemoteByLatency {
        must_use_tls: bool,
        no_hostname: bool,
        address_family: AddressFamily,
    },

    /// Gateway with this specific identity should be chosen.
    // JS: I don't really like the name of this enum variant but couldn't think of anything better at the time
    Specified {
        must_use_tls: bool,
        no_hostname: bool,
        address_family: AddressFamily,
        identity: IdentityKey,
    },

    // TODO: this doesn't really fit in here..., but where else to put it?
    /// This client has handled the selection by itself
    Custom {
        gateway_identity: String,
        additional_data: Option<Vec<u8>>,
    },
}

impl Default for GatewaySelectionSpecification {
    fn default() -> Self {
        GatewaySelectionSpecification::UniformRemote {
            must_use_tls: false,
            no_hostname: false,
            address_family: AddressFamily::default(),
        }
    }
}

impl GatewaySelectionSpecification {
    pub fn new(
        gateway_identity: Option<String>,
        latency_based_selection: Option<bool>,
        must_use_tls: bool,
        no_hostname: bool,
        address_family: AddressFamily,
    ) -> Self {
        if let Some(identity) = gateway_identity {
            GatewaySelectionSpecification::Specified {
                identity,
                must_use_tls,
                no_hostname,
                address_family,
            }
        } else if let Some(true) = latency_based_selection {
            GatewaySelectionSpecification::RemoteByLatency {
                must_use_tls,
                no_hostname,
                address_family,
            }
        } else {
            GatewaySelectionSpecification::UniformRemote {
                must_use_tls,
                no_hostname,
                address_family,
            }
        }
    }
}

pub enum GatewaySetup {
    /// The gateway specification (details + keys) MUST BE loaded from the underlying storage.
    MustLoad {
        /// Optionally specify concrete gateway id. If none is selected, the current active gateway will be used.
        gateway_id: Option<String>,
    },

    /// Register again with a gateway that has a stored registration, under a newly drawn generation id.
    RefreshKeys {
        /// Optionally specify concrete gateway id. If none is selected, the current active gateway will be used.
        gateway_id: Option<String>,

        /// The current listener rules, applied to the stored listeners before they are dialled.
        listener_options: ListenerOptions,

        /// Time limit for one listener, after which the client tries the next.
        listener_connect_timeout: Duration,

        /// Callback useful for allowing initial connection to gateway
        #[cfg(unix)]
        connection_fd_callback: Option<Arc<dyn Fn(RawFd) + Send + Sync>>,
    },

    /// Specifies usage of a new gateway
    New {
        specification: GatewaySelectionSpecification,

        // TODO: seems to be a bit inefficient to pass them by value
        available_gateways: Vec<RoutingNode>,

        /// Time limit for one listener, after which the client tries the next.
        listener_connect_timeout: Duration,

        /// Callback useful for allowing initial connection to gateway
        #[cfg(unix)]
        connection_fd_callback: Option<Arc<dyn Fn(RawFd) + Send + Sync>>,
    },

    ReuseConnection {
        /// The authenticated ephemeral client that was created during `init`
        authenticated_ephemeral_client: Box<InitGatewayClient>,

        // Details of this pre-initialised client (i.e. gateway and keys)
        gateway_details: Box<GatewayRegistration>,

        gateway_keys: GatewayClientKeys,
    },
}

impl Debug for GatewaySetup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GatewaySetup::MustLoad { gateway_id } => f
                .debug_struct("GatewaySetup::MustLoad")
                .field("gateway_id", gateway_id)
                .finish(),
            GatewaySetup::RefreshKeys { gateway_id, .. } => f
                .debug_struct("GatewaySetup::RefreshKeys")
                .field("gateway_id", gateway_id)
                .finish(),
            GatewaySetup::New {
                specification,
                available_gateways,
                ..
            } => f
                .debug_struct("GatewaySetup::New")
                .field("specification", specification)
                .field("available_gateways", available_gateways)
                .field("gateways", specification)
                .finish(),
            GatewaySetup::ReuseConnection {
                gateway_details, ..
            } => f
                .debug_struct("GatewaySetup::ReuseConnection")
                .field("authenticated_ephemeral_client", &"***")
                .field("gateway_details", gateway_details)
                .field("gateway_keys", &"***")
                .finish(),
        }
    }
}

impl GatewaySetup {
    pub fn try_reuse_connection(init_res: InitialisationResult) -> Result<Self, ClientCoreError> {
        if let Some(authenticated_ephemeral_client) = init_res.authenticated_ephemeral_client {
            Ok(GatewaySetup::ReuseConnection {
                authenticated_ephemeral_client: Box::new(authenticated_ephemeral_client),
                gateway_details: Box::new(init_res.gateway_registration),
                gateway_keys: init_res.gateway_keys,
            })
        } else {
            Err(ClientCoreError::NoInitClientPresent)
        }
    }

    /// new gateway setup performed by each client that's inbuilt in a gateway (like NR or IPR)
    pub fn new_inbuilt(identity: ed25519::PublicKey) -> Self {
        GatewaySetup::New {
            specification: GatewaySelectionSpecification::Custom {
                gateway_identity: identity.to_base58_string(),
                additional_data: None,
            },
            available_gateways: vec![],
            listener_connect_timeout: Connection::DEFAULT_LISTENER_CONNECT_TIMEOUT,
            #[cfg(unix)]
            connection_fd_callback: None,
        }
    }

    pub async fn try_setup<K, D>(
        self,
        key_store: &K,
        details_store: &D,
    ) -> Result<InitialisationResult, ClientCoreError>
    where
        K: KeyStore,
        D: GatewaysDetailsStore,
    {
        setup_gateway(self, key_store, details_store).await
    }

    pub fn is_must_load(&self) -> bool {
        matches!(self, GatewaySetup::MustLoad { .. })
    }

    pub fn has_full_details(&self) -> bool {
        self.is_must_load()
    }
}

/// Struct describing the results of the client initialization procedure.
#[derive(Debug, Serialize)]
pub struct InitResults {
    pub version: String,
    pub id: String,
    pub identity_key: String,
    pub encryption_key: String,
    pub gateway_id: String,
    pub gateway_listener: String,
    /// The other listeners, in the order the client dials them.
    pub fallback_listeners: Vec<String>,
    pub gateway_registration: OffsetDateTime,
    pub address: Recipient,
}

impl InitResults {
    pub fn new(
        config: &Config,
        address: Recipient,
        gateway: &RemoteGatewayDetails,
        registration: OffsetDateTime,
    ) -> Self {
        let listeners = &gateway.published_data.listeners;
        Self {
            version: config.client.version.clone(),
            id: config.client.id.clone(),
            identity_key: address.identity().to_base58_string(),
            encryption_key: address.encryption_key().to_base58_string(),
            gateway_id: gateway.gateway_id.to_base58_string(),
            gateway_listener: listeners.primary().to_string(),
            fallback_listeners: listeners.others().iter().map(Url::to_string).collect(),
            gateway_registration: registration,
            address,
        }
    }
}

impl Display for InitResults {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "Version: {}", self.version)?;
        writeln!(f, "ID: {}", self.id)?;
        writeln!(f, "Identity key: {}", self.identity_key)?;
        writeln!(f, "Encryption: {}", self.encryption_key)?;
        writeln!(f, "Gateway ID: {}", self.gateway_id)?;
        writeln!(f, "Gateway: {}", self.gateway_listener)?;
        for listener in &self.fallback_listeners {
            writeln!(f, "Gateway fallback: {listener}")?;
        }
        write!(f, "Registered at: {}", self.gateway_registration)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nym_client_core_gateways_storage::{GatewayDetails, GatewayPublishedData, GenerationId};
    use nym_test_utils::helpers::{deterministic_rng, dummy_ed25519_keypair};

    fn gateway_id(seed: u64) -> ed25519::PublicKey {
        *dummy_ed25519_keypair(seed).public_key()
    }

    fn gateway_node(wss_port: Option<u16>) -> RoutingNode {
        let ip: std::net::IpAddr = "1.2.3.4".parse().unwrap();
        RoutingNode {
            node_id: 1,
            mix_host: std::net::SocketAddr::new(ip, 1789),
            entry: Some(nym_topology::EntryDetails {
                ip_addresses: vec![ip, "2001:db8::1".parse().unwrap()],
                clients_ws_port: 9000,
                hostname: Some("gateway.example".to_string()),
                clients_wss_port: wss_port,
            }),
            identity_key: gateway_id(1),
            sphinx_key: *nym_crypto::asymmetric::x25519::KeyPair::new(&mut deterministic_rng())
                .public_key(),
            supported_roles: nym_topology::SupportedRoles {
                mixnode: false,
                mixnet_entry: true,
                mixnet_exit: false,
            },
        }
    }

    fn selected_listeners(
        node: RoutingNode,
        must_use_tls: bool,
        no_hostname: bool,
        address_family: AddressFamily,
    ) -> Result<Vec<String>, ClientCoreError> {
        match SelectedGateway::from_topology_node(node, must_use_tls, no_hostname, address_family)?
        {
            SelectedGateway::Remote {
                gateway_listeners, ..
            } => Ok(gateway_listeners.entries().map(Url::to_string).collect()),
            SelectedGateway::Custom { .. } => panic!("expected a remote gateway"),
        }
    }

    fn listeners(raw: &[&str]) -> GatewayListeners {
        GatewayListeners::new(raw.iter().map(|url| url.parse().unwrap()).collect()).unwrap()
    }

    #[test]
    fn the_default_selection_follows_the_transition_order() {
        assert_eq!(
            selected_listeners(
                gateway_node(Some(9001)),
                false,
                false,
                AddressFamily::Ipv4Only
            )
            .unwrap(),
            vec![
                "wss://1.2.3.4:9001/",
                "wss://gateway.example:9001/",
                "ws://1.2.3.4:9000/",
                "ws://gateway.example:9000/",
            ]
        );
    }

    #[test]
    fn must_use_tls_leaves_out_the_ws_entries() {
        assert_eq!(
            selected_listeners(
                gateway_node(Some(9001)),
                true,
                false,
                AddressFamily::Ipv4AndIpv6
            )
            .unwrap(),
            vec![
                "wss://[2001:db8::1]:9001/",
                "wss://1.2.3.4:9001/",
                "wss://gateway.example:9001/",
            ]
        );
    }

    #[test]
    fn must_use_tls_without_a_wss_port_is_unsupported() {
        assert!(matches!(
            selected_listeners(gateway_node(None), true, false, AddressFamily::Ipv4Only),
            Err(ClientCoreError::UnsupportedWssProtocol { .. })
        ));
    }

    #[test]
    fn no_hostname_with_the_default_gives_the_nymvpn_pair() {
        assert_eq!(
            selected_listeners(
                gateway_node(Some(9001)),
                false,
                true,
                AddressFamily::Ipv4Only
            )
            .unwrap(),
            vec!["wss://1.2.3.4:9001/", "ws://1.2.3.4:9000/"]
        );
    }

    fn connect_list(
        stored: &[&str],
        topology_node: &RoutingNode,
        force_tls: bool,
        no_hostname: bool,
        address_family: AddressFamily,
    ) -> Option<Vec<String>> {
        connect_listeners(
            &listeners(stored),
            topology_node,
            force_tls,
            no_hostname,
            address_family,
        )
        .map(|list| list.entries().map(Url::to_string).collect())
    }

    #[test]
    fn the_connect_list_comes_from_the_topology_and_the_current_setting() {
        // registered with IPv4 only, now set to IPv4 and IPv6: the IPv6 entries come back
        assert_eq!(
            connect_list(
                &["wss://1.2.3.4:9001", "ws://1.2.3.4:9000"],
                &gateway_node(Some(9001)),
                false,
                false,
                AddressFamily::Ipv4AndIpv6,
            )
            .unwrap(),
            vec![
                "wss://[2001:db8::1]:9001/",
                "wss://1.2.3.4:9001/",
                "wss://gateway.example:9001/",
                "ws://[2001:db8::1]:9000/",
                "ws://1.2.3.4:9000/",
                "ws://gateway.example:9000/",
            ]
        );
    }

    #[test]
    fn the_connect_list_follows_a_changed_gateway_address() {
        assert_eq!(
            connect_list(
                &["wss://5.6.7.8:9001", "ws://5.6.7.8:9000"],
                &gateway_node(Some(9001)),
                false,
                true,
                AddressFamily::Ipv4Only,
            )
            .unwrap(),
            vec!["wss://1.2.3.4:9001/", "ws://1.2.3.4:9000/"]
        );
    }

    #[test]
    fn a_stored_list_without_ws_keeps_tls_required() {
        // what a client that registered with `force_tls` stored: one URL from an older client,
        // or the whole list
        for stored in [
            &["wss://gateway.example:9001"][..],
            &["wss://1.2.3.4:9001", "wss://gateway.example:9001"][..],
        ] {
            assert_eq!(
                connect_list(
                    stored,
                    &gateway_node(Some(9001)),
                    false,
                    false,
                    AddressFamily::Ipv4Only,
                )
                .unwrap(),
                vec!["wss://1.2.3.4:9001/", "wss://gateway.example:9001/"]
            );
        }
    }

    #[test]
    fn force_tls_leaves_out_the_ws_entries_of_the_topology() {
        assert_eq!(
            connect_list(
                &["wss://1.2.3.4:9001", "ws://1.2.3.4:9000"],
                &gateway_node(Some(9001)),
                true,
                true,
                AddressFamily::Ipv4Only,
            )
            .unwrap(),
            vec!["wss://1.2.3.4:9001/"]
        );
    }

    #[test]
    fn a_topology_entry_with_no_fitting_listener_gives_no_list() {
        // the gateway dropped its WSS port, and the client requires TLS
        assert_eq!(
            connect_list(
                &["wss://1.2.3.4:9001"],
                &gateway_node(None),
                false,
                false,
                AddressFamily::Ipv4Only,
            ),
            None
        );
    }

    #[test]
    fn key_refresh_after_a_dual_stack_registration_dials_ipv4_on_an_ipv4_only_setting() {
        // stored under `ipv4-and-ipv6`, refreshed under `ipv4-only` with `no_hostname`
        let stored = listeners(&[
            "wss://[2001:db8::1]:9001",
            "wss://1.2.3.4:9001",
            "ws://[2001:db8::1]:9000",
            "ws://1.2.3.4:9000",
        ]);
        let applied = apply_listener_rules(
            &stored,
            listener_options(false, true, AddressFamily::Ipv4Only),
        )
        .unwrap();
        assert_eq!(
            applied.entries().map(Url::as_str).collect::<Vec<_>>(),
            vec!["wss://1.2.3.4:9001/", "ws://1.2.3.4:9000/"]
        );
    }

    #[test]
    fn stored_listeners_follow_a_changed_address_family() {
        let stored = listeners(&[
            "wss://[2001:db8::1]:9001",
            "wss://1.2.3.4:9001",
            "wss://gateway.example:9001",
            "ws://[2001:db8::1]:9000",
            "ws://1.2.3.4:9000",
            "ws://gateway.example:9000",
        ]);
        let applied = apply_listener_rules(
            &stored,
            listener_options(false, false, AddressFamily::Ipv4Only),
        )
        .unwrap();
        assert_eq!(
            applied.entries().map(Url::as_str).collect::<Vec<_>>(),
            vec![
                "wss://1.2.3.4:9001/",
                "wss://gateway.example:9001/",
                "ws://1.2.3.4:9000/",
                "ws://gateway.example:9000/",
            ]
        );
    }

    #[test]
    fn stored_listeners_are_reordered_for_ipv6_first() {
        let stored = listeners(&[
            "wss://1.2.3.4:9001",
            "ws://1.2.3.4:9000",
            "wss://[2001:db8::1]:9001",
        ]);
        let applied = apply_listener_rules(
            &stored,
            listener_options(false, false, AddressFamily::Ipv4AndIpv6),
        )
        .unwrap();
        assert_eq!(
            applied.entries().map(Url::as_str).collect::<Vec<_>>(),
            vec![
                "wss://[2001:db8::1]:9001/",
                "wss://1.2.3.4:9001/",
                "ws://1.2.3.4:9000/",
            ]
        );
    }

    #[test]
    fn stored_ws_entries_go_when_plain_ws_is_not_permitted() {
        let stored = listeners(&["wss://1.2.3.4:9001", "ws://1.2.3.4:9000"]);
        let applied = apply_listener_rules(
            &stored,
            listener_options(true, false, AddressFamily::Ipv4Only),
        )
        .unwrap();
        assert_eq!(
            applied.entries().map(Url::as_str).collect::<Vec<_>>(),
            vec!["wss://1.2.3.4:9001/"]
        );
    }

    #[test]
    fn stored_listeners_of_another_family_leave_nothing() {
        let stored = listeners(&["wss://1.2.3.4:9001", "ws://1.2.3.4:9000"]);
        assert!(
            apply_listener_rules(
                &stored,
                listener_options(false, false, AddressFamily::Ipv6Only)
            )
            .is_none()
        );
    }

    fn remote_registration(
        gateway_id: ed25519::PublicKey,
        generation_id: Option<GenerationId>,
    ) -> GatewayRegistration {
        let listeners = GatewayListeners::single("ws://127.0.0.1:9000".parse().unwrap());
        GatewayDetails::Remote(RemoteGatewayDetails {
            gateway_id,
            shared_key: Arc::new(SharedSymmetricKey::try_from_bytes(&[1; 32]).unwrap()),
            published_data: GatewayPublishedData::new(listeners),
            generation_id,
        })
        .into()
    }

    #[test]
    fn a_legacy_registration_resolves_to_the_root_keys() {
        let root = ClientKeys::generate_new(&mut deterministic_rng());

        let loaded =
            InitialisationResult::new_loaded(remote_registration(gateway_id(1), None), &root);

        assert_eq!(
            loaded.gateway_keys.identity_keypair().public_key(),
            root.identity_keypair().public_key()
        );
        assert_eq!(
            loaded.gateway_keys.encryption_keypair().public_key(),
            root.encryption_keypair().public_key()
        );
    }

    #[test]
    fn a_custom_registration_resolves_to_the_root_keys() {
        let root = ClientKeys::generate_new(&mut deterministic_rng());
        let registration = GatewayDetails::new_custom(gateway_id(1), None).into();

        let loaded = InitialisationResult::new_loaded(registration, &root);

        assert_eq!(
            loaded.gateway_keys.identity_keypair().public_key(),
            root.identity_keypair().public_key()
        );
        assert_eq!(
            loaded.gateway_keys.encryption_keypair().public_key(),
            root.encryption_keypair().public_key()
        );
    }

    #[test]
    fn a_derived_registration_resolves_to_the_keys_for_its_gateway_and_generation() {
        let mut rng = deterministic_rng();
        let root = ClientKeys::generate_new(&mut rng);
        let generation_id = GenerationId::new_random(&mut rng);

        let loaded = InitialisationResult::new_loaded(
            remote_registration(gateway_id(1), Some(generation_id)),
            &root,
        );
        let expected = root.gateway_keys(gateway_id(1), Some(generation_id));

        assert_eq!(
            loaded.gateway_keys.identity_keypair().public_key(),
            expected.identity_keypair().public_key()
        );
        assert_eq!(
            loaded.gateway_keys.encryption_keypair().public_key(),
            expected.encryption_keypair().public_key()
        );
        assert_ne!(
            loaded.gateway_keys.identity_keypair().public_key(),
            root.identity_keypair().public_key()
        );
        assert_ne!(
            loaded.gateway_keys.encryption_keypair().public_key(),
            root.encryption_keypair().public_key()
        );
    }

    #[test]
    fn two_gateways_resolve_to_different_keys() {
        let mut rng = deterministic_rng();
        let root = ClientKeys::generate_new(&mut rng);
        let generation_id = GenerationId::new_random(&mut rng);

        let first = InitialisationResult::new_loaded(
            remote_registration(gateway_id(1), Some(generation_id)),
            &root,
        );
        let second = InitialisationResult::new_loaded(
            remote_registration(gateway_id(2), Some(generation_id)),
            &root,
        );

        assert_ne!(
            first.gateway_keys.identity_keypair().public_key(),
            second.gateway_keys.identity_keypair().public_key()
        );
        assert_ne!(
            first.gateway_keys.encryption_keypair().public_key(),
            second.gateway_keys.encryption_keypair().public_key()
        );
    }
}
