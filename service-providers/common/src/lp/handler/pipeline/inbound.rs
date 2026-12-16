// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! A sphinx packet arriving for a provider, taken down to the bytes it was carrying.
//!
//! A provider on the LP path is the last sphinx hop, exactly as a client is, so peeling is the same
//! operation - and is the same code: [`forward_frame`] is client-core's, called rather than copied.
//!
//! The two wire stages are no-ops here for the mirror of the reason they are in
//! [`outbound`](super::outbound): the gateway hands the packet over a channel, so there is no
//! transport to strip and no frames to put back together. Message-level reassembly is a different
//! thing and very much stays - a request larger than one sphinx packet arrives as several
//! [`Fragment`](nym_sphinx::chunking::fragment::Fragment)s, each in the payload frame of its
//! packet, and [`process_forward_frame`](forward_frame::process_forward_frame) holds them until the
//! last one lands.

use std::sync::{Arc, Mutex};

use nym_client_core::client::lp::message::LpReceivedMessage;
use nym_client_core::client::lp::reply_surbs::controller::ReplySurbController;
use nym_client_core::client::lp::stages::forward_frame;
use nym_crypto::asymmetric::x25519;
use nym_lp_data::clients::traits::ClientUnwrappingPipeline;
use nym_lp_data::common::helpers::NoOpWireUnwrapper;
use nym_lp_data::TimedPayload;
use nym_sphinx::chunking::reconstruction::MessageReconstructor;
use tracing::warn;

/// Unwraps what arrives for a provider on the LP path.
///
/// `Clone` so a pool of workers can share one: what the clones share is what matters, and the
/// reassembler is behind an `Arc<Mutex<_>>` precisely so that whichever worker happens to receive
/// the last fragment of a message is the one that completes it.
#[derive(Clone)]
pub struct SpInboundPipeline {
    /// The provider's own keys - the packet's last layer is addressed to them.
    encryption_keys: Arc<x25519::KeyPair>,

    /// Half-assembled messages, shared across workers.
    reconstructor: Arc<Mutex<MessageReconstructor>>,

    /// Where an arriving batch of reply SURBs is filed, shared with the outbound side that takes
    /// them.
    reply_surb_controller: ReplySurbController,
}

impl SpInboundPipeline {
    pub fn new(
        encryption_keys: Arc<x25519::KeyPair>,
        reply_surb_controller: ReplySurbController,
    ) -> Self {
        SpInboundPipeline {
            encryption_keys,
            reconstructor: Arc::new(Mutex::new(MessageReconstructor::new())),
            reply_surb_controller,
        }
    }
}

/// No transport to strip and no frames to reassemble: the gateway handed the packet over a channel.
impl NoOpWireUnwrapper for SpInboundPipeline {}

impl ClientUnwrappingPipeline<Vec<u8>, ()> for SpInboundPipeline {
    type Output = LpReceivedMessage;

    /// A completed request with the sender tag it carried, or `None` while one is still missing
    /// fragments or when a batch of reply SURBs was filed.
    ///
    /// What comes out here goes straight to the provider, with none of the
    /// client's delivery machinery in between.
    // TODO : add cover traffic and reliability handling
    fn process_unwrapped(&mut self, payload: TimedPayload, _: ()) -> Option<Self::Output> {
        forward_frame::recover_forward_frame(&self.encryption_keys, &payload.data)
            .and_then(|frame| {
                forward_frame::process_forward_frame(
                    &self.reconstructor,
                    &self.reply_surb_controller,
                    frame,
                    payload.timestamp,
                )
            })
            .inspect_err(|err| warn!("LP provider inbound: dropping a packet: {err}"))
            .ok()
            .flatten()
    }
}
