// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! What the routing security stage of the client's and a provider's outbound pipelines share: the
//! bytes it adds to a payload, and a reply wrapped in the SURB taken for it.

use nym_lp_data::packet::frame::LpFrameHeader;
use nym_lp_data::{AddressedTimedData, AddressedTimedPayload};
use nym_mixnet_contract_common::KeyRotationId;
use nym_sphinx::anonymous_replies::LpReplySurb;
use nym_sphinx::preparer::lp::prepare_reply_chunk_for_lp;
use tracing::warn;

/// The bytes routing security adds to a payload: the sphinx packet, and the header of the frame
/// the gateway forwards it in. Both pipelines name it, so their packets cannot differ in size.
pub const OVERHEAD_SIZE: usize =
    nym_sphinx::HEADER_SIZE + nym_sphinx::PAYLOAD_OVERHEAD_SIZE + LpFrameHeader::SIZE;

/// `payload` in a sphinx packet built from `surb` at `plaintext_size`, framed for the gateway to
/// forward; `None` when the packet cannot be built.
pub fn encrypt_reply(
    surb: LpReplySurb,
    key_rotation_id: KeyRotationId,
    payload: AddressedTimedPayload,
    plaintext_size: usize,
) -> Option<AddressedTimedPayload> {
    let frame =
        prepare_reply_chunk_for_lp(surb, key_rotation_id, &payload.data.data, plaintext_size)
            .inspect_err(|err| warn!("LP outbound: could not build a reply packet: {err}"))
            .ok()?;

    Some(AddressedTimedData::new_addressed(
        payload.data.timestamp,
        frame.to_bytes(),
        payload.dst,
    ))
}
