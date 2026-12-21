// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use nym_sphinx::receiver::ReconstructedMessage;
use std::sync::{Arc, mpsc};
use std::time::Instant;

use crate::client::lp::constants::{PACKET_BUFFER_SIZE, REPLY_SURB_BYTE_CAP};
use crate::client::lp::data::handler::LpDataHandler;
use crate::client::lp::data::handler::inbound::ClientInbound;
use crate::client::lp::data::handler::outbound::ClientOutbound;
use crate::client::lp::data::handler::pipeline::{LpInboundPipeline, LpOutboundPipeline};
use crate::client::lp::data::input::LpOutboundMessageReceiver;
use crate::client::lp::data::listener::LpDataListener;
use crate::client::lp::data::shared::{LpGatewaySessions, SharedLpDataState};
use crate::client::lp::reply_surbs::SurbBatch;
use crate::client::lp::reply_surbs::builder::SurbBatchBuilder;
use crate::client::lp::reply_surbs::configs::ReplySurbConfigs;
use crate::client::lp::reply_surbs::controller::ReplySurbController;
use crate::client::topology_control::LpTopologyAccessor;
use crate::config::Config;
use crate::error::ClientCoreError;

use nym_crypto::asymmetric::x25519;
use nym_crypto::rng::{OsRng, os_rng};
use nym_lp::transport::LpDatagramChannel;
use nym_lp_data::clients::traits::ClientWrappingPipeline;
use nym_lp_gateway_client::LpGatewayDataClient;
use nym_sphinx::addressing::clients::Recipient;
use nym_task::ShutdownTracker;
use tokio::net::UdpSocket;
use tracing::info;

pub mod handler;
pub mod input;
mod listener;
pub mod shared;

pub struct LpDataSetup<D = UdpSocket>
where
    D: LpDatagramChannel,
{
    listener: LpDataListener<D>,

    handler: LpDataHandler,

    surb_batch_builder: SurbBatchBuilder<OsRng>,

    /// The handle the controller's upkeep runs on, off the pipeline tick.
    reply_surb_controller: ReplySurbController,

    /// Shutdown coordination
    shutdown: ShutdownTracker,
}

impl<D> LpDataSetup<D>
where
    // `'static` because the listener owning the socket is spawned as its own task
    D: LpDatagramChannel + 'static,
{
    /// Everything the LP data plane needs, from the parts a client already has.
    ///
    /// The two pipelines are built here rather than handed in, so that the one place that says how
    /// a message is wrapped is also the one that says how it is unwrapped.
    #[expect(clippy::too_many_arguments)]
    pub(crate) async fn new(
        config: &Config,
        encryption_keys: Arc<x25519::KeyPair>,
        gateway_sessions: LpGatewaySessions,
        topology_accessor: LpTopologyAccessor,
        received_tx: tokio::sync::mpsc::Sender<ReconstructedMessage>,
        outbound_input_rx: LpOutboundMessageReceiver,
        self_address: Recipient,
        shutdown: ShutdownTracker,
    ) -> Result<Self, ClientCoreError> {
        let socket =
            LpGatewayDataClient::<D>::bind(config.debug.lewes_protocol.data_socket_addr).await?;

        info!("LP data socket bound on {}", socket.local_address()?);

        // a batch fills the content of one payload frame, so the reply SURB defaults follow from
        // the room the outbound pipeline's type reports, before any pipeline is built
        let reply_surb_configs = ReplySurbConfigs::new(
            SurbBatch::max_surbs(LpOutboundPipeline::<OsRng>::payload_content_size()),
            REPLY_SURB_BYTE_CAP,
        );

        // starts in the epoch her LP view shows; with none there is nothing to build SURBs
        // against, so the client does not start. It makes the buffer of ready batches her supply
        // issues from, and returns the end the builder fills it through
        let (reply_surb_controller, ready_batch_tx) = ReplySurbController::new(
            reply_surb_configs.store,
            reply_surb_configs.supply,
            topology_accessor.clone(),
            Instant::now(),
        )?;

        // what both directions need; anything only one of them touches stays with that one
        let shared_state =
            SharedLpDataState::new(gateway_sessions.clone(), reply_surb_controller.clone());

        // the buffer is kept full on a thread of its own. The builder holds the buffer's sending
        // end and no handle to the controller, so it stops once the controller is gone: with the
        // handler's task, the inbound workers and the upkeep task, on a shutdown or with a runtime
        // dropped without one
        let surb_batch_builder = SurbBatchBuilder::new(
            os_rng(),
            config.debug,
            topology_accessor.clone(),
            gateway_sessions.clone(),
            self_address,
            reply_surb_configs.supply.batch_size,
            ready_batch_tx,
        );

        // the outbound tick runs its one itself
        let outbound_pipeline = LpOutboundPipeline::new(
            os_rng(),
            config.debug,
            topology_accessor,
            gateway_sessions,
            reply_surb_controller.clone(),
            reply_surb_configs.holding_queue,
        );
        // the inbound workers get a clone of theirs each
        let inbound_pipeline = LpInboundPipeline::new(shared_state.clone(), encryption_keys);

        let (inbound_input_tx, inbound_input_rx) = mpsc::sync_channel(PACKET_BUFFER_SIZE);
        let (outbound_output_tx, outbound_output_rx) =
            tokio::sync::mpsc::channel(PACKET_BUFFER_SIZE);

        let listener = LpDataListener::new(
            socket,
            inbound_input_tx,
            outbound_output_rx,
            shutdown.clone_shutdown_token(),
        );

        // a pool of zero would silently drop everything handed to it
        let worker_count = config.debug.lewes_protocol.worker_threads.max(1);

        let inbound = ClientInbound::new(
            inbound_pipeline,
            inbound_input_rx,
            received_tx,
            worker_count,
            &shutdown,
        );

        let outbound = ClientOutbound::new(
            outbound_pipeline,
            outbound_input_rx,
            outbound_output_tx,
            shared_state,
            self_address.gateway(),
        );

        let handler = LpDataHandler::new(inbound, outbound, &shutdown);

        Ok(LpDataSetup {
            listener,
            handler,
            surb_batch_builder,
            reply_surb_controller,
            shutdown,
        })
    }

    pub fn start_tasks(mut self) {
        // the listener owns the data socket: what arrives from gateways goes to the inbound
        // pipeline, and what the outbound pipeline finished goes out to them
        let mut listener = self.listener;
        self.shutdown
            .try_spawn_named(async move { listener.run().await }, "LP::LpDataListener");

        // the builder builds, and blocks while its buffer is full, so it holds a blocking thread
        // rather than a task
        let surb_batch_builder = self.surb_batch_builder;
        self.shutdown
            .spawn_blocking(move || surb_batch_builder.run());

        // the reply SURB controller follows the epoch on its own interval, which is far coarser
        // than the pipeline tick
        self.shutdown.try_spawn_named_with_shutdown(
            self.reply_surb_controller.run_upkeep(),
            "LP::ReplySurbUpkeep",
        );

        // the handler ticks both directions: inbound decrypts, unwraps and reassembles for the
        // client to read, outbound wraps what the client sends
        self.shutdown
            .try_spawn_named(async move { self.handler.run().await }, "LP::LpDataHandler");
    }
}
