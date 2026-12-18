// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! Replies from the provider, frames to the node.
//!
//! Everything the provider's outbound direction owns. Its counterpart is [`inbound`](super::inbound).
//!
//! # Why this one ticks
//!
//! A reply that finds no reply SURB for its sender tag waits in the pipeline, and leaves on a later
//! tick once a batch has arrived. The reliability and obfuscation stages, once they are more than
//! the no-ops they are today, produce packets on a *schedule* too: a retransmission is due when its
//! timer says so, and cover traffic is due whether or not anything was sent. So the pipeline is
//! ticked even when nothing is waiting, which is what gives those stages the chance to emit, and
//! what comes out waits in a release buffer until its time rather than going at once.

use std::net::{Ipv4Addr, SocketAddr};
use std::time::Instant;

use nym_client_core::client::lp::message::LpMessage;
use nym_client_core::client::lp::reply_surbs::controller::ReplySurbController;
use nym_client_core::client::lp::stages::payload_framing::{LpDestination, LpOutboundOptions};
use nym_lp_data::clients::traits::ClientWrappingPipeline;
use nym_lp_data::packet::LpFrame;
use nym_lp_data::{AddressedTimedData, PipelineInput};
use nym_sphinx::anonymous_replies::requests::AnonymousSenderTag;
use nym_task::ShutdownToken;
use rand::{CryptoRng, Rng};
use tracing::{debug, warn};

use crate::embedded::ProviderOutputSender;
use crate::lp::constants::{PIPELINE_TICKING_DURATION, PROVIDER_CHANNEL_BUFFER};
use crate::lp::handler::pipeline::SpOutboundPipeline;

/// Stands in for the destination the pipeline traits insist every payload carries.
///
/// A provider has exactly one place to send: the node it runs in, over a channel. The hop its packet
/// is *forwarded* to is named inside the frame, by node id, so no address is needed on the way down
/// and nothing ever reads this one.
const PLACEHOLDER_DESTINATION: SocketAddr =
    SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0);

/// What a provider hands over to be sent.
///
/// No transport flag: something that reaches here has already been routed to LP, by the path the
/// request it answers came in on.
pub struct ServiceProviderReply {
    pub data: Vec<u8>,

    /// The sender tag the request carried, answered through the reply SURBs held for it.
    pub to: AnonymousSenderTag,
}

pub(crate) struct SpOutbound<R> {
    /// Where a message is chunked, sphinx-wrapped and framed, and where a reply's packet waits for
    /// a SURB.
    pipeline: SpOutboundPipeline<R>,

    /// The controller both pipelines share, which this side makes its one call per tick.
    reply_surb_controller: ReplySurbController,

    /// What the provider wants sent.
    from_provider: tokio::sync::mpsc::Receiver<ServiceProviderReply>,

    /// Where finished frames go, for the node to forward.
    to_node: ProviderOutputSender,

    /// Frames waiting for their release time.
    ///
    /// Empty as long as reliability and obfuscation are no-ops, since nothing else stamps a frame
    /// for later. It is here because they will not always be, and a direction whose output could
    /// only be sent immediately would have nowhere to put a retransmission or a cover packet.
    release_buffer: Vec<AddressedTimedData<LpFrame>>,
}

