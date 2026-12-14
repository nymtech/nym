// Copyright 2025 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]
#![cfg_attr(not(target_os = "linux"), allow(unused_imports))]

use std::path::Path;

use futures::channel::oneshot;
use nym_client_core::{HardcodedTopologyProvider, TopologyProvider};
use nym_sdk::GatewayTransceiver;
use nym_sdk::mixnet::Recipient;
use nym_service_providers_common::embedded::{EmbeddedLp, EmbeddedSetup};
use nym_service_providers_common::lp::handler::ProviderLink;
use nym_service_providers_common::lp::start_lp_data_plane;
use nym_task::ShutdownTracker;

use crate::{config::Config, error::IpPacketRouterError, request_filter::RequestFilter};

pub struct OnStartData {
    // to add more fields as required
    pub address: Recipient,

    pub request_filter: RequestFilter,
}

impl OnStartData {
    pub fn new(address: Recipient, request_filter: RequestFilter) -> Self {
        Self {
            address,
            request_filter,
        }
    }
}

pub struct IpPacketRouter {
    #[allow(unused)]
    config: Config,

    wait_for_gateway: bool,
    wait_for_topology: bool,
    custom_topology_provider: Option<Box<dyn TopologyProvider + Send + Sync>>,

    shutdown: ShutdownTracker,
    on_start: Option<oneshot::Sender<OnStartData>>,
}

impl IpPacketRouter {
    pub fn new(config: Config, shutdown: ShutdownTracker) -> Self {
        Self {
            config,
            wait_for_gateway: false,
            wait_for_topology: false,
            custom_topology_provider: None,
            shutdown,
            on_start: None,
        }
    }

    #[must_use]
    #[allow(unused)]
    pub fn with_wait_for_gateway(mut self, wait_for_gateway: bool) -> Self {
        self.wait_for_gateway = wait_for_gateway;
        self
    }

    #[must_use]
    #[allow(unused)]
    pub fn with_wait_for_initial_topology(mut self, wait_for_initial_topology: bool) -> Self {
        self.wait_for_topology = wait_for_initial_topology;
        self
    }

    #[must_use]
    pub fn with_minimum_gateway_performance(mut self, minimum_gateway_performance: u8) -> Self {
        self.config.base.debug.topology.minimum_gateway_performance = minimum_gateway_performance;
        self
    }

    #[must_use]
    #[allow(unused)]
    pub fn with_on_start(mut self, on_start: oneshot::Sender<OnStartData>) -> Self {
        self.on_start = Some(on_start);
        self
    }

    #[must_use]
    #[allow(unused)]
    pub fn with_custom_topology_provider(
        mut self,
        topology_provider: Box<dyn TopologyProvider + Send + Sync>,
    ) -> Self {
        self.custom_topology_provider = Some(topology_provider);
        self
    }

    pub fn with_stored_topology<P: AsRef<Path>>(
        mut self,
        file: P,
    ) -> Result<Self, IpPacketRouterError> {
        self.custom_topology_provider =
            Some(Box::new(HardcodedTopologyProvider::new_from_file(file)?));
        Ok(self)
    }

    #[cfg(not(target_os = "linux"))]
    pub async fn run_standalone(self) -> Result<(), IpPacketRouterError> {
        Self::unsupported()
    }

    #[cfg(not(target_os = "linux"))]
    pub async fn run_embedded(self, _setup: EmbeddedSetup) -> Result<(), IpPacketRouterError> {
        Self::unsupported()
    }

    #[cfg(not(target_os = "linux"))]
    fn unsupported() -> Result<(), IpPacketRouterError> {
        // for debugging purposes, don't crash in debug builds on non-linux platforms
        if cfg!(debug_assertions) {
            log::error!("ip packet router service provider is not yet supported on this platform");
            Ok(())
        } else {
            todo!("service provider is not yet supported on this platform")
        }
    }

    /// Run on its own, reaching a gateway elsewhere through its mixnet client.
    #[cfg(target_os = "linux")]
    pub async fn run_standalone(mut self) -> Result<(), IpPacketRouterError> {
        let client = self.connect_mixnet_client(None).await?;

        self.start(client, None).await
    }

