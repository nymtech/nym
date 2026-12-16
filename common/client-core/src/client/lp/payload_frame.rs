// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! What a sphinx packet carries on the LP path: one LP frame, whose kind says what its content is.
//! The payload framing stage writes it, and it is read as soon as a packet's sphinx layer is off,
//! on a client and a provider alike.

use crate::client::lp::LpDataHandlerError;
use crate::client::lp::reply_surbs::{ReplyDataFrameAttributes, ReplySurbStatus, SurbBatch};
use nym_lp_data::packet::LpFrame;
use nym_lp_data::packet::frame::{LpFrameHeader, LpFrameKind};
use nym_sphinx::anonymous_replies::requests::AnonymousSenderTag;

/// The frame a sphinx payload is on the LP path.
#[derive(Debug)]
pub enum PayloadFrame {
    /// A chunk of a message to a recipient.
    Data(Vec<u8>),

    /// A chunk of a reply sent on a SURB, with the status of the SURBs held for its tag as of that
    /// SURB's take.
    ReplyData {
        status: ReplySurbStatus,
        data: Vec<u8>,
    },

    /// Reply SURBs for the conversation the tag names.
    SurbBatch {
        sender_tag: AnonymousSenderTag,
        batch: SurbBatch,
    },
}

impl PayloadFrame {
    /// The frame header, then the content.
    pub fn into_bytes(self) -> Vec<u8> {
        let frame = match self {
            PayloadFrame::Data(data) => LpFrame::new(LpFrameKind::PayloadData, data),
            PayloadFrame::ReplyData { status, data } => LpFrame::new_with_attributes(
                LpFrameKind::PayloadReplyData,
                ReplyDataFrameAttributes { status },
                data,
            ),
            PayloadFrame::SurbBatch { sender_tag, batch } => {
                let (attributes, content) = batch.into_frame_parts(sender_tag);
                LpFrame::new_with_attributes(LpFrameKind::PayloadSurbBatch, attributes, content)
            }
        };
        frame.to_bytes()
    }

    /// Read a frame written by [`into_bytes`](Self::into_bytes); data keeps the buffer it arrived
    /// in. Refuses bytes too short for a frame header, a kind that is not a payload's, and a
    /// malformed batch.
    pub fn try_from_bytes(mut bytes: Vec<u8>) -> Result<Self, LpDataHandlerError> {
        let header = LpFrameHeader::parse(&bytes).map_err(|err| {
            LpDataHandlerError::other(format!("a payload of {} bytes: {err}", bytes.len()))
        })?;

        match header.kind {
            LpFrameKind::PayloadData => {
                bytes.drain(..LpFrameHeader::SIZE);
                Ok(PayloadFrame::Data(bytes))
            }
            LpFrameKind::PayloadReplyData => {
                let attributes = ReplyDataFrameAttributes::from(header.frame_attributes);
                bytes.drain(..LpFrameHeader::SIZE);
                Ok(PayloadFrame::ReplyData {
                    status: attributes.status,
                    data: bytes,
                })
            }
            LpFrameKind::PayloadSurbBatch => {
                let (sender_tag, batch) = SurbBatch::try_from_frame_parts(
                    header.frame_attributes.into(),
                    &bytes[LpFrameHeader::SIZE..],
                )?;
                Ok(PayloadFrame::SurbBatch { sender_tag, batch })
            }
            kind => Err(LpDataHandlerError::other(format!(
                "{kind:?} is not the kind of a payload frame"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::PayloadFrame;
    use crate::client::lp::reply_surbs::test_helpers::{surb, tag};
    use crate::client::lp::reply_surbs::{ReplySurbStatus, SurbBatch};
    use nym_lp_data::packet::LpFrame;
    use nym_lp_data::packet::frame::{LpFrameHeader, LpFrameKind};
    use nym_sphinx::anonymous_replies::LpReplySurb;
    use nym_sphinx::anonymous_replies::requests::SENDER_TAG_SIZE;

    fn read_back(frame: PayloadFrame) -> PayloadFrame {
        PayloadFrame::try_from_bytes(frame.into_bytes()).unwrap()
    }

    #[test]
    fn each_kind_reads_back_as_written() {
        let PayloadFrame::Data(data) = read_back(PayloadFrame::Data(vec![1, 2, 3])) else {
            panic!("data came back as another kind");
        };
        assert_eq!(vec![1, 2, 3], data);

        let status = ReplySurbStatus {
            available: 10,
            wanted: 96,
            batch_number: 7,
        };
        let PayloadFrame::ReplyData {
            status: read_status,
            data,
        } = read_back(PayloadFrame::ReplyData {
            status,
            data: vec![4, 5],
        })
        else {
            panic!("reply data came back as another kind");
        };
        assert_eq!((status, vec![4, 5]), (read_status, data));

        let surbs = vec![
            surb([1; 16]),
            LpReplySurb {
                first_hop_id: 9,
                ..surb([2; 16])
            },
        ];
        let written_surbs: Vec<_> = surbs.iter().map(LpReplySurb::to_bytes).collect();
        let PayloadFrame::SurbBatch { sender_tag, batch } = read_back(PayloadFrame::SurbBatch {
            sender_tag: tag(7),
            batch: SurbBatch {
                epoch_id: 9,
                key_rotation_id: 4,
                batch_number: 7,
                surbs,
            },
        }) else {
            panic!("a batch came back as another kind");
        };
        assert_eq!(tag(7), sender_tag);
        assert_eq!(
            (9, 4, 7),
            (batch.epoch_id, batch.key_rotation_id, batch.batch_number)
        );
        let read_surbs: Vec<_> = batch.surbs.iter().map(LpReplySurb::to_bytes).collect();
        assert_eq!(written_surbs, read_surbs);
    }

    #[test]
    fn a_batch_ending_in_part_of_a_surb_or_short_of_its_tag_is_refused() {
        let written = PayloadFrame::SurbBatch {
            sender_tag: tag(7),
            batch: SurbBatch {
                epoch_id: 9,
                key_rotation_id: 4,
                batch_number: 7,
                surbs: vec![surb([1; 16])],
            },
        }
        .into_bytes();

        let ragged = written[..written.len() - 1].to_vec();
        assert!(PayloadFrame::try_from_bytes(ragged).is_err());

        let short_of_its_tag = written[..LpFrameHeader::SIZE + SENDER_TAG_SIZE - 1].to_vec();
        assert!(PayloadFrame::try_from_bytes(short_of_its_tag).is_err());
    }

    #[test]
    fn a_frame_of_a_links_kind_is_refused() {
        let frame = LpFrame::new(LpFrameKind::SphinxPacket, vec![1, 2, 3]).to_bytes();
        assert!(PayloadFrame::try_from_bytes(frame).is_err());
    }
}
