// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! Turning what a client wants to send into packets on the wire.
//!
//! The mirror of [`inbound`](super::inbound), and built from the same six stages every client
//! wrapping pipeline has: chunking, reliability, obfuscation, routing security, framing, transport.
//! Most of them are pass-through here - there are no acknowledgements and no cover traffic on this
//! path yet - but they are the stages, so adding either is filling one in rather than finding a
//! place to put it.
//!
//! # The LP path is not the classic path
//!
//! The entry gateway *forwards* without processing and the recipient client is the last sphinx hop,
//! so packets carry no SURB-ack and no payload wrapper. That is what
//! [`prepare_chunk_for_lp`](nym_sphinx::preparer::MessagePreparer::prepare_chunk_for_lp) does
//! differently from its classic sibling, and why the reliability stage is a no-op rather than an
//! ack-generating one.

use crate::client::lp::data::handler::error::LpDataHandlerError;
use crate::client::lp::data::handler::pipeline::chunking;
use crate::client::lp::data::handler::pipeline::routing_security::{
    AnonymousReplyPreparer, SphinxPacketKind,
};
use crate::client::lp::data::shared::LpGatewaySessions;
use crate::client::lp::message::LpMessage;
use crate::client::lp::reply_surbs::recovery::SharedReplySurbRecoveryStore;
use crate::client::lp::reply_surbs::supply::BatchOrder;
use crate::client::topology_control::LpTopologyAccessor;
use nym_client_core_config_types::DebugConfig;
use nym_crypto::rng::OsRng;

use nym_lp_data::clients::helpers::{NoOpObfuscation, NoOpReliability};
use nym_lp_data::clients::traits::{Chunking, ClientWrappingPipeline};
use nym_lp_data::common::traits::{Framing, Transport, WireWrappingPipeline};
use nym_lp_data::fragmentation::fragment::fragment_lp_message;
use nym_lp_data::packet::frame::LpFrameHeader;
use nym_lp_data::packet::{EncryptedLpPacket, LpFrame, MAX_UDP_PAYLOAD_SIZE};
use nym_lp_data::{AddressedTimedData, PipelineInput, PipelinePayload, TimedData};
use nym_mixnet_contract_common::EpochId;
use nym_sphinx::addressing::clients::Recipient;
use nym_sphinx::anonymous_replies::requests::AnonymousSenderTag;
use rand::{CryptoRng, Rng, RngExt};
use std::time::Instant;
use tracing::warn;

mod routing_security;

/// What the stages need to know about a message that the bytes cannot say.
///
/// The gateway is not in here: it is the payload's `dst`, which every stage already carries.
#[derive(Clone, Debug)]
pub struct LpOutboundOptions {
    /// Who the message is for.
    pub destination: LpDestination,
}

/// Who an outbound message is for.
#[derive(Clone, Debug)]
pub enum LpDestination {
    /// An address. Every chunk is routed to it separately.
    Recipient(Box<Recipient>),

    /// Whoever sent a message with this tag, answered through the reply SURBs held for it.
    SenderTag(AnonymousSenderTag),
}

impl LpDestination {
    /// The packets a message to this destination leaves as.
    pub fn sphinx_packet_kind(&self) -> SphinxPacketKind {
        match self {
            LpDestination::Recipient(_) => SphinxPacketKind::Forward,
            LpDestination::SenderTag(_) => SphinxPacketKind::Reply,
        }
    }
}

/// Wraps outbound messages for the LP path.
///
/// Runs on a blocking worker, or on the outbound tick for replies to sender tags. A worker also
/// builds the reply SURB batches the tick orders, and sends each as it sends data. Its stages are
/// synchronous, which the topology accessor is fine with: reads there are wait-free, so they need
/// neither the runtime nor a lock. The locks taken are the reply SURB store's, by the pipeline the
/// tick runs, and the recovery store's, by a worker entering a batch.
pub struct LpOutboundPipeline<R> {
    /// Draws routes, sphinx delays, reply SURB identifiers and the ids fragments are grouped under.
    rng: R,

    /// Fixes the route this client picks for a given fragment, when the config asks for it.
    nonce: i32,

    /// What the sphinx layer is built with; read through [`FragmentPreparer`](nym_sphinx::preparer::FragmentPreparer).
    debug_config: DebugConfig,

    /// Where routes and the epoch come from. Read per fragment, so each takes its own path, and
    /// once per batch, so its SURBs are built against one snapshot.
    topology_accessor: LpTopologyAccessor,

    /// The sessions frames are encrypted on, shared with the inbound direction that decrypts on
    /// them.
    sessions: LpGatewaySessions,

    /// Where a batch's recovery material goes, shared with the inbound direction that recovers
    /// replies with it.
    recovery_store: SharedReplySurbRecoveryStore,

    /// This client's address, where the reply SURBs it builds lead.
    self_address: Recipient,

    /// Where a chunk to a sender tag takes its SURB. Only the pipeline the outbound tick runs has
    /// one.
    anonymous_reply_preparer: Option<AnonymousReplyPreparer>,
}

