// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! Turning what a client wants to send into packets on the wire.
//!
//! The mirror of [`inbound`](super::inbound), and built from the same seven stages every client
//! wrapping pipeline has: chunking, reliability, payload framing, obfuscation, routing security,
//! framing, transport. Reliability and obfuscation are pass-through here - there are no
//! acknowledgements and no cover traffic on this path yet - but they are the stages, so adding
//! either is filling one in rather than finding a place to put it.
//!
//! # The LP path is not the classic path
//!
//! The entry gateway *forwards* without processing and the recipient client is the last sphinx hop,
//! so packets carry no SURB-ack and no classic payload wrapper: a sphinx payload carries the frame
//! the payload framing stage writes. That is what
//! [`prepare_chunk_for_lp`](nym_sphinx::preparer::lp::LpPacketPreparer::prepare_chunk_for_lp) does
//! differently from its classic sibling, and why the reliability stage is a no-op rather than an
//! ack-generating one.

use crate::client::lp::data::handler::error::LpDataHandlerError;
use crate::client::lp::data::shared::LpGatewaySessions;
use crate::client::lp::reply_surbs::controller::ReplySurbController;
use crate::client::lp::reply_surbs::holding_queue::HoldingQueueConfig;
use crate::client::lp::stages::chunking;
use crate::client::lp::stages::payload_framing::{
    LpFramedOptions, LpOutboundOptions, LpPayloadFramer,
};
use crate::client::topology_control::LpTopologyAccessor;
use nym_client_core_config_types::DebugConfig;

use nym_lp_data::clients::helpers::{NoOpObfuscation, NoOpReliability};
use nym_lp_data::clients::traits::{Chunking, ClientWrappingPipeline, PayloadFraming};
use nym_lp_data::common::traits::{Framing, Transport, WireWrappingPipeline};
use nym_lp_data::fragmentation::fragment::fragment_lp_message;
use nym_lp_data::packet::frame::LpFrameHeader;
use nym_lp_data::packet::{EncryptedLpPacket, LpFrame, MAX_UDP_PAYLOAD_SIZE};
use nym_lp_data::{AddressedTimedData, AddressedTimedPayload, PipelinePayload, TimedData};
use nym_sphinx::preparer::lp::LpPacketPreparer;
use rand::{CryptoRng, Rng};
use std::time::Instant;
use tracing::warn;

mod routing_security;

/// Wraps outbound messages for the LP path.
///
/// The client runs one, on its outbound tick, for every message and every reply SURB batch that
/// is due. Its stages are synchronous, which the topology accessor is fine with: reads there are
/// wait-free, so they need neither the runtime nor a lock. The locks taken are the reply SURB
/// controller's: its store's when a reply takes a SURB and once a tick to release the held ones,
/// and its supply's once a tick to issue the batches due.
pub struct LpOutboundPipeline<R> {
    /// Builds the sphinx packets; its RNG also chunks and fragments.
    preparer: LpPacketPreparer<R>,

    /// Where routes come from, read per packet, so each takes its own path.
    topology_accessor: LpTopologyAccessor,

    /// The sessions frames are encrypted on, shared with the inbound direction that decrypts on
    /// them.
    sessions: LpGatewaySessions,

    /// Frames every packet, and holds the packets to sender tags waiting for a SURB.
    payload_framer: LpPayloadFramer,
}

impl<R> LpOutboundPipeline<R>
where
    R: CryptoRng + Rng,
{
    pub fn new(
        rng: R,
        debug_config: DebugConfig,
        topology_accessor: LpTopologyAccessor,
        sessions: LpGatewaySessions,
        reply_surb_controller: ReplySurbController,
        holding_queue: HoldingQueueConfig,
    ) -> Self {
        LpOutboundPipeline {
            preparer: LpPacketPreparer::new(
                rng,
                debug_config.traffic.disable_mix_hops,
                debug_config.traffic.average_packet_delay,
            ),
            topology_accessor,
            sessions,
            payload_framer: LpPayloadFramer::new(reply_surb_controller, holding_queue),
        }
    }
}

impl<R> Chunking<LpOutboundOptions> for LpOutboundPipeline<R>
where
    R: CryptoRng + Rng,
{
    /// Pad the message and split it into pieces that fill a sphinx payload.
    ///
    /// `chunk_size` is what the frame budget leaves for one, so a chunk, once framed, is exactly
    /// what `encrypt` then builds a packet around.
    fn chunked(
        &mut self,
        input: PipelinePayload<LpOutboundOptions>,
        chunk_size: usize,
        timestamp: Instant,
    ) -> Vec<PipelinePayload<LpOutboundOptions>> {
        chunking::chunked(self.preparer.rng(), input, chunk_size, timestamp)
    }
}

// nothing is acknowledged and nothing is covered on this path - see the module docs
impl<R> NoOpReliability for LpOutboundPipeline<R> {}
impl<R> NoOpObfuscation for LpOutboundPipeline<R> {}

impl<R> PayloadFraming<LpOutboundOptions> for LpOutboundPipeline<R> {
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

impl<R> Framing<()> for LpOutboundPipeline<R>
where
    R: CryptoRng + Rng,
{
    type Frame = LpFrame;
    const OVERHEAD_SIZE: usize = LpFrameHeader::SIZE;

    fn to_frame(
        &mut self,
        payload: AddressedTimedPayload,
        frame_size: usize,
    ) -> Vec<AddressedTimedData<Self::Frame>> {
        let Ok(frame) = LpFrame::decode(&payload.data.data)
            .inspect_err(|err| warn!("LP outbound: our own frame did not decode back: {err}"))
        else {
            return Vec::new();
        };

        // a sphinx packet is larger than one frame, so it goes out as several - see `NB_FRAMES`
        let Ok(fragments) = fragment_lp_message(self.preparer.rng(), frame, frame_size)
            .inspect_err(|err| warn!("LP outbound: could not fragment a frame: {err}"))
        else {
            return Vec::new();
        };

        fragments
            .into_iter()
            .map(|fragment| {
                AddressedTimedData::new_addressed(
                    payload.data.timestamp,
                    fragment.into_lp_frame(),
                    payload.dst,
                )
            })
            .collect()
    }
}

impl<R> Transport<EncryptedLpPacket> for LpOutboundPipeline<R> {
    type Frame = LpFrame;
    type Error = LpDataHandlerError;
    const OVERHEAD_SIZE: usize = EncryptedLpPacket::OVERHEAD;

    fn to_transport_packet(
        &mut self,
        frame: AddressedTimedData<Self::Frame>,
    ) -> Result<AddressedTimedData<EncryptedLpPacket>, Self::Error> {
        let AddressedTimedData {
            data: TimedData { timestamp, data },
            dst,
            ..
        } = frame;

        let packet = self.sessions.prepare(dst, data)?;

        Ok(AddressedTimedData::new_addressed(timestamp, packet, dst))
    }
}

impl<R> WireWrappingPipeline<EncryptedLpPacket, ()> for LpOutboundPipeline<R>
where
    R: CryptoRng + Rng,
{
    const PACKET_SIZE: usize = MAX_UDP_PAYLOAD_SIZE;
}

impl<R> ClientWrappingPipeline<EncryptedLpPacket, LpOutboundOptions> for LpOutboundPipeline<R> where
    R: CryptoRng + Rng
{
}