    /// Run inside the nym-node that handed over `setup`.
    #[cfg(target_os = "linux")]
    pub async fn run_embedded(mut self, setup: EmbeddedSetup) -> Result<(), IpPacketRouterError> {
        let lp = self.connect_lp(setup.lp)?;
        let client = self.connect_mixnet_client(Some(setup.legacy)).await?;

        self.start(client, Some(lp)).await
    }

    #[cfg(target_os = "linux")]
    fn connect_lp(&self, lp: EmbeddedLp) -> Result<ProviderLink, IpPacketRouterError> {
        Ok(start_lp_data_plane(
            lp,
            &self.config.storage_paths.common_paths,
            self.config.base.debug,
            &self.shutdown,
            "ip packet router",
        )
        .inspect_err(|err| {
            log::error!(
                "ip packet router: could not read the keys its LP pipelines peel with: {err}"
            )
        })?)
    }

    #[cfg(target_os = "linux")]
    async fn connect_mixnet_client(
        &mut self,
        transceiver: Option<Box<dyn GatewayTransceiver + Send + Sync>>,
    ) -> Result<nym_sdk::mixnet::MixnetClient, IpPacketRouterError> {
        crate::mixnet_client::create_mixnet_client(
            &self.config.base,
            self.shutdown.clone(),
            transceiver,
            self.custom_topology_provider.take(),
            self.wait_for_gateway,
            self.wait_for_topology,
            &self.config.storage_paths.common_paths,
        )
        .await
    }

    /// Everything after the paths are up, the same whichever of them there are.
    #[cfg(target_os = "linux")]
    async fn start(
        self,
        mixnet_client: nym_sdk::mixnet::MixnetClient,
        lp: Option<ProviderLink>,
    ) -> Result<(), IpPacketRouterError> {
        let self_address = *mixnet_client.nym_address();

        use crate::{
            clients::ConnectedClients, mixnet_listener::MixnetListener,
            request_filter::RequestFilter, tun_listener::TunListener,
        };

        // Create the TUN device that we interact with the rest of the world with
        let config = nym_tun::tun_device::TunDeviceConfig {
            base_name: nym_network_defaults::constants::mixnet_vpn::NYM_TUN_BASE_NAME.to_string(),
            ipv4: nym_network_defaults::constants::mixnet_vpn::NYM_TUN_DEVICE_ADDRESS_V4,
            netmaskv4: nym_network_defaults::constants::mixnet_vpn::NYM_TUN_DEVICE_NETMASK_V4,
            ipv6: nym_network_defaults::constants::mixnet_vpn::NYM_TUN_DEVICE_ADDRESS_V6,
            netmaskv6: nym_network_defaults::constants::mixnet_vpn::NYM_TUN_DEVICE_NETMASK_V6
                .to_string(),
        };
        let (tun_reader, tun_writer) =
            tokio::io::split(nym_tun::tun_device::TunDevice::new_device_only(config)?);

        // Channel used by the IpPacketRouter to signal connected and disconnected clients to the
        // TunListener
        let (connected_clients, connected_clients_rx) = ConnectedClients::new();

        let tun_listener = TunListener {
            tun_reader,
            shutdown_token: self.shutdown.clone_shutdown_token(),
            connected_clients: connected_clients_rx,
        };
        tun_listener.start();

        let request_filter = RequestFilter::new(&self.config).await?;
        request_filter.start_update_tasks().await;

        let mixnet_listener = MixnetListener {
            _config: self.config,
            request_filter: request_filter.clone(),
            tun_writer,
            mixnet_client,
            shutdown_token: self.shutdown.clone_shutdown_token(),
            connected_clients,
            lp_channels: lp,
        };

        log::info!("The address of this client is: {self_address}");
        log::info!("All systems go. Press CTRL-C to stop the server.");

        if let Some(on_start) = self.on_start
            && on_start
                .send(OnStartData::new(self_address, request_filter))
                .is_err()
        {
            // the parent has dropped the channel before receiving the response
            return Err(IpPacketRouterError::DisconnectedParent);
        }

        mixnet_listener.run().await;
        Ok(())
    }
}
