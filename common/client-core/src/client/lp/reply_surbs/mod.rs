// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! Reply SURBs on LP. The store and holding queues of the side that replies are shared by a
//! client's and a service provider's pipelines; the supply of the side that builds SURBs is a
//! client's only. Both sides' state is reached through the
//! [`ReplySurbController`](controller::ReplySurbController).

use crate::client::lp::LpDataHandlerError;
use nym_lp_data::packet::frame::LpFrameAttributes;
use nym_mixnet_contract_common::{EpochId, KeyRotationId};
use nym_sphinx::SurbReplyRecovery;
use nym_sphinx::anonymous_replies::LpReplySurb;
use nym_sphinx::anonymous_replies::requests::{AnonymousSenderTag, SENDER_TAG_SIZE};
use std::net::SocketAddr;

pub mod byte_size;
pub mod configs;
pub mod controller;
pub mod holding_queue;
mod known_epoch;
pub(crate) mod recovery;
pub(crate) mod store;
pub(crate) mod supply;

#[cfg(test)]
mod simulated_link;
#[cfg(test)]
pub(crate) mod test_helpers;

/// Reply SURBs built in one epoch and sent together.
#[derive(Debug)]
pub struct SurbBatch {
    pub epoch_id: EpochId,

    /// The key rotation a reply built with these SURBs is framed with.
    pub key_rotation_id: KeyRotationId,

    /// Counts up per conversation.
    pub batch_number: u32,

    pub surbs: Vec<LpReplySurb>,
}

impl SurbBatch {
    /// The most SURBs a batch's frame holds in `content_size` bytes of content.
    pub const fn max_surbs(content_size: usize) -> usize {
        (content_size - SENDER_TAG_SIZE) / LpReplySurb::SIZE
    }

    /// The attributes and the content of the batch's frame. The content is `sender_tag`, then
    /// every SURB, with no count: the SURBs run to the end of the content.
    pub fn into_frame_parts(
        self,
        sender_tag: AnonymousSenderTag,
    ) -> (SurbBatchFrameAttributes, Vec<u8>) {
        let attributes = SurbBatchFrameAttributes {
            epoch_id: self.epoch_id,
            key_rotation_id: self.key_rotation_id,
            batch_number: self.batch_number,
        };

        let mut content =
            Vec::with_capacity(SENDER_TAG_SIZE + self.surbs.len() * LpReplySurb::SIZE);
        content.extend_from_slice(&sender_tag.to_bytes());
        for surb in self.surbs {
            content.extend_from_slice(&surb.to_bytes());
        }

        (attributes, content)
    }

    /// Read a batch's frame written by [`into_frame_parts`](Self::into_frame_parts), refusing
    /// content too short for the sender tag or ending in part of a SURB.
    pub fn try_from_frame_parts(
        attributes: SurbBatchFrameAttributes,
        content: &[u8],
    ) -> Result<(AnonymousSenderTag, Self), LpDataHandlerError> {
        let Some((sender_tag, mut rest)) = content.split_first_chunk::<SENDER_TAG_SIZE>() else {
            return Err(LpDataHandlerError::other(format!(
                "a SURB batch of {} bytes is shorter than its sender tag",
                content.len()
            )));
        };

        let mut surbs = Vec::new();
        while let Some((surb, tail)) = rest.split_first_chunk::<{ LpReplySurb::SIZE }>() {
            surbs.push(LpReplySurb::try_from_bytes(surb)?);
            rest = tail;
        }
        if !rest.is_empty() {
            return Err(LpDataHandlerError::other(format!(
                "a SURB batch ends in {} bytes that are not a whole SURB",
                rest.len()
            )));
        }

        let batch = SurbBatch {
            epoch_id: attributes.epoch_id,
            key_rotation_id: attributes.key_rotation_id,
            batch_number: attributes.batch_number,
            surbs,
        };
        Ok((AnonymousSenderTag::from_bytes(*sender_tag), batch))
    }
}

