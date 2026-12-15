// Copyright 2023-2024 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use crate::client::key_manager::ClientKeys;
use crate::client::key_manager::gateway_keys::GatewayClientKeys;
use crate::client::key_manager::persistence::KeyStore;
use crate::config::{AddressFamily, Config};
use crate::error::ClientCoreError;
use crate::init::{setup_gateway, use_loaded_gateway_details};
use nym_client_core_gateways_storage::{
    GatewayPublishedData, GatewayRegistration, GatewaysDetailsStore, RemoteGatewayDetails,
};
use nym_crypto::asymmetric::ed25519;
use nym_gateway_client::SharedSymmetricKey;
use nym_gateway_client::client::config::Connection;
use nym_gateway_client::client::{GatewayListeners, InitGatewayClient};
use nym_sphinx::addressing::clients::Recipient;
use nym_topology::node::RoutingNode;
use nym_validator_client::client::IdentityKey;
use serde::Serialize;
use std::fmt::{Debug, Display};
use std::net::{IpAddr, SocketAddr};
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

/// The rules that select and order the listeners of a gateway for a client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListenerOptions {
    pub address_family: AddressFamily,

    /// Leave out the `wss://<hostname>` and `ws://<hostname>` entries.
    pub no_hostname: bool,

    /// Put the `ws://` entries after the `wss://` entries.
    pub plain_ws: bool,
}

/// The default client: IPv4 only, hostname entries, `ws://` entries permitted. A client that
/// requires TLS sets `plain_ws` to false, as phase 5 of the move to TLS on every gateway will for
/// every client.
impl Default for ListenerOptions {
    fn default() -> Self {
        ListenerOptions {
            address_family: AddressFamily::default(),
            no_hostname: false,
            plain_ws: true,
        }
    }
}

/// The listeners of a gateway in the order a client dials them: the `wss://` entries (the first
/// announced address of each selected family, then the hostname), then the same entries over
/// `ws://` when `plain_ws` is set. An entry the gateway does not announce is left out.
pub fn entry_listeners(node: &RoutingNode, options: ListenerOptions) -> Vec<String> {
    let Some(entry) = &node.entry else {
        return Vec::new();
    };

    let ips: Vec<IpAddr> = options
        .address_family
        .families()
        .iter()
        .filter_map(|family| {
            entry
                .ip_addresses
                .iter()
                .copied()
                .find(|ip| family.contains(*ip))
        })
        .collect();
    let hostname = entry.hostname.as_deref().filter(|_| !options.no_hostname);

    let mut listeners = Vec::new();
    if let Some(wss_port) = entry.clients_wss_port {
        listeners.extend(listeners_for("wss", wss_port, &ips, hostname));
    }
    if options.plain_ws {
        listeners.extend(listeners_for("ws", entry.clients_ws_port, &ips, hostname));
    }
    listeners
}

/// The listeners of one scheme: one for each address, then the hostname.
fn listeners_for(scheme: &str, port: u16, ips: &[IpAddr], hostname: Option<&str>) -> Vec<String> {
    ips.iter()
        .map(|ip| format!("{scheme}://{}", SocketAddr::new(*ip, port)))
        .chain(hostname.map(|hostname| format!("{scheme}://{hostname}:{port}")))
        .collect()
}

/// The listeners a client dials to connect to its stored gateway: the gateway's current topology
/// entry under the current settings, so the list follows a changed address family setting and a
/// changed gateway address. A stored list without a `ws://` entry means that the client registered
/// with TLS required, so the list then has no `ws://` entry either. `None` when no listener of the
/// entry fits the settings.
pub fn connect_listeners(
    stored: &GatewayListeners,
    topology_node: &RoutingNode,
    mut options: ListenerOptions,
) -> Option<GatewayListeners> {
    options.plain_ws &= stored.has_plain_ws();
    let listeners = entry_listeners(topology_node, options)
        .into_iter()
        .filter_map(|raw_listener| {
            Url::parse(&raw_listener)
                .inspect_err(|err| {
                    tracing::warn!("ignoring the malformed listener {raw_listener}: {err}")
                })
                .ok()
        })
        .collect();
    GatewayListeners::new(listeners)
}

