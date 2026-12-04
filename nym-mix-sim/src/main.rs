// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! Binary entry point for the `nym-mix-sim` CLI tool.
//!
//! Provides two subcommands:
//!
//! * **`init-topology`** — generate a `topology.json` file describing N
//!   localhost mix nodes and C clients, each on its own loopback address.
//! * **`run`** — load a topology, spin up the chosen [`SimDriver`], and drive
//!   the simulation until Ctrl-C.  Supports automatic tick mode (configurable
//!   interval via `--tick-duration`) or manual RETURN-driven stepping
//!   (`--manual`).  Use the standalone `mix-client` binary to inject packets
//!   while the simulation is running.

use std::{net::SocketAddr, time::Duration};

use clap::{Parser, Subcommand};
use strum::{EnumCount, IntoEnumIterator};

use nym_mix_sim::{
    driver::SimDriver,
    topology::{NodeRole, Topology, TopologyClient, TopologyNode},
};
use tracing::info;

#[derive(Parser)]
#[command(name = "nym-mix-sim", about = "Nym mix network simulator")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Generate a topology.json file with a given number of nodes and clients
    InitTopology {
        /// Number of mix nodes to generate.
        ///
        /// Each node receives an auto-assigned ID (`1..=N`), the address `127.0.0.{id}:51264`, and a
        /// role round-robin over the three mix layers and the gateways.
        #[arg(short, long, default_value_t = 4)]
        nodes: u8,

        /// Number of clients to generate.
        ///
        /// Each client receives an auto-assigned ID (`N+1..=N+C`) and two addresses on
        /// `127.0.0.{id}`: a mix-network socket on port 9000 and an app socket on port 9001.
        #[arg(short, long, default_value_t = 2)]
        clients: u8,

        /// Output file path
        #[arg(short, long, default_value = "topology.json")]
        output: String,
    },

    /// Run the mix simulation with a given topology file
    Run {
        /// Path to the topology.json file
        #[arg(short, long, default_value = "topology.json")]
        topology: String,

        /// Use manual (RETURN-driven) mode instead of automatic ticks.
        #[arg(short, long)]
        manual: bool,

        /// Suppress node state display after each tick phase (manual mode only).
        #[arg(long)]
        no_display_state: bool,

        /// Tick duration, with a unit: `10ms`, `500us`, `1s`, ...
        #[arg(short = 'd', long, default_value = "10ms", value_parser = humantime::parse_duration)]
        tick_duration: Duration,

        /// Simulation driver to use: simple | sphinx | nym-node (default).
        #[arg(long, default_value_t = SimDriver::NymNode)]
        driver: SimDriver,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    nym_bin_common::logging::setup_tracing_logger();

    let cli = Cli::parse();

    match cli.command {
        Commands::InitTopology {
            nodes,
            clients,
            output,
        } => {
            if (nodes as usize) < NodeRole::COUNT {
                anyhow::bail!(
                    "a simulation needs at least {} nodes, {nodes} requested",
                    NodeRole::COUNT
                );
            }

            info!("Generating topology with {nodes} node(s) and {clients} client(s)");
            // round-robin over the roles, so every one is filled and the rest spread evenly
            let node_list = (0..nodes)
                .zip(NodeRole::iter().cycle())
                .map(|(id, role)| {
                    let node_id = id + 1;
                    let addr = SocketAddr::from(([127, 0, 0, node_id], 51264));

                    TopologyNode::new(node_id, 100, addr, role)
                })
                .collect();
            // clients take the ids, and so the loopback addresses, after the nodes
            let client_list = (nodes..nodes + clients)
                .map(|id| {
                    let client_id = id + 1;
                    let mix_addr = SocketAddr::from(([127, 0, 0, client_id], 9000));
                    let app_addr = SocketAddr::from(([127, 0, 0, client_id], 9001));
                    TopologyClient::new(client_id, mix_addr, app_addr)
                })
                .collect();
            let topology = Topology {
                nodes: node_list,
                clients: client_list,
            };
            let json = serde_json::to_string_pretty(&topology)?;
            std::fs::write(&output, &json)?;
            info!("Topology written to {output}");
            info!(
                "Make sure addresses from 127.0.0.1 until 127.0.0.{} are bound to an interface",
                nodes + clients
            )
        }
        Commands::Run {
            topology,
            manual,
            no_display_state,
            tick_duration,
            driver,
        } => {
            info!("Loading topology from {topology} with driver={driver}");
            driver
                .run(topology, manual, !no_display_state, tick_duration)
                .await?;
        }
    }

    Ok(())
}
