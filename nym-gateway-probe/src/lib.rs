// Copyright 2024 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

use crate::common::bandwidth_helpers::build_bandwidth_controller;
use crate::common::bridge::{BridgePeer, bridge_probe};
use crate::common::helpers;
use crate::common::nodes::{TestedNodeDetails, TestedNodeLpDetails};
use crate::common::probe_tests::{
    LpWgRegistration, do_ping, do_socks5_connectivity_test, lp_register_wg_peer, wg_tunnel_probe,
};
use crate::common::types::{Entry, LpProbeResults};
use crate::config::{CredentialArgs, CredentialMode, NetstackArgs, ProbeConfig};
use nym_bandwidth_controller::BandwidthTicketProvider;
use nym_client_core::config::ForgetMe;
use nym_config::defaults::NymNetworkDetails;
use nym_credentials_interface::TicketType;
use nym_sdk::mixnet::{
    Ephemeral, KeyStore, MixnetClient, MixnetClientBuilder, MixnetClientStorage, StoragePaths,
};
use nym_topology::{HardcodedTopologyProvider, NymTopology};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;
use tracing::*;

pub use crate::common::nodes::{NymApiDirectory, query_gateway_by_ip};
pub use crate::common::types::{PortCheckResult, PortsCheckSummary, ProbeOutcome, ProbeResult};

mod common;
pub use common::types;
pub mod config;

pub struct Probe {
    /// Entry node
    entry_node: TestedNodeDetails,
    /// Optional exit gateway node. If not provided, entry will be used
    exit_node: Option<TestedNodeDetails>,

    config: ProbeConfig,

    network: NymNetworkDetails,

    topology: Option<NymTopology>,
}

#[derive(Debug, Clone)]
pub struct RunPortsConfig {
    pub min_gateway_mixnet_performance: Option<u8>,
    pub ignore_egress_epoch_role: bool,
    pub netstack_args: NetstackArgs,
}

// Port checks always target a bonded gateway. There are two entry points:
//   - `run_ports`   : local CLI, on-disk storage + mnemonic.
//   - `run_ports_for_agent`: NS agent, ephemeral storage + ticket materials.

struct PortScanRun {
    can_register: bool,
    port_results: BTreeMap<String, bool>,
    last_error: Option<String>,
}

/// Validated info needed to run a WG port-check.
struct PortCheckSetup {
    exit_node: TestedNodeDetails,
    exit_identity: String,
    lp_data: TestedNodeLpDetails,
    port_check_target: String,
    ports_count: usize,
}

impl PortCheckSetup {
    fn new(exit_node: TestedNodeDetails, config: &RunPortsConfig) -> anyhow::Result<Self> {
        let exit_identity = exit_node.identity.to_string();

        let Some(lp_data) = exit_node.lp_data.clone() else {
            anyhow::bail!("Gateway {exit_identity} has no LP data — not a functional exit");
        };

        let ports_count = config.netstack_args.port_check_ports.len();
        if ports_count == 0 {
            anyhow::bail!(
                "No ports specified. Use --check-ports 80,443,22021 or --check-all-ports"
            );
        }

        Ok(Self {
            exit_node,
            exit_identity,
            lp_data,
            port_check_target: config.netstack_args.port_check_target.clone(),
            ports_count,
        })
    }
}

impl Probe {
    fn parse_port_check_targets(raw: &str) -> Vec<String> {
        raw.split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .collect()
    }

    async fn is_target_reachable(host: &str) -> bool {
        let timeout = Duration::from_secs(2);

        for port in [80u16, 443u16] {
            if tokio::time::timeout(timeout, tokio::net::TcpStream::connect((host, port)))
                .await
                .is_ok_and(|res| res.is_ok())
            {
                return true;
            }
        }

        false
    }