impl<R> SpOutbound<R>
where
    R: CryptoRng + Rng,
{
    pub(crate) fn new(
        pipeline: SpOutboundPipeline<R>,
        reply_surb_controller: ReplySurbController,
        from_provider: tokio::sync::mpsc::Receiver<ServiceProviderReply>,
        to_node: ProviderOutputSender,
    ) -> Self {
        SpOutbound {
            pipeline,
            reply_surb_controller,
            from_provider,
            to_node,
            release_buffer: Vec::new(),
        }
    }

    pub(crate) fn run(mut self, shutdown: ShutdownToken) {
        while !shutdown.is_cancelled() {
            std::thread::sleep(PIPELINE_TICKING_DURATION);

            if !self.tick(Instant::now()) {
                break;
            }
        }

        debug!("LP provider outbound: stopping");
    }

    /// One turn: have the reply SURB controller follow the epoch, take what is waiting, wrap it,
    /// release what is due.
    ///
    /// Returns whether to keep going: not once the provider has gone, since nothing more will come
    /// to wrap.
    pub(crate) fn tick(&mut self, now: Instant) -> bool {
        // 1. the reply SURB controller's one call per tick: the store follows the epoch the node's
        // view shows, so it files the batches built in it and drops the piles past their time. A
        // provider's supply orders no batches, so the orders the call returns are always none
        self.reply_surb_controller.tick(now);

        // 2. take everything the provider has queued before wrapping any
        let inputs = self.waiting_inputs();

        // 3. wrap each, or run the pipeline once with none: it is how a reply held for a SURB is
        // released, and how the reliability and obfuscation stages get to emit on their own
        // schedule rather than only in response to something the provider said
        if inputs.is_empty() {
            self.wrap(None, now);
        }
        for input in inputs {
            self.wrap(Some(input), now);
        }

        // 4. hand over the frames whose time has come
        if !self.release_due(now) {
            return false;
        }

        // 5. stop once the provider has gone and everything it sent has been taken
        if self.provider_gone() {
            debug!("LP provider outbound: the provider has gone");
            return false;
        }

        true
    }

    /// What the provider has queued, ready for the pipeline.
    ///
    /// Everything waiting, not one reply per tick - which would cap this direction at a reply a
    /// millisecond. Capped at the channel's depth all the same, so a full channel empties in one
    /// tick but a provider that keeps refilling it cannot hold up the releases after it.
    fn waiting_inputs(&mut self) -> Vec<PipelineInput<LpOutboundOptions>> {
        std::iter::from_fn(|| self.from_provider.try_recv().ok())
            .take(PROVIDER_CHANNEL_BUFFER)
            // a reply is plain data: whoever reads it knows whose it is by the SURB it came through
            .map(|reply| {
                PipelineInput::new(
                    LpMessage::Plain(reply.data).into_bytes(),
                    LpOutboundOptions {
                        destination: LpDestination::SenderTag(reply.to),
                    },
                    PLACEHOLDER_DESTINATION,
                )
            })
            .collect()
    }

    /// Whether the provider has dropped its side and everything it sent has been taken.
    fn provider_gone(&self) -> bool {
        self.from_provider.is_closed() && self.from_provider.is_empty()
    }

    /// Run one input, or none, through the pipeline, keeping what comes out for release.
    fn wrap(&mut self, input: Option<PipelineInput<LpOutboundOptions>>, now: Instant) {
        match self.pipeline.process(input, now) {
            Ok(frames) => self.release_buffer.extend(frames),
            Err(err) => warn!("LP provider outbound: could not wrap a message: {err}"),
        }
    }

    /// Hand over the frames whose time has come, keeping the rest.
    fn release_due(&mut self, now: Instant) -> bool {
        if self.release_buffer.is_empty() {
            return true;
        }

        for frame in self
            .release_buffer
            .extract_if(.., |frame| frame.data.timestamp <= now)
        {
            match self.to_node.try_send(frame.data.data) {
                Ok(()) => {}
                // TODO: no backpressure on this path. A provider that bursts (an NR proxy reading a
                // fast socket) overruns this channel, then the node's workers and its egress, and
                // everything past that is dropped. Legacy avoids this with lane queue lengths. Here
                // be dragons until LP clients exist to tune against. A dropped reply has already
                // spent its SURB, so its message never completes; nothing short of backpressure or
                // reliability, neither of which LP has yet, can prevent that
                Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {
                    warn!("LP provider outbound: the node is not keeping up, dropping a frame")
                }
                Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {
                    debug!("LP provider outbound: the node closed the channel");
                    return false;
                }
            }
        }

        true
    }
}
