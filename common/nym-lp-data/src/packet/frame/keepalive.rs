// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use nym_sphinx_addressing::clients::ClientAddress;
use thiserror::Error;

use crate::packet::frame::LpFrameAttributes;

/// Why a ping's content could not be read.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum PingContentError {
    #[error("ping content version {version} has a layout we do not know")]
    UnsupportedVersion { version: u8 },

    #[error("ping content is too short to name its sender")]
    MissingSender,
}

/// Parsed form of the 14-byte `frame_attributes` for [`LpFrameKind::Ping`] and [`LpFrameKind::Pong`].
///
/// Wire layout (big-endian):
/// ```text
/// [0    ) version : u8
/// [1..9 ) seq     : u64
/// ```
///
/// `version` says how the content is laid out, so the content can change without a new frame kind.
/// A pong echoes the ping it answers, attributes and content alike.
///
/// Version 1 content is the sender's `ClientAddress`, zero-padded to fill the frame: a ping is as
/// large on the wire as a full data frame, so its size says nothing about it.
///
/// [`LpFrameKind::Ping`]: crate::packet::frame::LpFrameKind::Ping
/// [`LpFrameKind::Pong`]: crate::packet::frame::LpFrameKind::Pong
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PingFrameAttributes {
    pub version: u8,

    /// Chosen by the sender to tell its pings apart; nothing else reads it.
    pub seq: u64,
}

impl PingFrameAttributes {
    /// The content layout this build writes.
    pub const CURRENT_VERSION: u8 = 1;

    pub fn new(seq: u64) -> Self {
        PingFrameAttributes {
            version: Self::CURRENT_VERSION,
            seq,
        }
    }

    /// The content of a ping from `sender`, in the [current](Self::CURRENT_VERSION) layout, padded
    /// to `len` bytes.
    ///
    /// `len` is the content size of a full frame, so the ping is as large as any other frame.
    pub fn content(sender: ClientAddress, len: usize) -> Vec<u8> {
        let mut content = sender.to_bytes();
        content.resize(len.max(ClientAddress::LEN), 0);
        content
    }

    /// The client a ping's `content` names as its sender, read in the layout of [`Self::version`].
    pub fn sender(&self, content: &[u8]) -> Result<ClientAddress, PingContentError> {
        match self.version {
            1 => content
                .get(..ClientAddress::LEN)
                .and_then(|bytes| bytes.try_into().ok())
                .map(ClientAddress::from_bytes)
                .ok_or(PingContentError::MissingSender),
            version => Err(PingContentError::UnsupportedVersion { version }),
        }
    }
}

impl From<LpFrameAttributes> for PingFrameAttributes {
    fn from(value: LpFrameAttributes) -> Self {
        // SAFETY : 8 bytes slice into 8 bytes array
        #[expect(clippy::unwrap_used)]
        let seq = u64::from_be_bytes(value[1..9].try_into().unwrap());

        PingFrameAttributes {
            version: value[0],
            seq,
        }
    }
}

impl From<PingFrameAttributes> for LpFrameAttributes {
    fn from(value: PingFrameAttributes) -> Self {
        let mut attrs = [0; 14];
        attrs[0] = value.version;
        attrs[1..9].copy_from_slice(&value.seq.to_be_bytes());
        attrs
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packet::frame::{LpFrameHeader, LpFrameKind};
    use bytes::BytesMut;

    #[test]
    fn ping_attributes_roundtrip() {
        for attrs in [
            PingFrameAttributes::new(0),
            PingFrameAttributes::new(u64::MAX),
            PingFrameAttributes {
                version: u8::MAX,
                seq: 0x0102_0304_0506_0708,
            },
        ] {
            let encoded: LpFrameAttributes = attrs.into();
            assert_eq!(attrs, PingFrameAttributes::from(encoded));
        }
    }

    fn client(n: u8) -> ClientAddress {
        ClientAddress::from_bytes([n; ClientAddress::LEN])
    }

    #[test]
    fn the_sender_is_read_back_from_padded_content() {
        let content = PingFrameAttributes::content(client(3), 100);
        assert_eq!(100, content.len());
        assert_eq!(Ok(client(3)), PingFrameAttributes::new(1).sender(&content));
    }

    #[test]
    fn content_too_short_to_name_a_sender_is_rejected() {
        let content = PingFrameAttributes::content(client(3), 0);
        assert_eq!(
            Err(PingContentError::MissingSender),
            PingFrameAttributes::new(1).sender(&content[..ClientAddress::LEN - 1])
        );
    }

    #[test]
    fn content_of_an_unknown_version_is_rejected() {
        let attributes = PingFrameAttributes {
            version: PingFrameAttributes::CURRENT_VERSION + 1,
            seq: 1,
        };
        let content = PingFrameAttributes::content(client(3), 100);

        assert_eq!(
            Err(PingContentError::UnsupportedVersion {
                version: PingFrameAttributes::CURRENT_VERSION + 1
            }),
            attributes.sender(&content)
        );
    }

    #[test]
    fn ping_and_pong_kinds_survive_the_header() {
        for kind in [LpFrameKind::Ping, LpFrameKind::Pong] {
            let mut encoded = BytesMut::new();
            LpFrameHeader::new(kind, PingFrameAttributes::new(7)).encode(&mut encoded);
            assert_eq!(kind, LpFrameHeader::parse(&encoded).unwrap().kind);
        }

        assert_eq!(LpFrameKind::Unknown(9), LpFrameKind::from(9));
    }
}