    async fn run_port_scan_with_retries(
        setup: &PortCheckSetup,
        bandwidth_provider: &dyn BandwidthTicketProvider,
        netstack_args: NetstackArgs,
        awg_args: Option<String>,
    ) -> PortScanRun {
        let mut port_results: BTreeMap<String, bool> = BTreeMap::new();
        let mut can_register = false;
        let mut last_error = None;
        let max_attempts = 3;

        for attempt in 1..=max_attempts {
            if attempt > 1 {
                info!("Retrying LP registration (attempt {attempt}/{max_attempts})...");
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            }

            let registration = match lp_register_wg_peer(
                setup.exit_node.identity,
                setup.lp_data.clone(),
                TicketType::V1WireguardExit,
                bandwidth_provider,
            )
            .await
            {
                Ok(registration) => registration,
                Err(e) => {
                    warn!("LP registration error: {e} (attempt {attempt}/{max_attempts})");
                    last_error = Some(format!("LP registration error: {e}"));
                    continue;
                }
            };

            let Some(tunnel) = registration.tunnel else {
                warn!("LP registration did not complete (attempt {attempt}/{max_attempts})");
                last_error = Some(
                    registration
                        .outcome
                        .error
                        .unwrap_or_else(|| "LP registration did not complete".into()),
                );
                continue;
            };

            match wg_tunnel_probe(
                tunnel,
                awg_args.clone(),
                netstack_args.clone(),
                true, // port_check_only
            )
            .await
            {
                Ok(outcome) => {
                    can_register = true;
                    port_results = outcome
                        .port_check_results
                        .unwrap_or_default()
                        .into_iter()
                        .collect();
                    let open = port_results.values().filter(|&&v| v).count();
                    info!(
                        "Port check complete: {}/{} ports open",
                        open,
                        port_results.len()
                    );
                    break;
                }
                Err(e) => {
                    warn!("WG probe error: {e} (attempt {attempt}/{max_attempts})");
                    last_error = Some(format!("WG probe error: {e}"));
                }
            }
        }

        PortScanRun {
            can_register,
            port_results,
            last_error,
        }
    }

    /// Pick a reachable target, register with the exit over LP, run the port scan.
    async fn port_check(
        setup: PortCheckSetup,
        bandwidth_provider: &dyn BandwidthTicketProvider,
        netstack_args: NetstackArgs,
    ) -> PortCheckResult {
        let targets = Self::parse_port_check_targets(&setup.port_check_target);
        let mut selected_target = targets
            .first()
            .cloned()
            .unwrap_or_else(|| setup.port_check_target.clone());

        if targets.len() > 1 {
            let mut found = false;
            for candidate in &targets {
                if Self::is_target_reachable(candidate).await {
                    selected_target = candidate.clone();
                    found = true;
                    break;
                }
                warn!(
                    "Port-check target '{}' is unreachable, trying next",
                    candidate
                );
            }
            if !found {
                warn!(
                    "All port-check targets unreachable; falling back to first: '{}'",
                    selected_target
                );
            } else if selected_target != targets[0] {
                info!(
                    "Port check: selected target '{}' (first reachable from list)",
                    selected_target
                );
            }
        }

        let mut netstack_args = netstack_args;
        netstack_args.port_check_target = selected_target.clone();

        let scan =
            Self::run_port_scan_with_retries(&setup, bandwidth_provider, netstack_args, None).await;

        PortCheckResult {
            gateway: setup.exit_identity,
            can_register: scan.can_register,
            port_check_target: selected_target,
            ports: scan.port_results,
            error: if scan.can_register {
                None
            } else {
                scan.last_error
            },
        }
    }

    /// Create a probe with pre-queried gateway nodes
    pub fn new(
        entry_node: TestedNodeDetails,
        exit_node: Option<TestedNodeDetails>,
        network: NymNetworkDetails,
        config: ProbeConfig,
    ) -> Self {
        Self {
            entry_node,
            exit_node,
            network,
            config,
            topology: None,
        }
    }

    pub async fn new_for_agent(
        entry_gateway: nym_sdk::mixnet::ed25519::PublicKey,
        network: NymNetworkDetails,
        mut config: ProbeConfig,
    ) -> anyhow::Result<Self> {
        let api_url = network
            .endpoints
            .first()
            .and_then(|ep| ep.api_url())
            .ok_or(anyhow::anyhow!("missing api url"))?;

        let directory = NymApiDirectory::new(api_url).await?;
        let entry_details = directory
            .entry_gateway(&entry_gateway)?
            .to_testable_node()?;

        // Agents run everything
        config.test_mode = config::TestMode::All;

        Ok(Self {
            entry_node: entry_details,
            exit_node: None,
            network,
            config,
            topology: None,
        })
    }

