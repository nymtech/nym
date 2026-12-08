// Copyright 2024-2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use nym_api_requests::models::described::type_translation::DeclaredRolesV1;
use nym_api_requests::nym_nodes::SkimmedNodeV1;
use nym_crypto::asymmetric::{ed25519, x25519};
use nym_mixnet_contract_common::NodeId;
use nym_sphinx_addressing::nodes::NymNodeRoutingAddress;
use nym_sphinx_types::Node as SphinxNode;
use serde::{Deserialize, Serialize};
use std::fmt::Debug;
use std::net::{IpAddr, SocketAddr};
use thiserror::Error;

pub use nym_mixnet_contract_common::LegacyMixLayer;

#[derive(Error, Debug)]
pub enum RoutingNodeError {
    #[error("node {node_id} ('{identity}') has not provided any valid ip addresses")]
    NoIpAddressesProvided { node_id: NodeId, identity: String },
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

    // a gateway that announces a wss port serves a certificate for every address it announces
    fn ws_entry_address_tls_ip(&self, prefer_ipv6: bool) -> Option<String> {
        let entry = self.entry.as_ref()?;
        let wss_port = entry.clients_wss_port?;

        let ipv6 = prefer_ipv6
            .then(|| entry.ip_addresses.iter().find(|ip| ip.is_ipv6()))
            .flatten();
        let ip = ipv6.or(entry.ip_addresses.first())?;
        Some(format!("wss://{}", SocketAddr::new(*ip, wss_port)))
    }