/// SURBs built ahead of need from one topology snapshot, for no conversation yet. The buffer the
/// supply issues from is a bounded channel of these.
pub struct ReadyBatch {
    pub surbs: Vec<LpReplySurb>,

    /// The recovery material of `surbs`.
    pub recoveries: Vec<SurbReplyRecovery>,

    /// The epoch of the topology snapshot the SURBs were built from.
    pub epoch_id: EpochId,

    /// The key rotation of that snapshot.
    pub key_rotation_id: KeyRotationId,

    /// The data address of the main gateway, which every batch leaves through, as it was when
    /// the SURBs were built.
    pub gateway_address: SocketAddr,
}

/// Parsed form of the 14-byte frame attributes of a
/// [`PayloadSurbBatch`](nym_lp_data::packet::frame::LpFrameKind::PayloadSurbBatch) frame.
///
/// Wire layout (big-endian), the rest zero:
/// ```text
/// [0..4)  epoch_id        : u32
/// [4..8)  key_rotation_id : u32
/// [8..12) batch_number    : u32
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SurbBatchFrameAttributes {
    pub epoch_id: EpochId,

    /// The key rotation a reply built with the batch's SURBs is framed with.
    pub key_rotation_id: KeyRotationId,

    /// Counts up per conversation.
    pub batch_number: u32,
}

impl From<LpFrameAttributes> for SurbBatchFrameAttributes {
    fn from(value: LpFrameAttributes) -> Self {
        SurbBatchFrameAttributes {
            epoch_id: EpochId::from_be_bytes([value[0], value[1], value[2], value[3]]),
            key_rotation_id: KeyRotationId::from_be_bytes([value[4], value[5], value[6], value[7]]),
            batch_number: u32::from_be_bytes([value[8], value[9], value[10], value[11]]),
        }
    }
}

impl From<SurbBatchFrameAttributes> for LpFrameAttributes {
    fn from(value: SurbBatchFrameAttributes) -> Self {
        let mut attrs = [0; 14];
        attrs[..4].copy_from_slice(&value.epoch_id.to_be_bytes());
        attrs[4..8].copy_from_slice(&value.key_rotation_id.to_be_bytes());
        attrs[8..12].copy_from_slice(&value.batch_number.to_be_bytes());
        attrs
    }
}

/// What a reply packet tells its sender about the SURBs held for its tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplySurbStatus {
    /// SURBs still held for the tag, over the piles still in use.
    pub available: u16,

    /// The shortfall: packets waiting for the tag plus what restores the low threshold.
    pub wanted: u16,

    /// The highest batch number received for the tag.
    pub batch_number: u32,
}

/// Parsed form of the 14-byte frame attributes of a
/// [`PayloadReplyData`](nym_lp_data::packet::frame::LpFrameKind::PayloadReplyData) frame.
///
/// Wire layout (big-endian), the rest zero:
/// ```text
/// [0..2) status.available    : u16
/// [2..4) status.wanted       : u16
/// [4..8) status.batch_number : u32
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplyDataFrameAttributes {
    /// The status as of the take of the SURB the reply travels on.
    pub status: ReplySurbStatus,
}

impl From<LpFrameAttributes> for ReplyDataFrameAttributes {
    fn from(value: LpFrameAttributes) -> Self {
        ReplyDataFrameAttributes {
            status: ReplySurbStatus {
                available: u16::from_be_bytes([value[0], value[1]]),
                wanted: u16::from_be_bytes([value[2], value[3]]),
                batch_number: u32::from_be_bytes([value[4], value[5], value[6], value[7]]),
            },
        }
    }
}

impl From<ReplyDataFrameAttributes> for LpFrameAttributes {
    fn from(value: ReplyDataFrameAttributes) -> Self {
        let mut attrs = [0; 14];
        attrs[..2].copy_from_slice(&value.status.available.to_be_bytes());
        attrs[2..4].copy_from_slice(&value.status.wanted.to_be_bytes());
        attrs[4..8].copy_from_slice(&value.status.batch_number.to_be_bytes());
        attrs
    }
}
