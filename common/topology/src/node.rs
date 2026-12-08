// Copyright 2024-2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use nym_api_requests::models::described::type_translation::DeclaredRolesV1;
use nym_api_requests::nym_nodes::SkimmedNodeV1;
use nym_crypto::asymmetric::{ed25519, x25519};
use nym_mixnet_contract_common::NodeId;
use nym_sphinx_addressing::nodes::NymNodeRoutingAddress;
use nym_sphinx_types::Node as SphinxNode;
use serde::{Deserialize, Serialize};
use std::fmt::{Debug, Display};
use std::net::{IpAddr, SocketAddr};
use std::str::FromStr;
use thiserror::Error;

pub use nym_mixnet_contract_common::LegacyMixLayer;

#[derive(Error, Debug)]
pub enum RoutingNodeError {
    #[error("node {node_id} ('{identity}') has not provided any valid ip addresses")]
    NoIpAddressesProvided { node_id: NodeId, identity: String },
}

/// The IP address families a client dials on a gateway. This is a client setting only: a gateway
/// announces the same addresses whatever its clients select.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AddressFamily {
    #[default]
    Ipv4Only,
    Ipv4AndIpv6,
    Ipv6Only,
}

impl AddressFamily {
    /// The position of `ip` among the IP address entries of a listener list, or `None` when this
    /// setting does not dial its family.
    pub fn ip_rank(self, ip: IpAddr) -> Option<u8> {
        match (self, ip) {
            (AddressFamily::Ipv4Only, IpAddr::V4(_)) => Some(0),
            (AddressFamily::Ipv6Only, IpAddr::V6(_)) => Some(0),
            (AddressFamily::Ipv4AndIpv6, IpAddr::V6(_)) => Some(0),
            (AddressFamily::Ipv4AndIpv6, IpAddr::V4(_)) => Some(1),
            (AddressFamily::Ipv4Only, IpAddr::V6(_)) | (AddressFamily::Ipv6Only, IpAddr::V4(_)) => {
                None
            }
        }
    }
}

impl Display for AddressFamily {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AddressFamily::Ipv4Only => write!(f, "ipv4-only"),
            AddressFamily::Ipv4AndIpv6 => write!(f, "ipv4-and-ipv6"),
            AddressFamily::Ipv6Only => write!(f, "ipv6-only"),
        }
    }
}

#[derive(Error, Debug, PartialEq, Eq)]
#[error("'{0}' is not an address family: use ipv4-only, ipv4-and-ipv6 or ipv6-only")]
pub struct UnknownAddressFamily(String);

impl FromStr for AddressFamily {
    type Err = UnknownAddressFamily;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "ipv4-only" => Ok(AddressFamily::Ipv4Only),
            "ipv4-and-ipv6" => Ok(AddressFamily::Ipv4AndIpv6),
            "ipv6-only" => Ok(AddressFamily::Ipv6Only),
            other => Err(UnknownAddressFamily(other.to_string())),
        }
    }
}

/// While gateways still serve plain `ws://`, the `ws://` entries follow the `wss://` entries in a
/// listener list. Phase 5 of the move to TLS on every gateway sets this to `false`.
pub const PLAIN_WS_LISTENERS_PERMITTED: bool = true;

/// Two IP addresses and a hostname, over `wss://` and over `ws://`.
pub const MAX_ENTRY_LISTENERS: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListenerOptions {
    pub address_family: AddressFamily,

    /// Leave out the `wss://<hostname>` and `ws://<hostname>` entries.
    pub no_hostname: bool,

    /// Put the `ws://` entries after the `wss://` entries.
    pub plain_ws: bool,
}

