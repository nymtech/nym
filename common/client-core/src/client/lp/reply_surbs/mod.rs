// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! Reply SURBs on LP. The store and holding queues of the side that replies are shared by a
//! client's and a service provider's pipelines; the supply of the side that builds SURBs is a
//! client's only.

use crate::client::lp::LpDataHandlerError;
use nym_mixnet_contract_common::{EpochId, KeyRotationId};
use nym_sphinx::anonymous_replies::LpReplySurb;

pub mod byte_size;
pub mod configs;
pub mod holding_queue;
mod known_epoch;
pub mod recovery;
pub mod store;
pub mod supply;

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
    /// The epoch id, key rotation id and batch number in front of the SURBs.
    pub const HEADER_SIZE: usize =
        size_of::<EpochId>() + size_of::<KeyRotationId>() + size_of::<u32>();

    /// The header's numbers, big-endian, then every SURB. No count: a batch is always the whole
    /// message.
    pub fn into_bytes(self) -> Vec<u8> {
        let mut bytes =
            Vec::with_capacity(Self::HEADER_SIZE + self.surbs.len() * LpReplySurb::SIZE);
        bytes.extend_from_slice(&self.epoch_id.to_be_bytes());
        bytes.extend_from_slice(&self.key_rotation_id.to_be_bytes());
        bytes.extend_from_slice(&self.batch_number.to_be_bytes());
        for surb in self.surbs {
            bytes.extend_from_slice(&surb.to_bytes());
        }
        bytes
    }

    /// Read a batch written by [`into_bytes`](Self::into_bytes), refusing one that ends in part
    /// of a SURB.
    pub fn try_from_bytes(bytes: &[u8]) -> Result<Self, LpDataHandlerError> {
        let Some((header, mut rest)) = bytes.split_first_chunk::<{ Self::HEADER_SIZE }>() else {
            return Err(LpDataHandlerError::other(format!(
                "a SURB batch of {} bytes is shorter than its header",
                bytes.len()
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

        Ok(SurbBatch {
            epoch_id: EpochId::from_be_bytes([header[0], header[1], header[2], header[3]]),
            key_rotation_id: KeyRotationId::from_be_bytes([
                header[4], header[5], header[6], header[7],
            ]),
            batch_number: u32::from_be_bytes([header[8], header[9], header[10], header[11]]),
            surbs,
        })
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

impl ReplySurbStatus {
    /// The bytes a status takes in front of every reply packet's chunk.
    pub const SIZE: usize = 2 * size_of::<u16>() + size_of::<u32>();

    /// `available`, `wanted` and `batch_number`, big-endian.
    pub fn to_bytes(&self) -> [u8; Self::SIZE] {
        let mut bytes = [0; Self::SIZE];
        bytes[..2].copy_from_slice(&self.available.to_be_bytes());
        bytes[2..4].copy_from_slice(&self.wanted.to_be_bytes());
        bytes[4..].copy_from_slice(&self.batch_number.to_be_bytes());
        bytes
    }

    /// Read the status from the first [`Self::SIZE`] bytes of a reply payload.
    pub fn try_from_bytes(bytes: &[u8]) -> Result<Self, LpDataHandlerError> {
        let Some(status) = bytes.first_chunk::<{ Self::SIZE }>() else {
            return Err(LpDataHandlerError::other(format!(
                "a reply payload of {} bytes is shorter than its status",
                bytes.len()
            )));
        };

        Ok(ReplySurbStatus {
            available: u16::from_be_bytes([status[0], status[1]]),
            wanted: u16::from_be_bytes([status[2], status[3]]),
            batch_number: u32::from_be_bytes([status[4], status[5], status[6], status[7]]),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::ReplySurbStatus;
    use super::test_helpers::status;

    #[test]
    fn a_status_reads_back_as_written() {
        let status = status(1, 2, 3);
        assert_eq!(
            status,
            ReplySurbStatus::try_from_bytes(&status.to_bytes()).unwrap()
        );
    }
}
