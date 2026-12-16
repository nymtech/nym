// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! Turning what a provider wants to send into frames for the gateway hosting it.
//!
//! The same seven stages every client wrapping pipeline has. A provider only ever replies, so its
//! payload framing and routing security are the client's reply path, shared rather than
//! reimplemented: payload framing takes for each chunk one of the reply SURBs its sender tag
//! supplied, and routing security builds the packet on it. What differs is the bottom two stages,
//! and only because this pipeline has no wire under it:
//!
//! - **framing** produces the frame whole. A client splits a ~2KB sphinx packet across two frames
//!   because a frame has to fit an MTU; a provider hands its frame to a gateway in the same process
//!   over a channel, so there is no MTU to fit and nothing to split. The gateway fragments on
//!   egress, because the gateway is what meets the wire.
//! - **transport** does nothing at all. Transport here means the LP session's AEAD, and there is no
//!   session: both halves are one process, so there is no one to hide the frame from.
//!
//! What comes out is exactly what a gateway holds after decrypting a real client's packet and
//! putting its fragments back together, which is why the far end needs no special case.

use std::time::Instant;

use nym_client_core::client::lp::reply_surbs::controller::ReplySurbController;
use nym_client_core::client::lp::reply_surbs::holding_queue::HoldingQueueConfig;
use nym_client_core::client::lp::stages::chunking;
use nym_client_core::client::lp::stages::payload_framing::{
    LpFramedDestination, LpFramedOptions, LpOutboundOptions, LpPayloadFramer,
};
use nym_client_core::client::lp::stages::routing_security::{self, encrypt_reply};
use nym_lp_data::clients::helpers::{NoOpObfuscation, NoOpReliability};
use nym_lp_data::clients::traits::{
    Chunking, ClientWrappingPipeline, PayloadFraming, RoutingSecurity,
};
use nym_lp_data::common::traits::{Framing, Transport, WireWrappingPipeline};
use nym_lp_data::packet::{LpFrame, FRAMES_PER_SPHINX_PACKET, MAX_FRAME_PAYLOAD_SIZE};
use nym_lp_data::{AddressedTimedData, AddressedTimedPayload, PipelinePayload};
use rand::{CryptoRng, Rng};
use tracing::warn;

use std::convert::Infallible;

/// Wraps a provider's replies on the LP path.
///
/// Synchronous throughout, like its client counterpart. The one lock taken is the reply SURB
/// store's, when a reply takes a SURB, and once a tick to release the held ones.
pub struct SpOutboundPipeline<R> {
    /// Draws the ids of the fragment sets a reply is split into.
    rng: R,

    /// Frames every packet, and holds the packets to sender tags waiting for a SURB.
    payload_framer: LpPayloadFramer,
}

impl<R> SpOutboundPipeline<R>
where
    R: CryptoRng + Rng,
{
    pub fn new(
        rng: R,
        reply_surb_controller: ReplySurbController,
        holding_queue: HoldingQueueConfig,
    ) -> Self {
        SpOutboundPipeline {
            rng,
            payload_framer: LpPayloadFramer::new(reply_surb_controller, holding_queue),
        }
    }
}

impl<R> Chunking<LpOutboundOptions> for SpOutboundPipeline<R>
where
    R: CryptoRng + Rng,
{
    fn chunked(
        &mut self,
        input: PipelinePayload<LpOutboundOptions>,
        chunk_size: usize,
        timestamp: Instant,
    ) -> Vec<PipelinePayload<LpOutboundOptions>> {
        chunking::chunked(&mut self.rng, input, chunk_size, timestamp)
    }
}

// nothing is acknowledged and nothing is covered on this path, as on the client's
impl<R> NoOpReliability for SpOutboundPipeline<R> {}
impl<R> NoOpObfuscation for SpOutboundPipeline<R> {}

/// The client's own stage: a reply takes a SURB for its sender tag, or waits for one.
impl<R> PayloadFraming<LpOutboundOptions> for SpOutboundPipeline<R> {
    type FramedOpts = LpFramedOptions;
    const OVERHEAD_SIZE: usize =
        <LpPayloadFramer as PayloadFraming<LpOutboundOptions>>::OVERHEAD_SIZE;

