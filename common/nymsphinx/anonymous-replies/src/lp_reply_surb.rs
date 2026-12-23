// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use nym_sphinx_types::{
    HEADER_SIZE, NymPacketError, PayloadKeySeed, SURB, SphinxError, SphinxHeader,
};
use nym_topology::NodeId;
use std::fmt;
use zeroize::Zeroizing;

/// A single-seed reply SURB as an LP sender is handed it: what it needs to build one reply packet.
pub struct LpReplySurb {
    /// The precomputed header the reply travels with.
    pub header: SphinxHeader,

    /// The seed of the one payload layer the sender adds.
    pub payload_key_seed: Zeroizing<PayloadKeySeed>,

    /// The first hop of the SURB's route, named the way an LP frame names it.
    pub first_hop_id: NodeId,
}

impl LpReplySurb {
    /// The bytes of a SURB's header, seed and first hop.
    pub const SIZE: usize = HEADER_SIZE + size_of::<PayloadKeySeed>() + size_of::<NodeId>();

    /// Take a single-seed SURB apart, dropping its first hop's address for the id an LP frame uses.
    pub fn try_from_surb(surb: SURB, first_hop_id: NodeId) -> Result<Self, NymPacketError> {
        let (header, _first_hop_address, seeds) = surb.into_parts();
        let [payload_key_seed] = <[PayloadKeySeed; 1]>::try_from(seeds)
            .map_err(|seeds| NymPacketError::NotSingleSeedSurb { seeds: seeds.len() })?;

        Ok(LpReplySurb {
            header,
            payload_key_seed: Zeroizing::new(payload_key_seed),
            first_hop_id,
        })
    }

    /// The header, then the seed, then the first hop's node id, big-endian.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = self.header.to_bytes();
        bytes.extend_from_slice(self.payload_key_seed.as_ref());
        bytes.extend_from_slice(&self.first_hop_id.to_be_bytes());
        bytes
    }

    /// Read a SURB written by [`to_bytes`](Self::to_bytes).
    pub fn try_from_bytes(bytes: &[u8; Self::SIZE]) -> Result<Self, SphinxError> {
        let (header, rest) = bytes.split_at(HEADER_SIZE);
        let (seed, first_hop_id) = rest.split_at(size_of::<PayloadKeySeed>());

        let mut payload_key_seed = Zeroizing::new(PayloadKeySeed::default());
        payload_key_seed.copy_from_slice(seed);

        Ok(LpReplySurb {
            header: SphinxHeader::from_bytes(header)?,
            payload_key_seed,
            first_hop_id: NodeId::from_be_bytes([
                first_hop_id[0],
                first_hop_id[1],
                first_hop_id[2],
                first_hop_id[3],
            ]),
        })
    }
}

impl fmt::Debug for LpReplySurb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LpReplySurb")
            .field("header", &self.header)
            .field("payload_key_seed", &"<redacted>")
            .field("first_hop_id", &self.first_hop_id)
            .finish()
    }
}
