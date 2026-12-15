// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! Sphinx-based driver.
//!

use std::{sync::Arc, time::Instant};

use crate::{
    client::{MixSimClient, sphinx::SphinxClient},
    driver::MixSimDriver,
    node::{MixSimNode, sphinx::SphinxNode},
    sim::env::SimEnv,
    topology::{Topology, directory::Directory},
};

/// Concrete [`MixSimDriver`] instantiation that uses [`SphinxPacket`](nym_sphinx::SphinxPacket)s.
impl MixSimDriver {
    /// Build the driver over whatever world `env` provides, given a Topology
    pub fn sphinx(topology: Topology, env: &mut dyn SimEnv) -> anyhow::Result<Self> {
        let directory: Arc<Directory> = Arc::new((&topology).into());

        let mut nodes: Vec<Box<dyn MixSimNode + Send>> = Vec::with_capacity(topology.nodes.len());
        for top_node in topology.nodes {
            let node = SphinxNode::new(top_node, directory.clone(), env)?;
            nodes.push(Box::new(node));
        }

        let mut clients: Vec<Box<dyn MixSimClient + Send>> =
            Vec::with_capacity(topology.clients.len());
        for top_client in topology.clients {
            let client = SphinxClient::new(top_client, directory.clone(), Instant::now(), env)?;
            clients.push(Box::new(client));
        }

        Ok(MixSimDriver::new(nodes, clients))
    }
}