impl<R> LpOutboundPipeline<R>
where
    R: CryptoRng + Rng,
{
    pub fn new(
        mut rng: R,
        debug_config: DebugConfig,
        topology_accessor: LpTopologyAccessor,
        sessions: LpGatewaySessions,
        recovery_store: SharedReplySurbRecoveryStore,
        self_address: Recipient,
    ) -> Self {
        LpOutboundPipeline {
            nonce: rng.random(),
            rng,
            debug_config,
            topology_accessor,
            sessions,
            recovery_store,
            self_address,
            anonymous_reply_preparer: None,
        }
    }

    /// Reply to sender tags through `preparer`.
    #[must_use]
    pub fn with_anonymous_reply_preparer(mut self, preparer: AnonymousReplyPreparer) -> Self {
        self.anonymous_reply_preparer = Some(preparer);
        self
    }

    /// This client's address, which also names the gateway it is reached through.
    pub(crate) fn self_address(&self) -> &Recipient {
        &self.self_address
    }

    /// The epoch the topology shows; none while the LP view is empty.
    pub(crate) fn current_epoch(&self) -> Option<EpochId> {
        self.topology_accessor.current_epoch_id()
    }
}

/// Deliberately only for [`OsRng`], which holds no state
/// Cloning stateful RNG will lead to not really random numbers
///
/// A clone holds no [`AnonymousReplyPreparer`]: a chunk waiting in it would wait for a tick the
/// clone never gets.
impl Clone for LpOutboundPipeline<OsRng> {
    fn clone(&self) -> Self {
        LpOutboundPipeline {
            rng: self.rng,
            nonce: self.nonce,
            debug_config: self.debug_config,
            topology_accessor: self.topology_accessor.clone(),
            sessions: self.sessions.clone(),
            recovery_store: self.recovery_store.clone(),
            self_address: self.self_address,
            anonymous_reply_preparer: None,
        }
    }
}

impl<R> Chunking<LpOutboundOptions> for LpOutboundPipeline<R>
where
    R: CryptoRng + Rng,
{
    fn single_chunk_capacity(&self, chunk_size: usize) -> usize {
        chunking::single_chunk_capacity(chunk_size)
    }

    /// Pad the message and split it into pieces that fill a sphinx payload.
    ///
    /// `chunk_size` is what the frame budget leaves for one, so a chunk is exactly what
    /// `encrypt` then builds a packet around.
    fn chunked(
        &mut self,
        input: PipelinePayload<LpOutboundOptions>,
        chunk_size: usize,
        timestamp: Instant,
    ) -> Vec<PipelinePayload<LpOutboundOptions>> {
        chunking::chunked(&mut self.rng, input, chunk_size, timestamp)
    }
}

// nothing is acknowledged and nothing is covered on this path - see the module docs
impl<R> NoOpReliability for LpOutboundPipeline<R> {}
impl<R> NoOpObfuscation for LpOutboundPipeline<R> {}

impl<R> Framing<LpOutboundOptions> for LpOutboundPipeline<R>
where
    R: CryptoRng + Rng,
{
    type Frame = LpFrame;
    const OVERHEAD_SIZE: usize = LpFrameHeader::SIZE;

    fn to_frame(
        &mut self,
        payload: PipelinePayload<LpOutboundOptions>,
        frame_size: usize,
    ) -> Vec<AddressedTimedData<Self::Frame>> {
        let Ok(frame) = LpFrame::decode(&payload.data.data)
            .inspect_err(|err| warn!("LP outbound: our own frame did not decode back: {err}"))
        else {
            return Vec::new();
        };

        // a sphinx packet is larger than one frame, so it goes out as several - see `nb_frames`
        let Ok(fragments) = fragment_lp_message(&mut self.rng, frame, frame_size)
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

impl<R> WireWrappingPipeline<EncryptedLpPacket, LpOutboundOptions> for LpOutboundPipeline<R>
where
    R: CryptoRng + Rng,
{
    fn packet_size(&self) -> usize {
        MAX_UDP_PAYLOAD_SIZE
    }
}

impl<R> ClientWrappingPipeline<EncryptedLpPacket, LpOutboundOptions> for LpOutboundPipeline<R> where
    R: CryptoRng + Rng
{
}

// The other way into `process`, kept out of `ClientWrappingPipeline`: of the trait's implementors
// only this client builds reply SURBs (a provider never does), the trait names no sphinx concept,
// and a batch's encoding and recovery material are client-core's, so the trait could hold no more
// than the SURB building.
//
// Note: I specifically put it in separate impl block to keep it next to `ClientWrappingPipeline` that does `process`
impl<R> LpOutboundPipeline<R>
where
    R: CryptoRng + Rng,
{
    /// Build the batch `order` asks for and send it to the conversation's recipient as a message of
    /// its own, through every stage data takes and the gateway the order is addressed to.
    pub(crate) fn process_batch_order(
        &mut self,
        order: AddressedTimedData<BatchOrder>,
    ) -> Result<Vec<AddressedTimedData<EncryptedLpPacket>>, LpDataHandlerError> {
        let batch = self.build_surb_batch(&order.data.data)?;

        let conversation = &order.data.data.conversation;
        let message = LpMessage::SurbBatch {
            sender_tag: conversation.sender_tag(),
            batch,
        };
        let options = LpOutboundOptions {
            destination: LpDestination::Recipient(Box::new(conversation.recipient())),
        };
        self.process(
            Some(PipelineInput::new(message.into_bytes(), options, order.dst)),
            order.data.timestamp,
        )
    }
}
