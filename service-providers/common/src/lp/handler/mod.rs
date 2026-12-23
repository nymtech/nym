// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! What drives a provider's pipeline pair: the two directions between it and its node.
//!
//! The counterpart of the client's `LpDataHandler`, and built the same way - a setup that is
//! constructed and then consumed by [`start_tasks`](SpLpDataSetup::start_tasks), owning one
//! direction per file. The difference is that the two directions here run independently rather than
//! off a shared tick: only [`outbound`] has anything to schedule. See each for why.

use nym_client_core::client::lp::reply_surbs::controller::ReplySurbController;
use nym_sphinx::receiver::ReconstructedMessage;
use nym_task::ShutdownTracker;
use rand::{CryptoRng, Rng};
use tracing::info;

use crate::embedded::{ProviderInputReceiver, ProviderOutputSender};
use crate::lp::constants::PROVIDER_CHANNEL_BUFFER;
use crate::lp::handler::inbound::SpInbound;
use crate::lp::handler::outbound::{ServiceProviderReply, SpOutbound};
use crate::lp::SpPipelines;

pub mod inbound;
pub mod outbound;
pub mod pipeline;

/// The provider's side of the link between it and its pipelines: plaintext in, replies out.
///
/// The seam the whole pair exists to serve, and the level above the node's channels - what crosses
/// here is what the pipelines have already peeled. What a provider does with plaintext is its own, and is the same code whichever transport
/// delivered it: which one did is something its loop knows from the arm it read and tags the
/// request with, rather than anything carried across here.
///
/// The pipelines' side of this link has no name because nothing hands it out - it stays inside
/// [`SpLpDataSetup`].
pub struct ProviderLink {
    /// What arrived for the provider, the way the mixnet client delivers it: plaintext, and the tag
    /// to reply to.
    pub inbound: tokio::sync::mpsc::Receiver<ReconstructedMessage>,
    pub outbound: tokio::sync::mpsc::Sender<ServiceProviderReply>,
}

/// Everything a hosted provider needs to speak LP, built and not yet running.
pub struct SpLpDataSetup<R> {
    inbound: SpInbound,
    outbound: SpOutbound<R>,

    /// The handle the reply SURB controller's upkeep runs on, off the outbound tick.
    reply_surb_controller: ReplySurbController,
}

impl<R> SpLpDataSetup<R>
where
    R: CryptoRng + Rng + Send + 'static,
{
    /// Wire a provider's pipelines to the ends of the channels its node gave it.
    ///
    /// Hands back the seam the provider itself talks to, since nothing else can hold it - and
    /// something must, or the channels close and both directions stop.
    pub fn new(
        pipelines: SpPipelines<R>,
        from_node: ProviderInputReceiver,
        to_node: ProviderOutputSender,
        inbound_workers: usize,
    ) -> (Self, ProviderLink) {
        let (to_provider, provider_inbound) = tokio::sync::mpsc::channel(PROVIDER_CHANNEL_BUFFER);
        let (provider_outbound, from_provider) =
            tokio::sync::mpsc::channel(PROVIDER_CHANNEL_BUFFER);

        let setup = SpLpDataSetup {
            inbound: SpInbound::new(pipelines.inbound, from_node, to_provider, inbound_workers),
            outbound: SpOutbound::new(pipelines.outbound, from_provider, to_node),
            reply_surb_controller: pipelines.reply_surb_controller,
        };

        let provider = ProviderLink {
            inbound: provider_inbound,
            outbound: provider_outbound,
        };

        (setup, provider)
    }

    /// Run both directions until the channels to the node close.
    ///
    /// Blocking threads rather than async tasks: every stage in both pipelines is synchronous and
    /// CPU-bound - sphinx wrapping on the way out, peeling on the way in - so neither belongs on
    /// the runtime's cooperative threads. Inbound spawns one per worker; outbound is a single
    /// scheduler and stays one.
    pub fn start_tasks(self, shutdown_tracker: &ShutdownTracker, provider: &str) {
        self.inbound.start(shutdown_tracker);

        let outbound = self.outbound;
        let shutdown = shutdown_tracker.clone_shutdown_token();
        shutdown_tracker.spawn_blocking(move || outbound.run(shutdown));

        // the store follows the epoch the node's view shows, so it files the batches built in it
        // and drops the piles past their time, on an interval far coarser than the outbound tick
        shutdown_tracker.try_spawn_named_with_shutdown(
            self.reply_surb_controller.run_upkeep(),
            "LP::SpReplySurbUpkeep",
        );

        info!("started the LP data plane for the {provider}");
    }
}