    #[allow(clippy::result_large_err)]
    pub async fn probe_run_agent(
        mut self,
        credential_args: CredentialArgs,
    ) -> anyhow::Result<ProbeResult> {
        let storage = Ephemeral::default();

        let mixnet_debug_config = helpers::mixnet_debug_config(
            self.config.min_gateway_mixnet_performance,
            self.config.ignore_egress_epoch_role,
        );

        // If we need to run at least one mixnet client, prefetch topology
        if self.config.test_mode.needs_mixnet() || self.config.test_mode.socks5_tests() {
            self.topology = helpers::fetch_topology(&self.network, &mixnet_debug_config)
            .await
            .inspect_err(|e| warn!("Failed to fetch topology for that run, mixnet clients will have to handle themselves : {e}")).ok();
        }

        // Connect to the mixnet via the entry gateway
        let mut mixnet_client_builder = MixnetClientBuilder::new_with_storage(storage.clone())
            .request_gateway(self.entry_node.identity.to_string())
            .network_details(self.network.clone())
            .debug_config(mixnet_debug_config)
            .with_forget_me(ForgetMe::new_all())
            .credentials_mode(true);

        if let Some(topology) = &self.topology {
            mixnet_client_builder = mixnet_client_builder.custom_topology_provider(Box::new(
                HardcodedTopologyProvider::new(topology.clone()),
            ));
        }

        let disconnected_mixnet_client = mixnet_client_builder.build()?;

        // Import credential
        credential_args
            .import_credential(&disconnected_mixnet_client)
            .await?;

        let bandwidth_provider =
            build_bandwidth_controller(&self.network, storage.credential_store().clone(), false)?;

        // Mixnet client start
        let mixnet_client = if self.config.test_mode.needs_mixnet() {
            let connect = disconnected_mixnet_client.connect_to_mixnet();
            Some(match self.config.mixnet_connect_timeout_sec {
                Some(secs) => tokio::time::timeout(Duration::from_secs(secs), connect)
                    .await
                    .unwrap_or_else(|_| {
                        Err(std::io::Error::new(
                            std::io::ErrorKind::TimedOut,
                            format!("mixnet connect timed out after {secs}s"),
                        )
                        .into())
                    }),
                None => connect.await,
            })
        } else {
            // Make sure keys are generated, in case we don't start the mixnet client
            let key_store = storage.key_store();
            let mut rng = nym_crypto::rng::os_rng();
            if key_store.load_keys().await.is_err() {
                tracing::log::debug!("Generating new client keys");
                nym_client_core::init::generate_new_client_keys(&mut rng, key_store).await?;
            }
            None
        };

        self.do_probe_test(mixnet_client, bandwidth_provider).await
    }

    /// Run a probe on unannounced gateway(s) some tests will not be available
    pub async fn probe_run_locally(
        self,
        config_dir: &PathBuf,
        credential: CredentialMode,
    ) -> anyhow::Result<ProbeResult> {
        let storage_paths = StoragePaths::new_from_dir(config_dir)?;
        let storage = storage_paths
            .initialise_default_persistent_storage()
            .await?;

        // We cannot run mixnet tests on unannounced gateway, but we still need one to import credential if not using mock ecash
        let disconnected_mixnet_client = MixnetClientBuilder::new_with_storage(storage.clone())
            .credentials_mode(!credential.use_mock_ecash)
            .build()?;

        // Acquire credential if needed
        credential
            .acquire(&disconnected_mixnet_client, &storage)
            .await?;

        let bandwidth_provider = build_bandwidth_controller(
            &self.network,
            storage.credential_store().clone(),
            credential.use_mock_ecash,
        )?;

        // Make sure keys are generated
        let key_store = storage.key_store();
        let mut rng = nym_crypto::rng::os_rng();
        if key_store.load_keys().await.is_err() {
            tracing::log::debug!("Generating new client keys");
            nym_client_core::init::generate_new_client_keys(&mut rng, key_store).await?;
        }

        self.do_probe_test(None, bandwidth_provider).await
    }

