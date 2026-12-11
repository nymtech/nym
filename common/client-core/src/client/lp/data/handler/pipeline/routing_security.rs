// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! What the routing security stage of the client's and a provider's outbound pipelines share: the
//! bytes it adds to a chunk, and replies to a sender tag through the reply SURBs held for it.

use std::time::Instant;

use nym_lp_data::PipelinePayload;
use nym_lp_data::packet::frame::LpFrameHeader;
use nym_mixnet_contract_common::EpochId;
use nym_sphinx::anonymous_replies::requests::AnonymousSenderTag;
use nym_sphinx::preparer::prepare_reply_chunk_for_lp;
use tracing::warn;

use crate::client::lp::data::handler::pipeline::outbound::LpOutboundOptions;
use crate::client::lp::reply_surbs::ReplySurbStatus;
use crate::client::lp::reply_surbs::holding_queue::{
    HoldingQueue, HoldingQueueConfig, ReplyWithSurb,
};
use crate::client::lp::reply_surbs::store::{ReplySurbStore, SharedReplySurbStore};
use crate::client::topology_control::LpTopologyAccessor;

/// The sphinx packet a chunk becomes.
#[derive(Clone, Copy, Debug)]
pub enum SphinxPacketKind {
    /// Routed to a recipient.
    Forward,

    /// Built from a reply SURB held for a sender tag.
    Reply,
}

/// The bytes routing security adds to a chunk that becomes a packet of this kind: the sphinx
/// packet, the frame header naming the hop it is forwarded to, and for a reply the status in front
/// of the chunk.
pub fn overhead_size(kind: SphinxPacketKind) -> usize {
    let forward = nym_sphinx::HEADER_SIZE + nym_sphinx::PAYLOAD_OVERHEAD_SIZE + LpFrameHeader::SIZE;

    match kind {
        SphinxPacketKind::Forward => forward,
        SphinxPacketKind::Reply => forward + ReplySurbStatus::SIZE,
    }
}

/// Replies to a sender tag: each chunk takes one of the reply SURBs held for the tag, or waits for
/// one.
///
/// The sender-tag arm of the routing security stage. Only a pipeline that is ticked holds one,
/// since a chunk waiting here leaves on a later tick.
pub struct AnonymousReplyPreparer {
    store: SharedReplySurbStore,

    /// Where the epoch the store is told comes from.
    topology_accessor: LpTopologyAccessor,

    held_replies: HeldReplies,
}

impl AnonymousReplyPreparer {
    pub fn new(
        store: SharedReplySurbStore,
        holding_queue: HoldingQueueConfig,
        topology_accessor: LpTopologyAccessor,
    ) -> Self {
        AnonymousReplyPreparer {
            store,
            topology_accessor,
            held_replies: HeldReplies {
                queue: HoldingQueue::new(holding_queue),
                last_release: None,
            },
        }
    }

    /// The replies whose SURBs have arrived since they were held, on a tick with no chunk.
    pub fn release_held(&mut self, timestamp: Instant) -> Vec<PipelinePayload<LpOutboundOptions>> {
        let epoch = self.current_epoch();
        let released = self
            .held_replies
            .start_tick(&mut self.store.lock(), epoch, timestamp);

        released.into_iter().filter_map(into_reply_packet).collect()
    }

    /// A reply for `chunk` if a SURB is held for `tag` and no chunk waits ahead of it, otherwise
    /// `chunk` waits; with the replies this tick releases.
    pub fn encrypt(
        &mut self,
        tag: AnonymousSenderTag,
        chunk: PipelinePayload<LpOutboundOptions>,
        timestamp: Instant,
    ) -> Vec<PipelinePayload<LpOutboundOptions>> {
        let epoch = self.current_epoch();
        let mut store = self.store.lock();
        let mut replies = self.held_replies.start_tick(&mut store, epoch, timestamp);
        replies.extend(
            self.held_replies
                .take_or_hold(&mut store, tag, chunk, timestamp),
        );
        drop(store);

        replies.into_iter().filter_map(into_reply_packet).collect()
    }

    /// The epoch the topology shows; none while a provider's view is still empty.
    fn current_epoch(&self) -> Option<EpochId> {
        self.topology_accessor
            .current_metadata()
            .map(|metadata| metadata.absolute_epoch_id)
    }
}

/// Chunks to sender tags waiting for a SURB, released at most once a tick.
struct HeldReplies {
    queue: HoldingQueue<PipelinePayload<LpOutboundOptions>>,

    /// The tick held chunks were last released on.
    last_release: Option<Instant>,
}

impl HeldReplies {
    /// On the first call of a tick: tell the store the time and the epoch, then release the chunks
    /// whose SURBs have arrived and drop those held too long. Once a tick, so a reply of many chunks
    /// goes through the waiting tags once.
    fn start_tick(
        &mut self,
        store: &mut ReplySurbStore,
        epoch: Option<EpochId>,
        timestamp: Instant,
    ) -> Vec<ReplyWithSurb<PipelinePayload<LpOutboundOptions>>> {
        if self.last_release == Some(timestamp) {
            return Vec::new();
        }
        self.last_release = Some(timestamp);

        if let Some(epoch) = epoch {
            store.update_known_epoch(epoch, timestamp);
        }

        self.queue.release(store, timestamp)
    }

    /// A SURB for `chunk`, or `chunk` held behind those already waiting for `tag`.
    fn take_or_hold(
        &mut self,
        store: &mut ReplySurbStore,
        tag: AnonymousSenderTag,
        chunk: PipelinePayload<LpOutboundOptions>,
        timestamp: Instant,
    ) -> Option<ReplyWithSurb<PipelinePayload<LpOutboundOptions>>> {
        self.queue.take_or_hold(store, tag, chunk, timestamp)
    }
}

/// The reply packet a chunk becomes with the SURB taken for it, framed for the gateway to forward.
///
/// The status goes in front of the chunk, as it was when the SURB was taken.
fn into_reply_packet(
    reply: ReplyWithSurb<PipelinePayload<LpOutboundOptions>>,
) -> Option<PipelinePayload<LpOutboundOptions>> {
    let mut message = reply.taken.status.to_bytes().to_vec();
    message.extend_from_slice(&reply.packet.data.data);

    let frame = prepare_reply_chunk_for_lp(reply.taken.surb, reply.taken.key_rotation_id, &message)
        .inspect_err(|err| warn!("LP outbound: could not build a reply packet: {err}"))
        .ok()?;

    Some(PipelinePayload::new(
        reply.packet.data.timestamp,
        frame.to_bytes(),
        reply.packet.options,
        reply.packet.dst,
    ))
}
