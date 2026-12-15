// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! Topology file types and the in-memory network directory.
//!
//! The topology is loaded from `topology.json` and contains everything needed
//! to construct a node or client (including private config such as keys).
//! The [`directory::Directory`] holds only the public-facing routing information
//! visible to other participants in the network.

use std::net::SocketAddr;

use anyhow::{Context, bail};
use nym_crypto::asymmetric::x25519;
use rand::{CryptoRng, Rng};
use serde::{Deserialize, Serialize};
use strum::{EnumCount, EnumIter, IntoEnumIterator};

use crate::{client::ClientId, node::NodeId};

pub mod directory;
mod hex_private_key;

/// The one sphinx key rotation the whole run lives in: every node holds its key under it and every
/// client builds packets for it.
///
/// Rotation is frozen rather than absent. Neither `0` nor `u32::MAX` would do, since both read as
/// an unknown rotation, which the LP path drops.
pub const SPHINX_KEY_ROTATION_ID: u32 = 1;

/// The epoch the run's rewarded set belongs to, frozen for the same reason.
pub const EPOCH_ID: u32 = 1;

const NODE_PORT: u16 = 51264;
const CLIENT_MIX_PORT: u16 = 9000;
const CLIENT_APP_PORT: u16 = 9001;

/// `127.0.0.{id}`, so every participant has an IP of its own.
fn loopback(id: u8, port: u16) -> SocketAddr {
    SocketAddr::from(([127, 0, 0, id], port))
}

/// What a node does for the length of the run, as an epoch's rewarded set would say.
///
/// Roles are disjoint, and that is the point: a route runs entry gateway, the three mix layers,
/// then the recipient's gateway, so consecutive hops are always drawn from different roles and a
/// node is never its own next hop.
#[derive(Copy, Clone, Debug, Serialize, Deserialize, PartialEq, Eq, EnumIter, EnumCount)]
#[serde(rename_all = "snake_case")]
pub enum NodeRole {
    Layer1,
    Layer2,
    Layer3,
    /// Entry and exit at once: clients send through one and are reached through one.
    Gateway,
}

/// Per-node configuration stored in `topology.json`.
#[derive(Serialize, Deserialize)]
pub struct TopologyNode {
    /// Unique identifier for this node within the topology.
    pub node_id: NodeId,
    /// UDP address on which the node listens for incoming packets.
    pub socket_address: SocketAddr,
    /// What this node does in the network - see [`NodeRole`].
    pub role: NodeRole,
    /// Notional reliability percentage (0–100); reserved for future use.
    pub reliability: u8,
    /// Sphinx (X25519) private key used by this node to unwrap packets.
    #[serde(with = "hex_private_key")]
    pub sphinx_private_key: x25519::PrivateKey,
}

impl TopologyNode {
    /// Construct a [`TopologyNode`] with a Sphinx keypair drawn from `rng`.
    ///
    /// A seeded `rng` is what lets a test build the same topology twice.
    pub fn new<R: Rng + CryptoRng>(
        rng: &mut R,
        node_id: NodeId,
        reliability: u8,
        socket_address: SocketAddr,
        role: NodeRole,
    ) -> Self {
        Self {
            node_id,
            socket_address,
            role,
            reliability,
            sphinx_private_key: x25519::PrivateKey::new(rng),
        }
    }
}

/// Per-client configuration stored in `topology.json`.
#[derive(Serialize, Deserialize)]
pub struct TopologyClient {
    /// Unique identifier for this client within the topology.
    pub client_id: ClientId,
    /// UDP address the client uses to talk to the mix network.
    pub mixnet_address: SocketAddr,
    /// UDP address where the client listens for messages from user applications
    /// (e.g. the standalone `client` binary).  Not included in the
    /// [`Directory`](directory::Directory).
    pub app_address: SocketAddr,
    /// Sphinx (X25519) private key used by this client to unwrap packets.
    #[serde(with = "hex_private_key")]
    pub sphinx_private_key: x25519::PrivateKey,
}

impl TopologyClient {
    /// Construct a [`TopologyClient`] with the given addresses and a Sphinx keypair drawn from
    /// `rng`.
    pub fn new<R: Rng + CryptoRng>(
        rng: &mut R,
        client_id: ClientId,
        mixnet_address: SocketAddr,
        app_address: SocketAddr,
    ) -> Self {
        Self {
            client_id,
            mixnet_address,
            app_address,
            sphinx_private_key: x25519::PrivateKey::new(rng),
        }
    }
}

/// Root topology file structure, deserialised from `topology.json`.
#[derive(Serialize, Deserialize)]
pub struct Topology {
    /// Every mix node participating in the simulation.
    pub nodes: Vec<TopologyNode>,
    /// Every simulated client with sockets bound to localhost.
    pub clients: Vec<TopologyClient>,
}

impl Topology {
    /// One node per entry of `roles`, then `clients` clients, each on a loopback IP of its own.
    ///
    /// Ids run from 1, nodes first, and the last byte of each participant's IP is its id: LP
    /// sessions between nodes are keyed by IP, so no two may share one. Keys are drawn from `rng`.
    ///
    /// # Errors
    ///
    /// Returns an error if `roles` leaves a role unfilled, or if there are more participants than
    /// ids.
    pub fn generate<R: Rng + CryptoRng>(
        rng: &mut R,
        roles: impl IntoIterator<Item = NodeRole>,
        clients: u8,
    ) -> anyhow::Result<Self> {
        let nodes = roles
            .into_iter()
            .zip(1..=NodeId::MAX)
            .map(|(role, node_id)| {
                TopologyNode::new(rng, node_id, 100, loopback(node_id, NODE_PORT), role)
            })
            .collect::<Vec<_>>();

        // clients take the ids, and so the loopback addresses, after the nodes
        let first_client = nodes.len() as u16 + 1;
        let clients = (first_client..first_client + u16::from(clients))
            .map(|id| {
                let client_id = ClientId::try_from(id)
                    .context("too many participants for a loopback address each")?;
                Ok(TopologyClient::new(
                    rng,
                    client_id,
                    loopback(client_id, CLIENT_MIX_PORT),
                    loopback(client_id, CLIENT_APP_PORT),
                ))
            })
            .collect::<anyhow::Result<Vec<_>>>()?;

        let topology = Topology { nodes, clients };
        topology.validate()?;

        Ok(topology)
    }

    /// Read and validate a topology file.
    pub fn load(path: &str) -> anyhow::Result<Self> {
        let data = std::fs::read_to_string(path).context("Failed to read topology file")?;
        let topology: Self = serde_json::from_str(&data).context("Topology file malformed")?;

        topology.validate()?;

        Ok(topology)
    }

    fn validate(&self) -> anyhow::Result<()> {
        if self.nodes.len() < NodeRole::COUNT {
            bail!(
                "a simulation needs at least {} nodes, this topology has {}",
                NodeRole::COUNT,
                self.nodes.len()
            );
        }

        // a route touches every role in turn, so one unfilled role means no route exists
        for role in NodeRole::iter() {
            if !self.nodes.iter().any(|node| node.role == role) {
                bail!("no node has the {role:?} role, so no route can be built");
            }
        }

        Ok(())
    }
}