    pub async fn probe_run(
        mut self,
        config_dir: &PathBuf,
        credential: CredentialMode,
    ) -> anyhow::Result<ProbeResult> {
        let storage_paths = StoragePaths::new_from_dir(config_dir)?;
        let storage = storage_paths
            .initialise_default_persistent_storage()
            .await?;

        let mixnet_debug_config = helpers::mixnet_debug_config(
            self.config.min_gateway_mixnet_performance,
            self.config.ignore_egress_epoch_role,
        );

        // If we need to run at least one mixnet client, prefetch topology
        if self.config.test_mode.needs_mixnet() || self.config.test_mode.socks5_tests() {
            self.topology = helpers::fetch_topology(&self.network, &mixnet_debug_config)
            .await
            .inspect_err(|e| warn!("Failed to fetch topology for that run, mixnet clients will have to handle themselves : {e}")).ok();
        }

        // Connect to the mixnet via the entry gateway, with forget-me flag only for stats so that gateway remembers client
        // and keeps its bandwidth between probe runs
        let mut mixnet_client_builder = MixnetClientBuilder::new_with_storage(storage.clone())
            .request_gateway(self.entry_node.identity.to_string())
            .network_details(self.network.clone())
            .debug_config(mixnet_debug_config)
            .with_forget_me(ForgetMe::new_stats())
            .credentials_mode(!credential.use_mock_ecash);

        if let Some(topology) = &self.topology {
            mixnet_client_builder = mixnet_client_builder.custom_topology_provider(Box::new(
                HardcodedTopologyProvider::new(topology.clone()),
            ));
        }

        let disconnected_mixnet_client = mixnet_client_builder.build()?;
        disconnected_mixnet_client.setup_client_keys().await?;

        // Acquire credential if needed
        credential
            .acquire(&disconnected_mixnet_client, &storage)
            .await?;

        // Decoupled storage from mixnet one. The mixnet client is shut down in the middle of the run
        // and registration needs it after that
        let credential_store = nym_credential_storage::persistent_storage::PersistentStorage::new(
            &storage_paths.credential_database_path,
            None,
        )
        .await?;
        let bandwidth_provider =
            build_bandwidth_controller(&self.network, credential_store, credential.use_mock_ecash)?;

        // Mixnet client start
        let mixnet_client = if self.config.test_mode.needs_mixnet() {
            Some(disconnected_mixnet_client.connect_to_mixnet().await)
        } else {
            // Make sure keys are generated, in case we don't start the mixnet client
            let key_store = storage.key_store();
            let mut rng = nym_crypto::rng::os_rng();
            if key_store.load_keys().await.is_err() {
                tracing::log::debug!("Generating new client keys");
                nym_client_core::init::generate_new_client_keys(&mut rng, key_store).await?;
            }
            None
        };

        self.do_probe_test(mixnet_client, bandwidth_provider).await
    }

    pub async fn run_ports(
        entry_node: TestedNodeDetails,
        exit_node: Option<TestedNodeDetails>,
        network: NymNetworkDetails,
        config: &RunPortsConfig,
        config_dir: &PathBuf,
        credential: CredentialMode,
    ) -> anyhow::Result<PortCheckResult> {
        let exit_node = exit_node.unwrap_or(entry_node.clone());
        let setup = PortCheckSetup::new(exit_node, config)?;

        info!(
            "Port check: testing {} ports on gateway {} via {}",
            setup.ports_count, setup.exit_identity, setup.port_check_target
        );

        let storage_paths = StoragePaths::new_from_dir(config_dir)?;
        let storage = storage_paths
            .initialise_default_persistent_storage()
            .await?;

        // never connected: the registration is over LP, and this client only acquires the credential
        let disconnected_mixnet_client = MixnetClientBuilder::new_with_storage(storage.clone())
            .network_details(network.clone())
            .credentials_mode(!credential.use_mock_ecash)
            .build()?;

        // make sure identity keys exist before credential acquisition
        // (acquire_bandwidth → create_bandwidth_client needs them on disk)
        let key_store = storage.key_store();
        if key_store.load_keys().await.is_err() {
            debug!("Generating new client keys");
            let mut rng = nym_crypto::rng::os_rng();
            nym_client_core::init::generate_new_client_keys(&mut rng, key_store).await?;
        }

        credential
            .acquire(&disconnected_mixnet_client, &storage)
            .await?;

        let bandwidth_provider = build_bandwidth_controller(
            &network,
            storage.credential_store().clone(),
            credential.use_mock_ecash,
        )?;

        Ok(Self::port_check(
            setup,
            bandwidth_provider.as_ref(),
            config.netstack_args.clone(),
        )
        .await)
    }