    fn frame_payload(
        &mut self,
        input: Option<PipelinePayload<LpOutboundOptions>>,
        timestamp: Instant,
    ) -> Vec<PipelinePayload<LpFramedOptions>> {
        self.payload_framer.frame_payload(input, timestamp)
    }
}

impl<R> RoutingSecurity<LpFramedOptions> for SpOutboundPipeline<R>
where
    R: CryptoRng + Rng,
{
    const OVERHEAD_SIZE: usize = routing_security::OVERHEAD_SIZE;

    /// The same as a client's, which together with the frame budget is what makes the chunking
    /// identical - see the note on [`PACKET_SIZE`].
    ///
    /// [`PACKET_SIZE`]: WireWrappingPipeline::PACKET_SIZE
    const NB_FRAMES: usize = FRAMES_PER_SPHINX_PACKET;

    /// Wrap one payload in a reply packet built from the reply SURB taken for it, and frame it for
    /// the gateway. A payload to a recipient, or one that cannot be wrapped, comes to nothing.
    fn encrypt(
        &mut self,
        input: PipelinePayload<LpFramedOptions>,
    ) -> Option<AddressedTimedPayload> {
        // every packet is built at the full framed size, so the sphinx layer pads a shorter one
        let plaintext_size = Self::framed_payload_size();

        let destination = input.options.destination;
        let payload =
            AddressedTimedData::new_addressed(input.data.timestamp, input.data.data, input.dst);

        match destination {
            LpFramedDestination::ReplySurb {
                surb,
                key_rotation_id,
            } => encrypt_reply(*surb, key_rotation_id, payload, plaintext_size),
            LpFramedDestination::Recipient(recipient) => {
                warn!(
                    "LP provider outbound: dropping a packet to {recipient}: a provider replies only through reply SURBs"
                );
                None
            }
        }
    }
}

impl<R> Framing<()> for SpOutboundPipeline<R>
where
    R: CryptoRng + Rng,
{
    type Frame = LpFrame;

    /// Zero: the frame routing security built leaves whole, and the headers of the frames the node
    /// splits it into on egress are already out of [`PACKET_SIZE`](WireWrappingPipeline::PACKET_SIZE).
    const OVERHEAD_SIZE: usize = 0;

    /// One frame, whole. See the module docs for why there is nothing to fragment against.
    fn to_frame(
        &mut self,
        payload: AddressedTimedPayload,
        _frame_size: usize,
    ) -> Vec<AddressedTimedData<Self::Frame>> {
        let Ok(frame) = LpFrame::decode(&payload.data.data).inspect_err(|err| {
            warn!("LP provider outbound: our own frame did not decode back: {err}")
        }) else {
            return Vec::new();
        };

        vec![AddressedTimedData::new_addressed(
            payload.data.timestamp,
            frame,
            payload.dst,
        )]
    }
}

/// Nothing: there is no session to encrypt on, and the frame is already what the gateway wants.
impl<R> Transport<LpFrame> for SpOutboundPipeline<R> {
    type Frame = LpFrame;
    type Error = Infallible;
    const OVERHEAD_SIZE: usize = 0;

    fn to_transport_packet(
        &mut self,
        frame: AddressedTimedData<Self::Frame>,
    ) -> Result<AddressedTimedData<LpFrame>, Self::Error> {
        Ok(frame)
    }
}

impl<R> WireWrappingPipeline<LpFrame, ()> for SpOutboundPipeline<R>
where
    R: CryptoRng + Rng,
{
    /// A frame's payload budget, not a datagram's, and that is the whole point.
    ///
    /// With both wire overheads at zero this is what `frame_payload_size()` comes out as, and every
    /// size the pipeline chunks and frames at derives from that - so anything else here would split
    /// messages differently from every real client, and the difference would be visible in the
    /// size of the sphinx packets leaving the node. Same constant, same chunking, same packets.
    const PACKET_SIZE: usize = MAX_FRAME_PAYLOAD_SIZE;
}

impl<R> ClientWrappingPipeline<LpFrame, LpOutboundOptions> for SpOutboundPipeline<R> where
    R: CryptoRng + Rng
{
}
