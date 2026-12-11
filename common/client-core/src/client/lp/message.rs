// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! The messages of the LP path, as the chunking stage is handed them and as reassembly returns
//! them. A message names its type in its first byte, with no version byte and no flags.

use crate::client::lp::LpDataHandlerError;
use crate::client::lp::reply_surbs::SurbBatch;
use nym_sphinx::anonymous_replies::LpReplySurb;
use nym_sphinx::anonymous_replies::requests::{AnonymousSenderTag, SENDER_TAG_SIZE};
use nym_sphinx::receiver::ReconstructedMessage;
use std::iter;
use strum::FromRepr;

/// A message on the LP path.
#[derive(Debug)]
pub enum LpMessage {
    /// Data that names no conversation: to a recipient, or a reply sent with a SURB.
    Plain(Vec<u8>),

    /// Alice's data in her conversation with the recipient.
    Conversation {
        sender_tag: AnonymousSenderTag,
        data: Vec<u8>,
    },

    /// Reply SURBs for the conversation the tag names.
    SurbBatch {
        sender_tag: AnonymousSenderTag,
        batch: SurbBatch,
    },
}

impl LpMessage {
    /// The type byte and the sender tag in front of a conversation's data or a batch.
    pub const TAGGED_HEADER_SIZE: usize = size_of::<LpMessageType>() + SENDER_TAG_SIZE;

    /// The most SURBs a batch message holds and still travels as one chunk of `capacity` bytes of
    /// message.
    pub const fn max_surbs_in_one_chunk(capacity: usize) -> usize {
        (capacity - Self::TAGGED_HEADER_SIZE - SurbBatch::HEADER_SIZE) / LpReplySurb::SIZE
    }

    /// The type byte, then the sender tag if the message has one, then the content.
    pub fn into_bytes(self) -> Vec<u8> {
        match self {
            LpMessage::Plain(data) => iter::once(LpMessageType::Plain as u8).chain(data).collect(),
            LpMessage::Conversation { sender_tag, data } => {
                iter::once(LpMessageType::Conversation as u8)
                    .chain(sender_tag.to_bytes())
                    .chain(data)
                    .collect()
            }
            LpMessage::SurbBatch { sender_tag, batch } => {
                iter::once(LpMessageType::SurbBatch as u8)
                    .chain(sender_tag.to_bytes())
                    .chain(batch.into_bytes())
                    .collect()
            }
        }
    }

    /// Read a message written by [`into_bytes`](Self::into_bytes); data keeps the buffer it
    /// arrived in.
    pub fn try_from_bytes(mut bytes: Vec<u8>) -> Result<Self, LpDataHandlerError> {
        let Some(&typ) = bytes.first() else {
            return Err(LpDataHandlerError::other("received an empty LP message"));
        };

        match LpMessageType::from_repr(typ) {
            Some(LpMessageType::Plain) => {
                bytes.remove(0);
                Ok(LpMessage::Plain(bytes))
            }
            Some(LpMessageType::Conversation) => {
                let sender_tag = Self::read_sender_tag(&bytes)?;
                bytes.drain(..Self::TAGGED_HEADER_SIZE);
                Ok(LpMessage::Conversation {
                    sender_tag,
                    data: bytes,
                })
            }
            Some(LpMessageType::SurbBatch) => {
                let sender_tag = Self::read_sender_tag(&bytes)?;
                let batch = SurbBatch::try_from_bytes(&bytes[Self::TAGGED_HEADER_SIZE..])?;
                Ok(LpMessage::SurbBatch { sender_tag, batch })
            }
            None => Err(LpDataHandlerError::other(format!(
                "{typ} is not an LP message type"
            ))),
        }
    }

    /// The sender tag after the type byte.
    fn read_sender_tag(bytes: &[u8]) -> Result<AnonymousSenderTag, LpDataHandlerError> {
        bytes
            .get(1..)
            .and_then(|rest| rest.first_chunk::<SENDER_TAG_SIZE>())
            .map(|tag| AnonymousSenderTag::from_bytes(*tag))
            .ok_or_else(|| {
                LpDataHandlerError::other(format!(
                    "an LP message of {} bytes is too short for its sender tag",
                    bytes.len()
                ))
            })
    }
}

/// The first byte of an LP message, naming its type.
#[repr(u8)]
#[derive(Clone, Copy, FromRepr)]
enum LpMessageType {
    Plain = 0,
    Conversation = 1,
    SurbBatch = 2,
}

/// A complete message as the receiving side hands it on.
#[derive(Debug)]
pub struct LpReceivedMessage {
    pub data: Vec<u8>,

    /// What to reply to; `None` for plain data and for a reply.
    pub sender_tag: Option<AnonymousSenderTag>,
}

// Temporary: for receivers that still take the classic type; it goes once everything is pure LP.
impl From<LpReceivedMessage> for ReconstructedMessage {
    fn from(received: LpReceivedMessage) -> Self {
        ReconstructedMessage {
            message: received.data,
            sender_tag: received.sender_tag,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::LpMessage;
    use crate::client::lp::reply_surbs::SurbBatch;
    use crate::client::lp::reply_surbs::test_helpers::{surb, tag};
    use nym_sphinx::anonymous_replies::LpReplySurb;

    fn read_back(message: LpMessage) -> LpMessage {
        LpMessage::try_from_bytes(message.into_bytes()).unwrap()
    }

    #[test]
    fn each_message_type_reads_back_as_written() {
        let LpMessage::Plain(data) = read_back(LpMessage::Plain(vec![1, 2, 3])) else {
            panic!("plain data came back as another type");
        };
        assert_eq!(vec![1, 2, 3], data);

        let LpMessage::Conversation { sender_tag, data } = read_back(LpMessage::Conversation {
            sender_tag: tag(7),
            data: vec![4, 5],
        }) else {
            panic!("a conversation's data came back as another type");
        };
        assert_eq!((tag(7), vec![4, 5]), (sender_tag, data));

        let surbs = vec![
            surb([1; 16]),
            LpReplySurb {
                first_hop_id: 9,
                ..surb([2; 16])
            },
        ];
        let written_surbs: Vec<_> = surbs.iter().map(LpReplySurb::to_bytes).collect();
        let LpMessage::SurbBatch { sender_tag, batch } = read_back(LpMessage::SurbBatch {
            sender_tag: tag(7),
            batch: SurbBatch {
                epoch_id: 11,
                key_rotation_id: 12,
                batch_number: 13,
                surbs,
            },
        }) else {
            panic!("a batch came back as another type");
        };
        assert_eq!(tag(7), sender_tag);
        assert_eq!(
            (11, 12, 13),
            (batch.epoch_id, batch.key_rotation_id, batch.batch_number)
        );
        let read_surbs: Vec<_> = batch.surbs.iter().map(LpReplySurb::to_bytes).collect();
        assert_eq!(written_surbs, read_surbs);
    }
}
