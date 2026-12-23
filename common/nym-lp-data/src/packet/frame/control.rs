// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use num_enum::{FromPrimitive, IntoPrimitive};

use crate::packet::frame::{LpFrameAttributes, PingContent};

/// Which control message a [`LpFrameKind::Control`] frame carries.
///
/// [`LpFrameKind::Control`]: crate::packet::frame::LpFrameKind::Control
#[derive(Clone, Copy, PartialEq, Eq, Debug, IntoPrimitive, FromPrimitive, Hash)]
#[repr(u8)]
pub enum ControlMessageType {
    /// Liveness probe from a client to its gateway. See [`PingContent`].
    Ping = 0,

    /// A gateway's answer to a ping, echoing its content.
    Pong = 1,

    #[num_enum(catch_all)]
    Unknown(u8),
}

/// Parsed form of the 14-byte `frame_attributes` for [`LpFrameKind::Control`].
///
/// Wire layout:
/// ```text
/// [0    ) msg_type : u8
/// [1    ) version  : u8
/// [2..14) reserved, zero
/// ```
///
/// Everything specific to one message lives in the frame content, whose layout `version` names, so
/// a message can change without a new type and a new message without a new frame kind. Every
/// control message is padded to a full frame, so its size says nothing about which one it is.
///
/// [`LpFrameKind::Control`]: crate::packet::frame::LpFrameKind::Control
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlFrameAttributes {
    pub msg_type: ControlMessageType,

    /// How the content of this `msg_type` is laid out.
    pub version: u8,
}

impl ControlFrameAttributes {
    pub fn new(msg_type: ControlMessageType, version: u8) -> Self {
        ControlFrameAttributes { msg_type, version }
    }

    /// A ping, with its content in the [current](PingContent::CURRENT_VERSION) layout.
    pub fn ping() -> Self {
        Self::new(ControlMessageType::Ping, PingContent::CURRENT_VERSION)
    }
}

impl From<LpFrameAttributes> for ControlFrameAttributes {
    fn from(value: LpFrameAttributes) -> Self {
        ControlFrameAttributes {
            msg_type: value[0].into(),
            version: value[1],
        }
    }
}

impl From<ControlFrameAttributes> for LpFrameAttributes {
    fn from(value: ControlFrameAttributes) -> Self {
        let mut attrs = [0; 14];
        attrs[0] = value.msg_type.into();
        attrs[1] = value.version;
        attrs
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packet::frame::{LpFrameHeader, LpFrameKind};
    use bytes::BytesMut;

    #[test]
    fn control_attributes_roundtrip() {
        for attrs in [
            ControlFrameAttributes::new(ControlMessageType::Ping, 1),
            ControlFrameAttributes::new(ControlMessageType::Pong, u8::MAX),
            ControlFrameAttributes::new(ControlMessageType::Unknown(200), 0),
        ] {
            let encoded: LpFrameAttributes = attrs.into();
            assert_eq!(attrs, ControlFrameAttributes::from(encoded));
        }
    }

    #[test]
    fn control_kind_survives_the_header() {
        let mut encoded = BytesMut::new();
        LpFrameHeader::new(
            LpFrameKind::Control,
            ControlFrameAttributes::new(ControlMessageType::Ping, 1),
        )
        .encode(&mut encoded);
        assert_eq!(
            LpFrameKind::Control,
            LpFrameHeader::parse(&encoded).unwrap().kind
        );
    }
}
