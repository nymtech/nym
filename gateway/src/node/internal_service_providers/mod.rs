// Copyright 2024 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

use crate::node::client_handling::embedded_clients::{LocalEmbeddedClientHandle, MessageRouter};
use crate::node::client_handling::websocket::message_receiver::{
    MixMessageReceiver, MixMessageSender,
};

use crate::GatewayError;
use async_trait::async_trait;
use futures::channel::{mpsc, oneshot};
use nym_client_core::client::topology_control::LpTopologyAccessor;
use nym_crypto::asymmetric::ed25519;
use nym_ip_packet_router::error::IpPacketRouterError;
use nym_ip_packet_router::IpPacketRouter;
use nym_mixnet_client::forwarder::MixForwardingSender;
use nym_network_requester::error::NetworkRequesterError;
use nym_network_requester::NRServiceProviderBuilder;
use nym_sdk::mixnet::Recipient;
use nym_sdk::{GatewayTransceiver, LocalGateway, PacketRouter};
use nym_service_providers_common::embedded::{
    provider_input_channel, EmbeddedLp, EmbeddedSetup, ProviderInputSender, ProviderOutputSender,
};
use nym_task::ShutdownTracker;
use std::fmt::Display;
use std::marker::PhantomData;
use tracing::error;

pub trait LocalRecipient {
    fn address(&self) -> Recipient;
}

impl LocalRecipient for nym_network_requester::core::OnStartData {
    fn address(&self) -> Recipient {
        self.address
    }
}

impl LocalRecipient for nym_ip_packet_router::OnStartData {
    fn address(&self) -> Recipient {
        self.address
    }
}

#[async_trait]
pub trait RunnableServiceProvider {
    const NAME: &'static str;

    type OnStartData: LocalRecipient;
    type Error;
    async fn run_embedded(self, setup: EmbeddedSetup) -> Result<(), Self::Error>;
}

#[async_trait]
impl RunnableServiceProvider for NRServiceProviderBuilder {
    const NAME: &'static str = "network requester";
    type OnStartData = nym_network_requester::core::OnStartData;
    type Error = NetworkRequesterError;

    async fn run_embedded(self, setup: EmbeddedSetup) -> Result<(), Self::Error> {
        self.run_embedded(setup).await
    }
}

#[async_trait]
impl RunnableServiceProvider for IpPacketRouter {
    const NAME: &'static str = "ip router";
    type OnStartData = nym_ip_packet_router::OnStartData;
    type Error = IpPacketRouterError;

    async fn run_embedded(self, setup: EmbeddedSetup) -> Result<(), Self::Error> {
        self.run_embedded(setup).await
    }
}

pub struct ServiceProviderBeingBuilt<T: RunnableServiceProvider> {
    on_start_rx: oneshot::Receiver<T::OnStartData>,
    sp_builder: T,

    /// The provider's ends of its paths into the node.
    setup: EmbeddedSetup,

    /// The node's end of the legacy path.
    sp_message_router_builder: SpMessageRouterBuilder<T>,

    /// The node's end of the LP path: where it writes for the provider.
    lp_to_provider: ProviderInputSender,

    shutdown_tracker: ShutdownTracker,
}

pub struct StartedServiceProvider<T: RunnableServiceProvider> {
    pub on_start_data: T::OnStartData,

    /// For the legacy path: where the gateway delivers this provider's peeled plaintext.
    pub handle: LocalEmbeddedClientHandle,

    /// For the LP path: sphinx packets to the provider. What it sends back arrives on the node's
    /// shared provider output channel.
    pub lp_to_provider: ProviderInputSender,
}

