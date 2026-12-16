// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! The payload framing stage of the client's and a provider's outbound pipelines: the frame every
//! sphinx payload carries, and the reply SURB every packet to a sender tag goes back on. With the
//! options the stages in front of it carry and those it hands on.

use std::net::SocketAddr;
use std::time::Instant;

use nym_lp_data::clients::traits::PayloadFraming;
use nym_lp_data::packet::frame::LpFrameHeader;
use nym_lp_data::{PipelinePayload, TimedPayload};
use nym_mixnet_contract_common::KeyRotationId;
use nym_sphinx::addressing::clients::Recipient;
use nym_sphinx::anonymous_replies::LpReplySurb;
use nym_sphinx::anonymous_replies::requests::AnonymousSenderTag;

use crate::client::lp::payload_frame::PayloadFrame;
use crate::client::lp::reply_surbs::controller::{FinishedBatch, ReplySurbController};
use crate::client::lp::reply_surbs::holding_queue::{
    HoldingQueue, HoldingQueueConfig, ReplyWithSurb,
};

/// What the stages in front of payload framing need to know about a message that the bytes cannot
/// say.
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

/// What the stages behind payload framing need to know about a packet that its bytes cannot say.
///
/// Not `Clone`: a SURB is good for one packet.
#[derive(Debug)]
pub struct LpFramedOptions {
    /// Where the packet goes.
    pub destination: LpFramedDestination,
}

/// Where a framed packet goes.
#[derive(Debug)]
pub enum LpFramedDestination {
    /// An address. The packet is routed to it.
    Recipient(Box<Recipient>),

    /// Back along the reply SURB taken for the packet.
    ReplySurb {
        surb: Box<LpReplySurb>,

        /// The key rotation the packet is framed with.
        key_rotation_id: KeyRotationId,
    },
}

/// Writes every packet as the [`PayloadFrame`] of its kind: data to a recipient, a reply on the
/// SURB taken for it, or a batch the builder finished.
///
/// A packet to a sender tag takes a SURB here, or waits here until one arrives. Each pipeline
/// builds its own.
pub struct LpPayloadFramer {
    controller: ReplySurbController,

    /// Packets to sender tags waiting for a SURB.
    held_replies: HoldingQueue<PipelinePayload<LpOutboundOptions>>,

    /// The tick held packets were last released on.
    last_release: Option<Instant>,
}

impl LpPayloadFramer {
    pub fn new(controller: ReplySurbController, holding_queue: HoldingQueueConfig) -> Self {
        LpPayloadFramer {
            controller,
            held_replies: HoldingQueue::new(holding_queue),
            last_release: None,
        }
    }

    /// The batches the builder has finished since the last call.
    fn take_finished_batches(&self, timestamp: Instant) -> Vec<PipelinePayload<LpFramedOptions>> {
        self.controller
            .take_finished_batches()
            .into_iter()
            .map(|finished| Self::frame_batch(finished, timestamp))
            .collect()
    }

    /// The held packets whose SURBs have since arrived, each tag's in the order they were held,
    /// dropping those held too long. On the first call of a tick only, so a reply of many packets
    /// goes through the waiting tags once.
    fn release_held(&mut self, timestamp: Instant) -> Vec<PipelinePayload<LpFramedOptions>> {
        if self.last_release == Some(timestamp) {
            return Vec::new();
        }
        self.last_release = Some(timestamp);

        let released = self
            .controller
            .release_held(&mut self.held_replies, timestamp);
        released.into_iter().map(Self::frame_reply).collect()
    }

    /// A finished batch as a packet to its conversation's recipient, through the gateway it names.
    fn frame_batch(
        finished: FinishedBatch,
        timestamp: Instant,
    ) -> PipelinePayload<LpFramedOptions> {
        let destination =
            LpFramedDestination::Recipient(Box::new(finished.conversation.recipient()));
        let frame = PayloadFrame::SurbBatch {
            sender_tag: finished.conversation.sender_tag(),
            batch: finished.batch,
        };
        PipelinePayload::new(
            timestamp,
            frame.into_bytes(),
            LpFramedOptions { destination },
            finished.gateway_address,
        )
    }

    /// A packet to a recipient, framed as data.
    fn frame_data(
        packet: TimedPayload,
        recipient: Box<Recipient>,
        dst: SocketAddr,
    ) -> PipelinePayload<LpFramedOptions> {
        PipelinePayload::new(
            packet.timestamp,
            PayloadFrame::Data(packet.data).into_bytes(),
            LpFramedOptions {
                destination: LpFramedDestination::Recipient(recipient),
            },
            dst,
        )
    }

    /// A packet to a sender tag with the SURB taken for it, framed as reply data with the status
    /// of that take.
    fn frame_reply(
        reply: ReplyWithSurb<PipelinePayload<LpOutboundOptions>>,
    ) -> PipelinePayload<LpFramedOptions> {
        let destination = LpFramedDestination::ReplySurb {
            surb: Box::new(reply.taken.surb),
            key_rotation_id: reply.taken.key_rotation_id,
        };
        let frame = PayloadFrame::ReplyData {
            status: reply.taken.status,
            data: reply.packet.data.data,
        };
        PipelinePayload::new(
            reply.packet.data.timestamp,
            frame.into_bytes(),
            LpFramedOptions { destination },
            reply.packet.dst,
        )
    }
}

impl PayloadFraming<LpOutboundOptions> for LpPayloadFramer {
    type FramedOpts = LpFramedOptions;
    const OVERHEAD_SIZE: usize = LpFrameHeader::SIZE;

    /// The packets this call lets in, then `input`, framed; `input` is missing from the result
    /// while it waits for a SURB.
    fn frame_payload(
        &mut self,
        input: Option<PipelinePayload<LpOutboundOptions>>,
        timestamp: Instant,
    ) -> Vec<PipelinePayload<LpFramedOptions>> {
        // 1. the batches the builder has finished, ahead of everything else
        let mut framed = self.take_finished_batches(timestamp);

        // 2. on the first call of a tick, the held packets SURBs have since arrived for
        framed.extend(self.release_held(timestamp));

        // 3. this call's packet behind them: data, or a reply that takes a SURB or waits for one
        let Some(packet) = input else {
            return framed;
        };
        match packet.options.destination {
            LpDestination::Recipient(recipient) => {
                framed.push(Self::frame_data(packet.data, recipient, packet.dst));
            }
            LpDestination::SenderTag(tag) => {
                let taken =
                    self.controller
                        .take_or_hold(&mut self.held_replies, tag, packet, timestamp);
                framed.extend(taken.map(Self::frame_reply));
            }
        }
        framed
    }
}
