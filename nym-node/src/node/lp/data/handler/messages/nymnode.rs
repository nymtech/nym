// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use nym_lp_data::packet::frame::{
    ControlFrameAttributes, ControlMessageType, ForwardSphinxFrameAttributes, LpFrameHeader,
    LpFrameKind, SphinxFrameAttributes,
};
use nym_node_metrics::mixnet::PacketKind;
use nym_sphinx_forwarding::packet::MixPacketFormattingError;

use crate::node::lp::data::handler::{error::LpDataHandlerError, messages::MixMessage};

/// Message types supported by nym-nodes with a gateway role.
#[derive(Debug, Clone, Copy)]
pub enum NymNodeMessage {
    Mix(MixMessage),
    ForwardSphinx(ForwardSphinxFrameAttributes),

    /// A registered client asking whether this node still holds its session. Holds the layout
    /// version of its content.
    Ping(u8),

    /// The answer, on the way back, in the layout of the ping it answers. Never accepted inbound: a
    /// node pings nobody.
    Pong(u8),
}

impl NymNodeMessage {
    pub fn new_sphinx_mix_message(message: SphinxFrameAttributes) -> Self {
        Self::Mix(MixMessage::Sphinx(message))
    }
}

impl TryFrom<LpFrameHeader> for NymNodeMessage {
    type Error = LpDataHandlerError;

    fn try_from(value: LpFrameHeader) -> Result<Self, Self::Error> {
        match value.kind {
            LpFrameKind::SphinxPacket => Ok(NymNodeMessage::Mix(value.try_into()?)),
            LpFrameKind::ForwardSphinxPacket => {
                let attributes = ForwardSphinxFrameAttributes::try_from(value.frame_attributes)
                    .map_err(MixPacketFormattingError::InvalidKeyRotation)?;
                Ok(NymNodeMessage::ForwardSphinx(attributes))
            }
            LpFrameKind::Control => {
                let attributes = ControlFrameAttributes::from(value.frame_attributes);
                match attributes.msg_type {
                    ControlMessageType::Ping => Ok(NymNodeMessage::Ping(attributes.version)),
                    typ => Err(LpDataHandlerError::UnsupportedControlMessage { typ }),
                }
            }
            _ => Err(LpDataHandlerError::UnsupportedLpFrameKind { typ: value.kind }),
        }
    }
}

impl From<NymNodeMessage> for PacketKind {
    fn from(value: NymNodeMessage) -> Self {
        match value {
            NymNodeMessage::Mix(msg) => msg.into(),
            NymNodeMessage::ForwardSphinx(_) => PacketKind::LpSphinx,
            NymNodeMessage::Ping(_) | NymNodeMessage::Pong(_) => PacketKind::LpPing,
        }
    }
}

impl From<MixMessage> for NymNodeMessage {
    fn from(value: MixMessage) -> Self {
        NymNodeMessage::Mix(value)
    }
}

impl From<NymNodeMessage> for LpFrameHeader {
    fn from(value: NymNodeMessage) -> Self {
        match value {
            NymNodeMessage::Mix(msg) => msg.into(),
            NymNodeMessage::ForwardSphinx(msg) => {
                LpFrameHeader::new(LpFrameKind::ForwardSphinxPacket, msg)
            }
            NymNodeMessage::Ping(version) => LpFrameHeader::new(
                LpFrameKind::Control,
                ControlFrameAttributes::new(ControlMessageType::Ping, version),
            ),
            NymNodeMessage::Pong(version) => LpFrameHeader::new(
                LpFrameKind::Control,
                ControlFrameAttributes::new(ControlMessageType::Pong, version),
            ),
        }
    }
}