impl<T> ServiceProviderBeingBuilt<T>
where
    T: RunnableServiceProvider + Send + 'static,
    T::Error: Display + Send + Sync + 'static,
{
    /// Open both paths between the node and the provider, so the two ends of each always match.
    #[expect(clippy::too_many_arguments)]
    pub(crate) fn new(
        on_start_rx: oneshot::Receiver<T::OnStartData>,
        sp_builder: T,
        node_identity: ed25519::PublicKey,
        forwarding_channel: MixForwardingSender,
        lp_topology: LpTopologyAccessor,
        lp_inbound_workers: usize,
        to_node: ProviderOutputSender,
        shutdown_tracker: ShutdownTracker,
    ) -> Self {
        let mut sp_message_router_builder =
            SpMessageRouterBuilder::new(node_identity, forwarding_channel);
        let (lp_to_provider, from_node) = provider_input_channel();

        let setup = EmbeddedSetup {
            legacy: sp_message_router_builder.gateway_transceiver(),
            lp: EmbeddedLp {
                from_node,
                to_node,
                topology: lp_topology,
                inbound_workers: lp_inbound_workers,
            },
        };

        ServiceProviderBeingBuilt {
            on_start_rx,
            sp_builder,
            setup,
            sp_message_router_builder,
            lp_to_provider,
            shutdown_tracker,
        }
    }

    pub async fn start_service_provider(
        mut self,
    ) -> Result<StartedServiceProvider<T>, GatewayError> {
        let sp_builder = self.sp_builder;
        let setup = self.setup;
        let shutdown = self.shutdown_tracker.clone_shutdown_token();
        self.shutdown_tracker.try_spawn_named(
            async move {
                // A provider that stops takes the node down with it, panics included: the node
                // would otherwise keep advertising it while dropping every packet sent its way
                let _guard = shutdown.clone().drop_guard();
                match sp_builder.run_embedded(setup).await {
                    Err(err) => error!(
                        "the {} service provider encountered an error: {err}; shutting down",
                        T::NAME
                    ),
                    Ok(()) if !shutdown.is_cancelled() => error!(
                        "the {} service provider stopped outside of shutdown; shutting down",
                        T::NAME
                    ),
                    Ok(()) => {}
                }
            },
            &format!("{}::Provider", T::NAME),
        );

        // TODO: if something is blocking during SP startup, the below will wait forever
        // we need to introduce additional timeouts here.
        let on_start_data = self
            .on_start_rx
            .await
            .map_err(|_| GatewayError::ServiceProviderStartupFailure { typ: T::NAME })?;

        // this should be instantaneous since the data is sent on this channel before the on start is called;
        // the failure should be impossible
        let Ok(Some(packet_router)) = self.sp_message_router_builder.router_receiver.try_recv()
        else {
            return Err(GatewayError::ServiceProviderStartupFailure { typ: T::NAME });
        };

        let mix_sender = self.sp_message_router_builder.mix_sender();
        self.sp_message_router_builder
            .start_message_router(packet_router, &self.shutdown_tracker);

        Ok(StartedServiceProvider {
            handle: LocalEmbeddedClientHandle::new(on_start_data.address(), mix_sender),
            lp_to_provider: self.lp_to_provider,
            on_start_data,
        })
    }
}

pub struct ExitServiceProviders {
    pub(crate) network_requester: ServiceProviderBeingBuilt<NRServiceProviderBuilder>,
    pub(crate) ip_router: ServiceProviderBeingBuilt<IpPacketRouter>,
}

impl ExitServiceProviders {
    pub async fn start_service_providers(
        self,
    ) -> Result<
        (
            StartedServiceProvider<NRServiceProviderBuilder>,
            StartedServiceProvider<IpPacketRouter>,
        ),
        GatewayError,
    > {
        let started_nr = self.network_requester.start_service_provider().await?;
        let started_ipr = self.ip_router.start_service_provider().await?;

        Ok((started_nr, started_ipr))
    }
}

pub struct SpMessageRouterBuilder<T> {
    mix_sender: Option<MixMessageSender>,
    mix_receiver: MixMessageReceiver,
    router_receiver: oneshot::Receiver<PacketRouter>,
    gateway_transceiver: Option<LocalGateway>,

    _typ: PhantomData<T>,
}

impl<T> SpMessageRouterBuilder<T> {
    pub(crate) fn new(
        node_identity: ed25519::PublicKey,
        forwarding_channel: MixForwardingSender,
    ) -> Self {
        let (mix_sender, mix_receiver) = mpsc::unbounded();
        let (router_tx, router_rx) = oneshot::channel();

        let transceiver = LocalGateway::new(node_identity, forwarding_channel, router_tx);

        SpMessageRouterBuilder {
            mix_sender: Some(mix_sender),
            mix_receiver,
            router_receiver: router_rx,
            gateway_transceiver: Some(transceiver),
            _typ: Default::default(),
        }
    }

    #[allow(clippy::expect_used)]
    fn gateway_transceiver(&mut self) -> Box<dyn GatewayTransceiver + Send + Sync> {
        Box::new(
            self.gateway_transceiver
                .take()
                .expect("attempting to use the same gateway transceiver twice"),
        )
    }

    #[allow(clippy::expect_used)]
    fn mix_sender(&mut self) -> MixMessageSender {
        self.mix_sender
            .take()
            .expect("attempting to use the same mix sender twice")
    }

    fn start_message_router(self, packet_router: PacketRouter, shutdown_tracker: &ShutdownTracker)
    where
        T: RunnableServiceProvider,
    {
        let shutdown_token = shutdown_tracker.clone_shutdown_token();
        let message_router = MessageRouter::new(self.mix_receiver, packet_router);
        shutdown_tracker.try_spawn_named(
            async move {
                message_router.run_with_shutdown(shutdown_token).await;
            },
            &format!("{}::MessageRouter", T::NAME),
        );
    }
}
