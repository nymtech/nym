// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use nym_sphinx_addressing::clients::ClientAddress;
use thiserror::Error;

/// Why a ping's content could not be read.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum PingContentError {
    #[error("ping content version {version} has a layout we do not know")]
    UnsupportedVersion { version: u8 },

    #[error("ping content is too short to hold its sequence number and sender")]
    Truncated,
}

/// The content of a [`ControlMessageType::Ping`], and of the pong that echoes it.
///
/// Version 1 wire layout (big-endian):
/// ```text
/// [0..8 ) seq    : u64
/// [8..  ) sender : ClientAddress
/// [..   ) zero padding to the end of the frame
/// ```
///
/// [`ControlMessageType::Ping`]: crate::packet::frame::ControlMessageType::Ping
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PingContent {
    /// Chosen by the sender to tell its pings apart; nothing else reads it.
    pub seq: u64,

    /// The client the ping comes from, so the gateway knows where to send the pong.
    pub sender: ClientAddress,
}

impl PingContent {
    /// The content layout this build writes.
    pub const CURRENT_VERSION: u8 = 1;

    const SEQ_LEN: usize = 8;

    /// The smallest version 1 content: everything but the padding.
    const MIN_LEN: usize = Self::SEQ_LEN + ClientAddress::LEN;

    pub fn new(seq: u64, sender: ClientAddress) -> Self {
        PingContent { seq, sender }
    }

    /// The content in the [current](Self::CURRENT_VERSION) layout, padded to `len` bytes.
    ///
    /// `len` is the content size of a full frame, so the ping is as large as any other frame.
    pub fn encode(&self, len: usize) -> Vec<u8> {
        let mut content = Vec::with_capacity(len.max(Self::MIN_LEN));
        content.extend_from_slice(&self.seq.to_be_bytes());
        content.extend_from_slice(&self.sender.to_bytes());
        content.resize(len.max(Self::MIN_LEN), 0);
        content
    }

    /// Read `content` laid out as `version` says.
    pub fn decode(version: u8, content: &[u8]) -> Result<Self, PingContentError> {
        match version {
            1 => {
                let seq = content
                    .get(..Self::SEQ_LEN)
                    .and_then(|bytes| bytes.try_into().ok())
                    .map(u64::from_be_bytes)
                    .ok_or(PingContentError::Truncated)?;
                let sender = content
                    .get(Self::SEQ_LEN..Self::MIN_LEN)
                    .and_then(|bytes| bytes.try_into().ok())
                    .map(ClientAddress::from_bytes)
                    .ok_or(PingContentError::Truncated)?;
                Ok(PingContent { seq, sender })
            }
            version => Err(PingContentError::UnsupportedVersion { version }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client(n: u8) -> ClientAddress {
        ClientAddress::from_bytes([n; ClientAddress::LEN])
    }

    #[test]
    fn content_is_read_back_from_its_padded_form() {
        for seq in [0, 9, u64::MAX] {
            let ping = PingContent::new(seq, client(3));
            let content = ping.encode(100);
            assert_eq!(100, content.len());
            assert!(content[PingContent::MIN_LEN..].iter().all(|b| *b == 0));
            assert_eq!(
                Ok(ping),
                PingContent::decode(PingContent::CURRENT_VERSION, &content)
            );
        }
    }

    #[test]
    fn content_is_never_shorter_than_what_it_holds() {
        let content = PingContent::new(1, client(3)).encode(0);
        assert_eq!(PingContent::MIN_LEN, content.len());
    }

    #[test]
    fn truncated_content_is_rejected() {
        let content = PingContent::new(1, client(3)).encode(0);
        assert_eq!(
            Err(PingContentError::Truncated),
            PingContent::decode(
                PingContent::CURRENT_VERSION,
                &content[..PingContent::MIN_LEN - 1]
            )
        );
    }

    #[test]
    fn content_of_an_unknown_version_is_rejected() {
        let content = PingContent::new(1, client(3)).encode(100);
        assert_eq!(
            Err(PingContentError::UnsupportedVersion {
                version: PingContent::CURRENT_VERSION + 1
            }),
            PingContent::decode(PingContent::CURRENT_VERSION + 1, &content)
        );
    }
}