    /// Bonded gateway port-check, run by the NS agent. Uses ephemeral storage and ticket
    /// materials provided by the NS API instead of mnemonic-based acquisition.
    pub async fn run_ports_for_agent(
        entry_gateway: nym_sdk::mixnet::ed25519::PublicKey,
        network: NymNetworkDetails,
        config: &RunPortsConfig,
        credential_args: CredentialArgs,
    ) -> anyhow::Result<PortCheckResult> {
        let api_url = network
            .endpoints
            .first()
            .and_then(|ep| ep.api_url())
            .ok_or(anyhow::anyhow!("missing api url"))?;

        let directory = NymApiDirectory::new(api_url).await?;
        let entry_node = directory
            .entry_gateway(&entry_gateway)?
            .to_testable_node()?;

        // agent always uses the entry gateway as the exit
        let setup = PortCheckSetup::new(entry_node.clone(), config)?;

        info!(
            "Port check (agent): testing {} ports on gateway {} via {}",
            setup.ports_count, setup.exit_identity, setup.port_check_target
        );

        let storage = Ephemeral::default();

        // never connected: the registration is over LP, and this client only imports the credential
        let disconnected_mixnet_client = MixnetClientBuilder::new_with_storage(storage.clone())
            .network_details(network.clone())
            .credentials_mode(true)
            .build()?;

        credential_args
            .import_credential(&disconnected_mixnet_client)
            .await?;

        let bandwidth_provider =
            build_bandwidth_controller(&network, storage.credential_store().clone(), false)?;

        Ok(Self::port_check(
            setup,
            bandwidth_provider.as_ref(),
            config.netstack_args.clone(),
        )
        .await)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn do_probe_test(
        self,
        mixnet_client: Option<nym_sdk::Result<MixnetClient>>,
        bandwith_provider: Box<dyn BandwidthTicketProvider>,
    ) -> anyhow::Result<ProbeResult> {
        // Setup exit node
        let entry_under_test = self.exit_node.is_none();
        let exit_node = self.exit_node.unwrap_or(self.entry_node.clone());

        let mut probe_result = ProbeResult {
            node: self.entry_node.identity.to_string(),
            used_entry: exit_node.identity.to_string(),
            outcome: ProbeOutcome {
                as_entry: Entry::NotTested,
                as_exit: None,
                wg: None,
                lp: None,
                socks5: None,
                bridges: None,
            },
        };

        let mixnet_client = match mixnet_client {
            Some(Ok(mixnet_client)) => {
                // We can connect, we don't know about routing yet, but having `false` if we don't test it is weird
                probe_result.outcome.as_entry = Entry::success();
                info!(
                    "Successfully connected to entry gateway: {}",
                    self.entry_node.identity
                );
                info!("Our nym address: {}", *mixnet_client.nym_address());
                Some(mixnet_client)
            }
            Some(Err(err)) => {
                error!("Failed to connect to mixnet: {err}");
                probe_result.outcome.as_entry = if entry_under_test {
                    Entry::fail_to_connect()
                } else {
                    Entry::EntryFailure
                };
                None
            }
            None => {
                // At the moment, this is no-op. But if the initialization changes, we will have the correct value
                probe_result.outcome.as_entry = Entry::NotTested;
                None
            }
        };

        // Mixnet ping tests
        // Since no other tests needs the mixnet client, ownership is given away and `do_ping` disconnects the mixnet client
        if self.config.test_mode.mixnet_tests() {
            match mixnet_client {
                Some(client) => {
                    let nym_address = *client.nym_address();
                    let outcome = do_ping(
                        client,
                        nym_address,
                        exit_node.exit_router_address,
                        entry_under_test,
                    )
                    .await;
                    match outcome {
                        Ok(outcome) => {
                            probe_result.outcome = outcome;
                        }
                        Err(e) => {
                            error!("Mixnet ping tests ended with an error : {e}");
                        }
                    }
                }
                None => {
                    error!("Mixnet tests cannot be run without a mixnet client");
                    probe_result.outcome.as_entry = if entry_under_test {
                        Entry::fail_to_connect()
                    } else {
                        Entry::EntryFailure
                    };
                }
            }
        }

        // Direct WG may target the exit; bridges always front the entry.
        // Register each peer we need. When entry == exit, one registration
        // covers both.
        let needs_wg = self.config.test_mode.wireguard_tests();
        let needs_bridge = self.config.test_mode.bridge_tests();
        let mut bridge_tunnel = None;
        let mut bridge_reg_error = None;

        if needs_wg {
            // A node without LP data leaves `wg` unset (`None`), rather than all-false defaults.
            if exit_node.lp_data.is_none() {
                warn!("Not enough information to run WireGuard via LP registration tests");
            } else {
                let registration = register_wg_peer(
                    &exit_node,
                    if entry_under_test {
                        TicketType::V1WireguardEntry
                    } else {
                        TicketType::V1WireguardExit
                    },
                    bandwith_provider.as_ref(),
                )
                .await;

                // with the exit being the entry, this is the registration the LP test would make
                if entry_under_test
                    && self.config.test_mode.lp_tests()
                    && let Ok(registration) = &registration
                {
                    probe_result.outcome.lp = Some(registration.outcome.clone());
                }

                match registration.and_then(LpWgRegistration::into_tunnel) {
                    Ok(tunnel) => {
                        let outcome = wg_tunnel_probe(
                            tunnel.clone(),
                            self.config.amnezia_args.clone(),
                            self.config.netstack_args.clone(),
                            false,
                        )
                        .await
                        .unwrap_or_default();
                        probe_result.outcome.wg = Some(outcome);
                        if entry_under_test {
                            bridge_tunnel = Some(tunnel);
                        }
                    }
                    Err(err) => {
                        error!("WireGuard registration failed: {err}");
                        probe_result.outcome.wg = Some(Default::default());
                    }
                }
            }
        }

        if needs_bridge && bridge_tunnel.is_none() {
            match register_wg_peer(
                &self.entry_node,
                TicketType::V1WireguardEntry,
                bandwith_provider.as_ref(),
            )
            .await
            .and_then(LpWgRegistration::into_tunnel)
            {
                Ok(tunnel) => bridge_tunnel = Some(tunnel),
                Err(err) => {
                    error!("WireGuard registration for bridge probe failed: {err}");
                    bridge_reg_error = Some(err.to_string());
                }
            }
        }

        // Mixnet ping replaces `probe_result.outcome`; LP below moves `lp_data`.
        // Dials still run without a peer; the forward path needs a registered WG peer.
        if needs_bridge {
            let peer = match (bridge_tunnel.as_ref(), bridge_reg_error) {
                (Some(tunnel), _) => BridgePeer::Registered(tunnel),
                (None, Some(reason)) => BridgePeer::Unavailable { reason },
                (None, None) => BridgePeer::Unavailable {
                    reason: "no wg registration for bridge forward path".into(),
                },
            };
            let awg_args = self.config.amnezia_args.as_deref().unwrap_or("");
            if let Some(outcome) =
                bridge_probe(&self.entry_node, peer, &self.config.netstack_args, awg_args).await
            {
                probe_result.outcome.bridges = Some(outcome);
            }
        }

        // Test LP registration if node has LP address, unless the WireGuard phase already did
        if self.config.test_mode.lp_tests() && probe_result.outcome.lp.is_none() {
            if let Some(lp_data) = self.entry_node.lp_data {
                info!("Node has LP data, testing LP registration...");

                let outcome = lp_register_wg_peer(
                    self.entry_node.identity,
                    lp_data,
                    TicketType::V1WireguardEntry,
                    bandwith_provider.as_ref(),
                )
                .await
                .map(|registration| registration.outcome)
                .unwrap_or_default();

                probe_result.outcome.lp = Some(outcome);
            } else {
                warn!("LP test was requested, but node did not have LP data");

                probe_result.outcome.lp = Some(LpProbeResults {
                    can_connect: false,
                    can_handshake: false,
                    can_register: false,
                    error: Some("no LP data".into()),
                })
            };
        }

        // Test socks5 connectivity
        if self.config.test_mode.socks5_tests() {
            // test failure doesn't stop further tests
            if let Some(network_requester) = exit_node.network_requester_address {
                match do_socks5_connectivity_test(
                    &network_requester,
                    self.entry_node.identity,
                    self.network.clone(),
                    self.config.socks5_args,
                )
                .await
                {
                    Ok(results) => probe_result.outcome.socks5 = Some(results),
                    Err(e) => {
                        error!("SOCKS5 test failed: {}", e);
                    }
                }
            } else {
                warn!("No NR available, skipping SOCKS5 tests");
            }
        }

        Ok(probe_result)
    }

    pub fn config(&self) -> &ProbeConfig {
        &self.config
    }
}

/// LP registration of a WireGuard peer with `node`. Bridges always want the entry;
/// direct WG may want the exit — callers pick the peer and ticket type.
async fn register_wg_peer(
    node: &TestedNodeDetails,
    ticket_type: TicketType,
    bandwidth_provider: &dyn BandwidthTicketProvider,
) -> anyhow::Result<LpWgRegistration> {
    let Some(lp_data) = node.lp_data.clone() else {
        anyhow::bail!("node has no LP data");
    };

    info!("Registering WireGuard peer via LP on {}", node.identity);
    lp_register_wg_peer(node.identity, lp_data, ticket_type, bandwidth_provider).await
}