/// The listeners a key refresh dials, with their expiry. When the gateway is in the topology, the
/// list comes from its current entry, as at start. Otherwise (nym-api could not be reached, or the
/// gateway is not listed) it is the stored list without its `ws://` entries when the options leave
/// them out, and without its hostname entries when `no_hostname` is set. `None` when no listener
/// is left.
pub(super) fn key_refresh_published_data(
    stored: &GatewayPublishedData,
    topology_node: Option<&RoutingNode>,
    options: ListenerOptions,
) -> Option<GatewayPublishedData> {
    if let Some(node) = topology_node {
        return connect_listeners(&stored.listeners, node, options).map(GatewayPublishedData::new);
    }

    tracing::warn!(
        "the gateway is not in the topology: key refresh dials the stored listeners, so a changed \
        address family setting does not apply"
    );
    let listeners = stored
        .listeners
        .entries()
        .filter(|listener| options.plain_ws || listener.scheme() != "ws")
        .filter(|listener| {
            !(options.no_hostname && matches!(listener.host(), Some(url::Host::Domain(_))))
        })
        .cloned()
        .collect();
    Some(GatewayPublishedData {
        listeners: GatewayListeners::new(listeners)?,
        expiration_timestamp: stored.expiration_timestamp,
    })
}

/// The listeners of a gateway for a new registration, in the order of `entry_listeners`.
pub fn gateway_listeners(
    node: &RoutingNode,
    options: ListenerOptions,
) -> Result<GatewayListeners, ClientCoreError> {
    let gateway_id = node.identity_key.to_base58_string();
    let listeners = entry_listeners(node, options)
        .into_iter()
        .map(|raw_listener| {
            Url::parse(&raw_listener).map_err(|source| ClientCoreError::MalformedListener {
                gateway_id: gateway_id.clone(),
                raw_listener,
                source,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    GatewayListeners::new(listeners).ok_or_else(|| {
        if options.plain_ws {
            ClientCoreError::UnsupportedEntry {
                id: node.node_id,
                identity: gateway_id,
            }
        } else {
            ClientCoreError::UnsupportedWssProtocol {
                gateway: gateway_id,
            }
        }
    })
}

impl SelectedGateway {
    pub fn from_topology_node(
        node: RoutingNode,
        options: ListenerOptions,
    ) -> Result<Self, ClientCoreError> {
        Ok(SelectedGateway::Remote {
            gateway_listeners: gateway_listeners(&node, options)?,
            gateway_id: node.identity_key,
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
    UniformRemote { options: ListenerOptions },

    /// Should the new, remote, gateway be selected based on latency.
    RemoteByLatency { options: ListenerOptions },

    /// Gateway with this specific identity should be chosen.
    // JS: I don't really like the name of this enum variant but couldn't think of anything better at the time
    Specified {
        options: ListenerOptions,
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
            options: ListenerOptions::default(),
        }
    }
}

impl GatewaySelectionSpecification {
    pub fn new(
        gateway_identity: Option<String>,
        latency_based_selection: Option<bool>,
        options: ListenerOptions,
    ) -> Self {
        if let Some(identity) = gateway_identity {
            GatewaySelectionSpecification::Specified { identity, options }
        } else if let Some(true) = latency_based_selection {
            GatewaySelectionSpecification::RemoteByLatency { options }
        } else {
            GatewaySelectionSpecification::UniformRemote { options }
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

        /// The gateways from nym-api. When the gateway is among them, the client dials its current
        /// entry under `options`; otherwise (also when the list is empty) it dials the stored
        /// listeners.
        available_gateways: Vec<RoutingNode>,

        /// The current listener rules.
        options: ListenerOptions,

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
    use nym_client_core_gateways_storage::{GatewayDetails, GenerationId};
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

    fn listeners(raw: &[&str]) -> GatewayListeners {
        GatewayListeners::new(raw.iter().map(|url| url.parse().unwrap()).collect()).unwrap()
    }

    const IPV4: &str = "1.2.3.4";
    const IPV6: &str = "2001:db8::1";
    const HOSTNAME: &str = "gateway.example";

    fn node_with(hostname: Option<&str>, wss_port: Option<u16>, addresses: &[&str]) -> RoutingNode {
        let mut node = gateway_node(wss_port);
        if let Some(entry) = node.entry.as_mut() {
            entry.hostname = hostname.map(str::to_string);
            entry.ip_addresses = addresses.iter().map(|ip| ip.parse().unwrap()).collect();
        }
        node
    }

    // the transition list of the order table for a gateway with a hostname and a wss port
    fn transition_list(address_family: AddressFamily, addresses: &[&str]) -> Vec<&'static str> {
        use AddressFamily::*;
        let has_v4 = addresses.contains(&IPV4);
        let has_v6 = addresses.contains(&IPV6);
        match (address_family, has_v4, has_v6) {
            (Ipv4AndIpv6, true, true) => vec![
                "wss://[2001:db8::1]:9001",
                "wss://1.2.3.4:9001",
                "wss://gateway.example:9001",
                "ws://[2001:db8::1]:9000",
                "ws://1.2.3.4:9000",
                "ws://gateway.example:9000",
            ],
            (Ipv4Only | Ipv4AndIpv6, true, _) => vec![
                "wss://1.2.3.4:9001",
                "wss://gateway.example:9001",
                "ws://1.2.3.4:9000",
                "ws://gateway.example:9000",
            ],
            (Ipv6Only | Ipv4AndIpv6, _, true) => vec![
                "wss://[2001:db8::1]:9001",
                "wss://gateway.example:9001",
                "ws://[2001:db8::1]:9000",
                "ws://gateway.example:9000",
            ],
            _ => vec!["wss://gateway.example:9001", "ws://gateway.example:9000"],
        }
    }

    #[test]
    fn entry_listeners_follow_the_order_table() {
        let families = [
            AddressFamily::Ipv4Only,
            AddressFamily::Ipv4AndIpv6,
            AddressFamily::Ipv6Only,
        ];
        let gateways: [&[&str]; 3] = [&[IPV4], &[IPV6], &[IPV4, IPV6]];

        for address_family in families {
            for addresses in gateways {
                let node = node_with(Some(HOSTNAME), Some(9001), addresses);
                let transition = transition_list(address_family, addresses);
                for no_hostname in [false, true] {
                    for plain_ws in [true, false] {
                        let expected: Vec<String> = transition
                            .iter()
                            .filter(|url| !(no_hostname && url.contains(HOSTNAME)))
                            .filter(|url| plain_ws || url.starts_with("wss://"))
                            .map(|url| url.to_string())
                            .collect();
                        let options = ListenerOptions {
                            address_family,
                            no_hostname,
                            plain_ws,
                        };
                        assert_eq!(
                            entry_listeners(&node, options),
                            expected,
                            "{address_family}, {addresses:?}, no_hostname {no_hostname}, plain_ws {plain_ws}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn entry_listeners_do_not_depend_on_the_announced_address_order() {
        let node = node_with(Some(HOSTNAME), Some(9001), &[IPV6, IPV4]);
        let no_hostname = ListenerOptions {
            no_hostname: true,
            ..ListenerOptions::default()
        };
        assert_eq!(
            entry_listeners(&node, no_hostname),
            vec!["wss://1.2.3.4:9001", "ws://1.2.3.4:9000"]
        );
        let dual_stack_tls = ListenerOptions {
            address_family: AddressFamily::Ipv4AndIpv6,
            no_hostname: true,
            plain_ws: false,
        };
        assert_eq!(
            entry_listeners(&node, dual_stack_tls),
            vec!["wss://[2001:db8::1]:9001", "wss://1.2.3.4:9001"]
        );
    }

    #[test]
    fn entry_listeners_use_the_first_announced_address_of_each_family() {
        let node = node_with(
            Some(HOSTNAME),
            Some(9001),
            &[IPV4, "5.6.7.8", IPV6, "2001:db8::2"],
        );
        let dual_stack_tls = ListenerOptions {
            address_family: AddressFamily::Ipv4AndIpv6,
            no_hostname: true,
            plain_ws: false,
        };
        assert_eq!(
            entry_listeners(&node, dual_stack_tls),
            vec!["wss://[2001:db8::1]:9001", "wss://1.2.3.4:9001"]
        );
        let dual_stack = ListenerOptions {
            address_family: AddressFamily::Ipv4AndIpv6,
            ..ListenerOptions::default()
        };
        assert_eq!(entry_listeners(&node, dual_stack).len(), 6);
    }

    #[test]
    fn entry_listeners_without_a_wss_port_have_only_ws_entries() {
        let node = node_with(Some(HOSTNAME), None, &[IPV4]);
        assert_eq!(
            entry_listeners(&node, ListenerOptions::default()),
            vec!["ws://1.2.3.4:9000", "ws://gateway.example:9000"]
        );
        let tls = ListenerOptions {
            plain_ws: false,
            ..ListenerOptions::default()
        };
        assert!(entry_listeners(&node, tls).is_empty());
    }

    #[test]
    fn entry_listeners_of_a_hostless_gateway_have_only_ip_entries() {
        let node = node_with(None, Some(9001), &[IPV4]);
        assert_eq!(
            entry_listeners(&node, ListenerOptions::default()),
            vec!["wss://1.2.3.4:9001", "ws://1.2.3.4:9000"]
        );
        let ipv6_only = ListenerOptions {
            address_family: AddressFamily::Ipv6Only,
            ..ListenerOptions::default()
        };
        assert!(entry_listeners(&node, ipv6_only).is_empty());
    }

    #[test]
    fn entry_listeners_of_a_node_without_entry_details_are_empty() {
        let mut node = gateway_node(Some(9001));
        node.entry = None;
        assert!(entry_listeners(&node, ListenerOptions::default()).is_empty());
    }

    fn gateway_listener_list(
        node: &RoutingNode,
        options: ListenerOptions,
    ) -> Result<Vec<String>, ClientCoreError> {
        gateway_listeners(node, options)
            .map(|listeners| listeners.entries().map(Url::to_string).collect())
    }

    #[test]
    fn the_default_selection_follows_the_transition_order() {
        assert_eq!(
            gateway_listener_list(&gateway_node(Some(9001)), ListenerOptions::default()).unwrap(),
            vec![
                "wss://1.2.3.4:9001/",
                "wss://gateway.example:9001/",
                "ws://1.2.3.4:9000/",
                "ws://gateway.example:9000/",
            ]
        );
    }

    #[test]
    fn must_use_tls_without_a_wss_port_is_unsupported() {
        let tls = ListenerOptions {
            plain_ws: false,
            ..ListenerOptions::default()
        };
        assert!(matches!(
            gateway_listener_list(&gateway_node(None), tls),
            Err(ClientCoreError::UnsupportedWssProtocol { .. })
        ));
    }

    fn connect_list(
        stored: &[&str],
        topology_node: &RoutingNode,
        options: ListenerOptions,
    ) -> Option<Vec<String>> {
        connect_listeners(&listeners(stored), topology_node, options)
            .map(|list| list.entries().map(Url::to_string).collect())
    }

    #[test]
    fn the_connect_list_comes_from_the_topology_and_the_current_setting() {
        // registered with IPv4 only, now set to IPv4 and IPv6: the IPv6 entries come back
        let dual_stack = ListenerOptions {
            address_family: AddressFamily::Ipv4AndIpv6,
            ..ListenerOptions::default()
        };
        assert_eq!(
            connect_list(
                &["wss://1.2.3.4:9001", "ws://1.2.3.4:9000"],
                &gateway_node(Some(9001)),
                dual_stack,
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
        let no_hostname = ListenerOptions {
            no_hostname: true,
            ..ListenerOptions::default()
        };
        assert_eq!(
            connect_list(
                &["wss://5.6.7.8:9001", "ws://5.6.7.8:9000"],
                &gateway_node(Some(9001)),
                no_hostname,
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
                    ListenerOptions::default()
                )
                .unwrap(),
                vec!["wss://1.2.3.4:9001/", "wss://gateway.example:9001/"]
            );
        }
    }

    #[test]
    fn force_tls_leaves_out_the_ws_entries_of_the_topology() {
        let tls_no_hostname = ListenerOptions {
            no_hostname: true,
            plain_ws: false,
            ..ListenerOptions::default()
        };
        assert_eq!(
            connect_list(
                &["wss://1.2.3.4:9001", "ws://1.2.3.4:9000"],
                &gateway_node(Some(9001)),
                tls_no_hostname,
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
                ListenerOptions::default(),
            ),
            None
        );
    }

    fn key_refresh_list(
        stored: &[&str],
        topology_node: Option<&RoutingNode>,
        options: ListenerOptions,
    ) -> Option<Vec<String>> {
        let stored = GatewayPublishedData::new(listeners(stored));
        key_refresh_published_data(&stored, topology_node, options)
            .map(|data| data.listeners.entries().map(Url::to_string).collect())
    }

    #[test]
    fn key_refresh_after_a_dual_stack_registration_dials_ipv4_on_an_ipv4_only_setting() {
        // stored under `ipv4-and-ipv6`, refreshed under `ipv4-only` with `no_hostname`, the
        // gateway in the topology: the list comes from its current entry
        let stored = [
            "wss://[2001:db8::1]:9001",
            "wss://1.2.3.4:9001",
            "ws://[2001:db8::1]:9000",
            "ws://1.2.3.4:9000",
        ];
        let no_hostname = ListenerOptions {
            no_hostname: true,
            ..ListenerOptions::default()
        };
        assert_eq!(
            key_refresh_list(&stored, Some(&gateway_node(Some(9001))), no_hostname).unwrap(),
            vec!["wss://1.2.3.4:9001/", "ws://1.2.3.4:9000/"]
        );
    }

    #[test]
    fn key_refresh_without_the_gateway_in_the_topology_dials_the_stored_list() {
        let stored = [
            "wss://[2001:db8::1]:9001",
            "wss://1.2.3.4:9001",
            "ws://[2001:db8::1]:9000",
        ];
        assert_eq!(
            key_refresh_list(&stored, None, ListenerOptions::default()).unwrap(),
            vec![
                "wss://[2001:db8::1]:9001/",
                "wss://1.2.3.4:9001/",
                "ws://[2001:db8::1]:9000/",
            ]
        );

        let tls = ListenerOptions {
            plain_ws: false,
            ..ListenerOptions::default()
        };
        assert_eq!(
            key_refresh_list(&stored, None, tls).unwrap(),
            vec!["wss://[2001:db8::1]:9001/", "wss://1.2.3.4:9001/"]
        );
        assert_eq!(key_refresh_list(&["ws://1.2.3.4:9000"], None, tls), None);

        // `no_hostname` drops stored hostname entries, so the fallback makes no DNS query
        let no_hostname = ListenerOptions {
            no_hostname: true,
            ..ListenerOptions::default()
        };
        let stored = [
            "wss://[2001:db8::1]:9001",
            "wss://1.2.3.4:9001",
            "wss://gateway.example:9001",
        ];
        assert_eq!(
            key_refresh_list(&stored, None, no_hostname).unwrap(),
            vec!["wss://[2001:db8::1]:9001/", "wss://1.2.3.4:9001/"]
        );
        assert_eq!(
            key_refresh_list(&["wss://gateway.example:9001"], None, no_hostname),
            None
        );
        let both = ListenerOptions {
            no_hostname: true,
            plain_ws: false,
            ..ListenerOptions::default()
        };
        assert_eq!(
            key_refresh_list(
                &["ws://1.2.3.4:9000", "wss://gateway.example:9001"],
                None,
                both
            ),
            None
        );
    }

    #[tokio::test]
    async fn a_published_data_refresh_keeps_a_tls_only_registration_tls_only() {
        use nym_client_core_gateways_storage::{GatewaysDetailsStore, InMemGatewaysDetails};

        let store = InMemGatewaysDetails::default();
        let registration: GatewayRegistration = GatewayDetails::Remote(RemoteGatewayDetails {
            gateway_id: gateway_id(1),
            shared_key: Arc::new(SharedSymmetricKey::try_from_bytes(&[1; 32]).unwrap()),
            published_data: GatewayPublishedData::new(listeners(&["wss://1.2.3.4:9001"])),
            generation_id: None,
        })
        .into();
        store.store_gateway_details(&registration).await.unwrap();

        crate::init::refresh_gateway_published_data(
            &store,
            registration,
            vec![gateway_node(Some(9001))],
            ListenerOptions::default(),
        )
        .await
        .unwrap();

        let GatewayDetails::Remote(stored) = store
            .load_gateway_details(&gateway_id(1).to_base58_string())
            .await
            .unwrap()
            .details
        else {
            panic!("the registration is not remote");
        };
        assert!(!stored.published_data.listeners.has_plain_ws());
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
