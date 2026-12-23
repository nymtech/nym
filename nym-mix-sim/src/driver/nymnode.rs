// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! [`NymNodeMixDriver`] — concrete driver running the real
//! [`NymNodeDataPipeline`] for each mix node, with sphinx-in-LP clients.
//!
//! Timestamps are [`Instant`]s, as [`NymNodeDataPipeline`] requires; in manual mode each step
//! advances them by the tick duration rather than following the wall clock.
//!
//! [`NymNodeDataPipeline`]: nym_node::node::lp::data::handler::pipeline::NymNodeDataPipeline

use std::sync::Arc;

use nym_client_core::client::lp::data::shared::LpGatewaySession;
use nym_lp::{KEM, SessionsMock};
use nym_node::node::lp::active_sessions::LpPeer;
use tracing::info;

use crate::{
    client::{
        MixSimClient,
        nymnode::{SimNymClient, SimNymClientLpIdentity},
    },
    driver::MixSimDriver,
    node::{
        MixSimNode,
        nymnode::{SimNymNode, SimNymNodeLpIdentity},
    },
    sim::env::SimEnv,
    topology::{Topology, directory::Directory},
};

/// Give every pair of nodes an LP session.
///
/// The simulator has no control plane, so nothing would otherwise dial. Each session pair is made
/// the way a finished handshake leaves it, through [`SessionsMock`], and from there the data plane
/// is production code: real transport keys, real counters, real replay windows. The handshake
/// itself is the control plane's, and tested there.
///
/// A node finds its sessions by receiver index, which is drawn from the seed, so each pair is
/// seeded with the ids it connects, plus whether it is between nodes or with a client - node and
/// client ids overlap.
///
/// Every pair is established up front rather than on demand, so a node is never without a session
/// once ticking starts.
fn establish_sessions(nodes: &[SimNymNodeLpIdentity]) -> anyhow::Result<()> {
    let mut established = 0;

    for (i, initiator) in nodes.iter().enumerate() {
        for responder in nodes.iter().skip(i + 1) {
            let seed = u64::from_le_bytes([initiator.node_id, responder.node_id, 0, 0, 0, 0, 0, 0]);
            let pair = SessionsMock::mock_seeded_between(
                seed,
                &initiator.local_peer,
                &responder.local_peer,
                KEM::MlKem768,
            );

            // each side keys its session by the address it will send to
            initiator.shared_state.sessions.insert_addressed_session(
                LpPeer::node(responder.socket_address.ip()),
                pair.initiator,
            )?;
            responder.shared_state.sessions.insert_addressed_session(
                LpPeer::node(initiator.socket_address.ip()),
                pair.responder,
            )?;

            established += 1;
        }
    }

    info!("established {established} LP session(s) between simulated nodes");
    Ok(())
}

/// Give every client an LP session with every node.
///
/// A client draws a fresh entry gateway per packet, so it needs a session with every gateway - in a
/// real mixnet it would register with one gateway and reach the rest through it. Sessions with the
/// mix layers go unused, but setting them up for every node keeps this independent of roles.
///
/// Registration is what would normally tell the node which client a session belongs to; with no
/// control plane here, the driver binds it directly.
fn establish_client_sessions(
    clients: &[SimNymClientLpIdentity],
    nodes: &[SimNymNodeLpIdentity],
) -> anyhow::Result<()> {
    let mut established = 0;

    for client in clients {
        for node in nodes {
            // the 1 keeps these apart from the node pairs, see `establish_sessions`
            let seed = u64::from_le_bytes([client.client_id, node.node_id, 1, 0, 0, 0, 0, 0]);
            let pair = SessionsMock::mock_seeded_between(
                seed,
                &client.local_peer,
                &node.local_peer,
                KEM::MlKem768,
            );

            client.sessions.insert(LpGatewaySession {
                gateway: node.identity,
                session: pair.initiator,
                data_address: node.socket_address,
                last_heard: std::time::Instant::now(),
            });
            node.shared_state
                .sessions
                .insert_addressed_session(LpPeer::client(client.client_address), pair.responder)?;

            established += 1;
        }
    }

    info!("established {established} LP session(s) between clients and nodes");
    Ok(())
}

impl MixSimDriver {
    /// Build a driver over whatever world `env` provides, with the given topology
    /// One [`SimNymNode`] per topology node and one [`SimNymClient`] per
    /// topology client.
    ///
    /// [`SimNymNode`]: crate::node::nymnode::SimNymNode
    /// [`SimNymClient`]: crate::client::nymnode::SimNymClient
    pub fn nym_node(topology: Topology, env: &mut dyn SimEnv) -> anyhow::Result<Self> {
        let directory: Arc<Directory> = Arc::new((&topology).into());

        let mut nodes: Vec<Box<dyn MixSimNode + Send>> = Vec::with_capacity(topology.nodes.len());
        let mut identities = Vec::with_capacity(topology.nodes.len());
        for top_node in topology.nodes {
            info!("Setting up node {}", top_node.node_id);
            let (node, identity) = SimNymNode::new(top_node, directory.clone(), env)?;
            nodes.push(Box::new(node));
            identities.push(identity);
        }

        let mut clients: Vec<Box<dyn MixSimClient + Send>> =
            Vec::with_capacity(topology.clients.len());
        let mut client_identities = Vec::with_capacity(topology.clients.len());
        for top_client in topology.clients {
            let (client, identity) = SimNymClient::new(top_client, directory.clone(), env)?;
            clients.push(Box::new(client));
            client_identities.push(identity);
        }

        info!("Establishing LP sessions");
        establish_sessions(&identities)?;
        establish_client_sessions(&client_identities, &identities)?;

        Ok(MixSimDriver::new(nodes, clients))
    }
}