impl ListenerOptions {
    /// The sort key of a listener under these options, or `None` when they leave it out. `ip` is
    /// `None` for a hostname listener.
    pub fn listener_rank(&self, tls: bool, ip: Option<IpAddr>) -> Option<(u8, u8)> {
        if !tls && !self.plain_ws {
            return None;
        }
        let host_rank = match ip {
            Some(ip) => self.address_family.ip_rank(ip)?,
            None if self.no_hostname => return None,
            None => 2,
        };
        Some((u8::from(!tls), host_rank))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EntryDetails {
    // to allow client to choose ipv6 preference, if available
    pub ip_addresses: Vec<IpAddr>,
    pub clients_ws_port: u16,
    pub hostname: Option<String>,
    pub clients_wss_port: Option<u16>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct SupportedRoles {
    pub mixnode: bool,
    pub mixnet_entry: bool,
    pub mixnet_exit: bool,
}

impl From<DeclaredRolesV1> for SupportedRoles {
    fn from(value: DeclaredRolesV1) -> Self {
        SupportedRoles {
            mixnode: value.mixnode,
            mixnet_entry: value.entry,
            mixnet_exit: value.exit_nr && value.exit_ipr,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct RoutingNode {
    pub node_id: NodeId,

    pub mix_host: SocketAddr,

    pub entry: Option<EntryDetails>,
    pub identity_key: ed25519::PublicKey,
    pub sphinx_key: x25519::PublicKey,

    pub supported_roles: SupportedRoles,
}

impl Debug for RoutingNode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RoutingNode")
            .field("node_id", &self.node_id)
            .field("mix_host", &self.mix_host)
            .field("entry", &self.entry)
            .field("identity_key", &self.identity_key.to_base58_string())
            .field("sphinx_key", &self.sphinx_key.to_base58_string())
            .field("supported_roles", &self.supported_roles)
            .finish()
    }
}

impl RoutingNode {
    pub fn ws_entry_address_tls(&self) -> Option<String> {
        let entry = self.entry.as_ref()?;
        let hostname = entry.hostname.as_ref()?;
        let wss_port = entry.clients_wss_port?;

        Some(format!("wss://{hostname}:{wss_port}"))
    }

    /// The listeners of this gateway in the order a client dials them: the `wss://` entries (the
    /// first announced address of each selected family, then the hostname), then the same entries
    /// over `ws://` when `plain_ws` is set. An entry the gateway does not announce is left out.
    pub fn entry_listeners(&self, options: ListenerOptions) -> Vec<String> {
        let Some(entry) = &self.entry else {
            return Vec::new();
        };

        let family = options.address_family;
        let mut ips: Vec<IpAddr> = entry
            .ip_addresses
            .iter()
            .copied()
            .filter(|ip| family.ip_rank(*ip).is_some())
            .collect();
        ips.sort_by_key(|ip| family.ip_rank(*ip));
        ips.dedup_by_key(|ip| family.ip_rank(*ip));

        let hostname = entry.hostname.as_deref().filter(|_| !options.no_hostname);

        let listeners_for = |scheme: &str, port: u16| {
            ips.iter()
                .map(move |ip| format!("{scheme}://{}", SocketAddr::new(*ip, port)))
                .chain(hostname.map(|hostname| format!("{scheme}://{hostname}:{port}")))
                .collect::<Vec<_>>()
        };

        let mut listeners = Vec::new();
        if let Some(wss_port) = entry.clients_wss_port {
            listeners.extend(listeners_for("wss", wss_port));
        }
        if options.plain_ws {
            listeners.extend(listeners_for("ws", entry.clients_ws_port));
        }
        listeners
    }

    pub fn ws_entry_address_no_tls(&self, prefer_ipv6: bool) -> Option<String> {
        let entry = self.entry.as_ref()?;

        if let Some(hostname) = entry.hostname.as_ref() {
            return Some(format!("ws://{hostname}:{}", entry.clients_ws_port));
        }

        if prefer_ipv6 && let Some(ipv6) = entry.ip_addresses.iter().find(|ip| ip.is_ipv6()) {
            return Some(format!(
                "ws://{}",
                SocketAddr::new(*ipv6, entry.clients_ws_port)
            ));
        }

        let any_ip = entry.ip_addresses.first()?;
        Some(format!(
            "ws://{}",
            SocketAddr::new(*any_ip, entry.clients_ws_port)
        ))
    }

    pub fn ws_entry_address(&self, prefer_ipv6: bool) -> Option<String> {
        if let Some(tls) = self.ws_entry_address_tls() {
            return Some(tls);
        }
        self.ws_entry_address_no_tls(prefer_ipv6)
    }

    pub fn identity(&self) -> ed25519::PublicKey {
        self.identity_key
    }
}

impl<'a> From<&'a RoutingNode> for SphinxNode {
    fn from(node: &'a RoutingNode) -> Self {
        // SAFETY: this conversion is infallible as all versions of socket addresses have
        // sufficiently small bytes representation to fit inside `NodeAddressBytes`
        #[allow(clippy::unwrap_used)]
        let node_address_bytes = NymNodeRoutingAddress::from(node.mix_host)
            .try_into()
            .unwrap();

        SphinxNode::new(node_address_bytes, node.sphinx_key.into())
    }
}

impl<'a> TryFrom<&'a SkimmedNodeV1> for RoutingNode {
    type Error = RoutingNodeError;

    fn try_from(value: &'a SkimmedNodeV1) -> Result<Self, Self::Error> {
        // IF YOU EVER ADD "performance" TO RoutingNode,
        // MAKE SURE TO UPDATE THE LAZY IMPLEMENTATION OF
        // `impl NodeDescriptionTopologyExt for NymNodeDescription`!!!

        let Some(first_ip) = value.ip_addresses.first() else {
            return Err(RoutingNodeError::NoIpAddressesProvided {
                node_id: value.node_id,
                identity: value.ed25519_identity_pubkey.to_string(),
            });
        };

        let entry = value.entry.as_ref().map(|entry| EntryDetails {
            ip_addresses: value.ip_addresses.clone(),
            clients_ws_port: entry.ws_port,
            hostname: entry.hostname.clone(),
            clients_wss_port: entry.wss_port,
        });

        Ok(RoutingNode {
            node_id: value.node_id,
            mix_host: SocketAddr::new(*first_ip, value.mix_port),
            entry,
            identity_key: value.ed25519_identity_pubkey,
            sphinx_key: value.x25519_sphinx_pubkey,
            supported_roles: value.supported_roles.into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nym_test_utils::helpers::{dummy_ed25519_keypair, u64_seeded_rng};

    fn gateway(hostname: Option<&str>, wss_port: Option<u16>) -> RoutingNode {
        let ip: IpAddr = "1.2.3.4".parse().unwrap();
        RoutingNode {
            node_id: 1,
            mix_host: SocketAddr::new(ip, 1789),
            entry: Some(EntryDetails {
                ip_addresses: vec![ip],
                clients_ws_port: 9000,
                hostname: hostname.map(str::to_string),
                clients_wss_port: wss_port,
            }),
            identity_key: *dummy_ed25519_keypair(1).public_key(),
            sphinx_key: *x25519::KeyPair::new(&mut u64_seeded_rng(2)).public_key(),
            supported_roles: SupportedRoles {
                mixnode: false,
                mixnet_entry: true,
                mixnet_exit: false,
            },
        }
    }

    const IPV4: &str = "1.2.3.4";
    const IPV6: &str = "2001:db8::1";
    const HOSTNAME: &str = "gateway.example";

    fn gateway_with_addresses(addresses: &[&str]) -> RoutingNode {
        let mut node = gateway(Some(HOSTNAME), Some(9001));
        if let Some(entry) = node.entry.as_mut() {
            entry.ip_addresses = addresses.iter().map(|ip| ip.parse().unwrap()).collect();
        }
        node
    }

    fn options(
        address_family: AddressFamily,
        no_hostname: bool,
        plain_ws: bool,
    ) -> ListenerOptions {
        ListenerOptions {
            address_family,
            no_hostname,
            plain_ws,
        }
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

        for family in families {
            for addresses in gateways {
                let node = gateway_with_addresses(addresses);
                let transition = transition_list(family, addresses);
                for no_hostname in [false, true] {
                    for plain_ws in [true, false] {
                        let expected: Vec<String> = transition
                            .iter()
                            .filter(|url| !(no_hostname && url.contains(HOSTNAME)))
                            .filter(|url| plain_ws || url.starts_with("wss://"))
                            .map(|url| url.to_string())
                            .collect();
                        assert_eq!(
                            node.entry_listeners(options(family, no_hostname, plain_ws)),
                            expected,
                            "{family}, {addresses:?}, no_hostname {no_hostname}, plain_ws {plain_ws}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn entry_listeners_for_nymvpn_mixnet_mode() {
        // the default setting with no_hostname: one entry after phase 5, two during the transition
        let node = gateway_with_addresses(&[IPV4, IPV6]);
        assert_eq!(
            node.entry_listeners(options(AddressFamily::Ipv4Only, true, true)),
            vec!["wss://1.2.3.4:9001", "ws://1.2.3.4:9000"]
        );
        assert_eq!(
            node.entry_listeners(options(AddressFamily::Ipv4Only, true, false)),
            vec!["wss://1.2.3.4:9001"]
        );
    }

    #[test]
    fn entry_listeners_do_not_depend_on_the_announced_address_order() {
        let node = gateway_with_addresses(&[IPV6, IPV4]);
        assert_eq!(
            node.entry_listeners(options(AddressFamily::Ipv4Only, true, true)),
            vec!["wss://1.2.3.4:9001", "ws://1.2.3.4:9000"]
        );
        assert_eq!(
            node.entry_listeners(options(AddressFamily::Ipv4AndIpv6, true, false)),
            vec!["wss://[2001:db8::1]:9001", "wss://1.2.3.4:9001"]
        );
    }

    #[test]
    fn entry_listeners_use_the_first_announced_address_of_each_family() {
        let node = gateway_with_addresses(&[IPV4, "5.6.7.8", IPV6, "2001:db8::2"]);
        assert_eq!(
            node.entry_listeners(options(AddressFamily::Ipv4AndIpv6, true, false)),
            vec!["wss://[2001:db8::1]:9001", "wss://1.2.3.4:9001"]
        );
        assert_eq!(
            node.entry_listeners(options(AddressFamily::Ipv4AndIpv6, false, true))
                .len(),
            MAX_ENTRY_LISTENERS
        );
    }

    #[test]
    fn entry_listeners_without_a_wss_port_have_only_ws_entries() {
        let node = gateway(Some(HOSTNAME), None);
        assert_eq!(
            node.entry_listeners(options(AddressFamily::Ipv4Only, false, true)),
            vec!["ws://1.2.3.4:9000", "ws://gateway.example:9000"]
        );
        assert!(
            node.entry_listeners(options(AddressFamily::Ipv4Only, false, false))
                .is_empty()
        );
    }

    #[test]
    fn entry_listeners_of_a_hostless_gateway_have_only_ip_entries() {
        let node = gateway(None, Some(9001));
        assert_eq!(
            node.entry_listeners(options(AddressFamily::Ipv4Only, false, true)),
            vec!["wss://1.2.3.4:9001", "ws://1.2.3.4:9000"]
        );
        assert!(
            node.entry_listeners(options(AddressFamily::Ipv6Only, false, true))
                .is_empty()
        );
    }

    #[test]
    fn entry_listeners_of_a_node_without_entry_details_are_empty() {
        let mut node = gateway(Some(HOSTNAME), Some(9001));
        node.entry = None;
        assert!(
            node.entry_listeners(options(AddressFamily::Ipv4AndIpv6, false, true))
                .is_empty()
        );
    }

    #[test]
    fn listener_rank_applies_the_options() {
        let v4: IpAddr = IPV4.parse().unwrap();
        let v6: IpAddr = IPV6.parse().unwrap();

        let dual = options(AddressFamily::Ipv4AndIpv6, false, true);
        assert_eq!(dual.listener_rank(true, Some(v6)), Some((0, 0)));
        assert_eq!(dual.listener_rank(true, Some(v4)), Some((0, 1)));
        assert_eq!(dual.listener_rank(true, None), Some((0, 2)));
        assert_eq!(dual.listener_rank(false, Some(v6)), Some((1, 0)));

        let v4_only = options(AddressFamily::Ipv4Only, true, false);
        assert_eq!(v4_only.listener_rank(true, Some(v4)), Some((0, 0)));
        assert_eq!(v4_only.listener_rank(true, Some(v6)), None);
        assert_eq!(v4_only.listener_rank(true, None), None);
        assert_eq!(v4_only.listener_rank(false, Some(v4)), None);

        let v6_only = options(AddressFamily::Ipv6Only, false, true);
        assert_eq!(v6_only.listener_rank(false, Some(v4)), None);
    }

    #[test]
    fn address_family_parses_and_prints_the_same_names() {
        for family in [
            AddressFamily::Ipv4Only,
            AddressFamily::Ipv4AndIpv6,
            AddressFamily::Ipv6Only,
        ] {
            assert_eq!(family.to_string().parse::<AddressFamily>(), Ok(family));
        }
        assert!("ipv6".parse::<AddressFamily>().is_err());
        assert_eq!(AddressFamily::default(), AddressFamily::Ipv4Only);
    }

    #[test]
    fn ws_entry_address_no_tls_brackets_ipv6() {
        let mut node = gateway(None, None);
        if let Some(entry) = node.entry.as_mut() {
            entry.ip_addresses = vec![IPV6.parse().unwrap()];
        }
        assert_eq!(
            node.ws_entry_address_no_tls(true),
            Some("ws://[2001:db8::1]:9000".to_string())
        );
    }
}