    /// The `wss://` listeners of this gateway: an announced IP address first, then the
    /// hostname unless `no_hostname` is set.
    pub fn wss_entry_address_with_fallback(
        &self,
        prefer_ipv6: bool,
        no_hostname: bool,
    ) -> (Option<String>, Option<String>) {
        let hostname_address = if no_hostname {
            None
        } else {
            self.ws_entry_address_tls()
        };
        match self.ws_entry_address_tls_ip(prefer_ipv6) {
            Some(ip_address) => (Some(ip_address), hostname_address),
            None => (hostname_address, None),
        }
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

    pub fn ws_entry_address_with_fallback(
        &self,
        prefer_ipv6: bool,
        no_hostname: bool,
    ) -> (Option<String>, Option<String>) {
        let Some(entry) = &self.entry else {
            return (None, None);
        };

        // Put ipv6 first or keep them as is
        let ips: Vec<&IpAddr> = if prefer_ipv6 {
            entry
                .ip_addresses
                .iter()
                .filter(|ip| ip.is_ipv6())
                .chain(entry.ip_addresses.iter().filter(|ip| ip.is_ipv4()))
                .collect()
        } else {
            entry.ip_addresses.iter().collect()
        };
        let mut ip_ws_addresses = ips
            .into_iter()
            .map(|ip| format!("ws://{}", SocketAddr::new(*ip, entry.clients_ws_port)));

        if let (Some(wss_address), wss_fallback) =
            self.wss_entry_address_with_fallback(prefer_ipv6, no_hostname)
        {
            return (
                Some(wss_address),
                wss_fallback.or_else(|| ip_ws_addresses.next()),
            );
        }

        // Put hostname first if we want it
        let maybe_hostname_ws_address = if !no_hostname {
            entry
                .hostname
                .as_ref()
                .map(|hostname| format!("ws://{hostname}:{}", entry.clients_ws_port))
        } else {
            None
        };

        // chain everything and keep the top two as ws addresses
        let ws_addresses: Vec<_> = maybe_hostname_ws_address
            .into_iter()
            .chain(ip_ws_addresses)
            .take(2)
            .collect();

        (ws_addresses.first().cloned(), ws_addresses.get(1).cloned())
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

    fn dual_stack_gateway(wss_port: Option<u16>) -> RoutingNode {
        let mut node = gateway(None, wss_port);
        if let Some(entry) = node.entry.as_mut() {
            entry.ip_addresses = vec!["1.2.3.4".parse().unwrap(), "2001:db8::1".parse().unwrap()];
        }
        node
    }

    #[test]
    fn hostless_gateway_with_wss_port_uses_wss_ip_with_ws_ip_fallback() {
        let node = gateway(None, Some(9001));
        assert_eq!(
            node.ws_entry_address_with_fallback(false, false),
            (
                Some("wss://1.2.3.4:9001".to_string()),
                Some("ws://1.2.3.4:9000".to_string())
            )
        );
    }

    #[test]
    fn hostname_gateway_with_wss_port_uses_wss_ip_with_wss_hostname_fallback() {
        let node = gateway(Some("gateway.example"), Some(9001));
        assert_eq!(
            node.ws_entry_address_with_fallback(false, false),
            (
                Some("wss://1.2.3.4:9001".to_string()),
                Some("wss://gateway.example:9001".to_string())
            )
        );
    }

    #[test]
    fn no_hostname_uses_wss_ip_with_ws_ip_fallback() {
        let node = gateway(Some("gateway.example"), Some(9001));
        assert_eq!(
            node.ws_entry_address_with_fallback(false, true),
            (
                Some("wss://1.2.3.4:9001".to_string()),
                Some("ws://1.2.3.4:9000".to_string())
            )
        );
    }

    #[test]
    fn wss_ip_follows_ipv6_preference_with_brackets() {
        let node = dual_stack_gateway(Some(9001));
        assert_eq!(
            node.ws_entry_address_with_fallback(true, false),
            (
                Some("wss://[2001:db8::1]:9001".to_string()),
                Some("ws://[2001:db8::1]:9000".to_string())
            )
        );
        assert_eq!(
            node.ws_entry_address_with_fallback(false, false),
            (
                Some("wss://1.2.3.4:9001".to_string()),
                Some("ws://1.2.3.4:9000".to_string())
            )
        );
    }

    #[test]
    fn ws_entry_address_with_fallback_without_wss_port_uses_ws_hostname() {
        let node = gateway(Some("gateway.example"), None);
        assert_eq!(
            node.ws_entry_address_with_fallback(false, false),
            (
                Some("ws://gateway.example:9000".to_string()),
                Some("ws://1.2.3.4:9000".to_string())
            )
        );
    }

    #[test]
    fn without_wss_port_or_hostname_uses_ws_ips() {
        let node = dual_stack_gateway(None);
        assert_eq!(
            node.ws_entry_address_with_fallback(false, false),
            (
                Some("ws://1.2.3.4:9000".to_string()),
                Some("ws://[2001:db8::1]:9000".to_string())
            )
        );
    }

    #[test]
    fn ws_entry_addresses_bracket_ipv6() {
        let mut node = gateway(None, None);
        if let Some(entry) = node.entry.as_mut() {
            entry.ip_addresses = vec!["2001:db8::1".parse().unwrap()];
        }
        assert_eq!(
            node.ws_entry_address_with_fallback(true, false),
            (Some("ws://[2001:db8::1]:9000".to_string()), None)
        );
        assert_eq!(
            node.ws_entry_address_no_tls(true),
            Some("ws://[2001:db8::1]:9000".to_string())
        );
    }

    #[test]
    fn tls_only_uses_wss_ip_with_wss_hostname_fallback() {
        let node = gateway(Some("gateway.example"), Some(9001));
        assert_eq!(
            node.wss_entry_address_with_fallback(false, false),
            (
                Some("wss://1.2.3.4:9001".to_string()),
                Some("wss://gateway.example:9001".to_string())
            )
        );
    }

    #[test]
    fn tls_only_with_no_hostname_uses_only_wss_ip() {
        let node = gateway(Some("gateway.example"), Some(9001));
        assert_eq!(
            node.wss_entry_address_with_fallback(false, true),
            (Some("wss://1.2.3.4:9001".to_string()), None)
        );
    }

    #[test]
    fn tls_only_without_wss_port_has_no_listener() {
        let node = gateway(Some("gateway.example"), None);
        assert_eq!(
            node.wss_entry_address_with_fallback(false, false),
            (None, None)
        );
    }
}
