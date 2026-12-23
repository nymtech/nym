// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! A sphinx packet addressed to this client.

use std::sync::Mutex;
use std::time::Instant;

use nym_crypto::asymmetric::x25519;
use nym_lp_data::TimedPayload;
use nym_sphinx::chunking::reconstruction::MessageReconstructor;
use nym_sphinx::receiver::ReconstructedMessage;
use nym_sphinx::{Payload, ProcessedPacketData, SURBIdentifier, SphinxPacket};

use crate::client::lp::data::handler::error::LpDataHandlerError;
use crate::client::lp::message::LpMessage;
use crate::client::lp::payload_frame::PayloadFrame;
use crate::client::lp::reply_surbs::controller::ReplySurbController;
use crate::client::lp::stages::forward_frame::{self, SurbIdentifierExt};

/// Peel a sphinx packet this client is the final hop of: a forward packet's frame is taken as a
/// service provider takes it, a reply's through the SURB it came on.
pub(crate) fn process(
    encryption_keys: &x25519::KeyPair,
    controller: &ReplySurbController,
    reconstructor: &Mutex<MessageReconstructor>,
    packet: TimedPayload,
) -> Result<Option<ReconstructedMessage>, LpDataHandlerError> {
    let processed =
        SphinxPacket::from_bytes(&packet.data)?.process(encryption_keys.private_key().as_ref())?;

    match processed.data {
        // the LP path ends here: a client is nobody's next hop
        ProcessedPacketData::ForwardHop { .. } => Err(LpDataHandlerError::ForwardHop),
        ProcessedPacketData::FinalHop {
            identifier,
            payload,
            ..
        } if identifier.is_zero() => forward_frame::process_forward_frame(
            reconstructor,
            controller,
            PayloadFrame::try_from_bytes(payload.recover_plaintext()?)?,
            packet.timestamp,
        ),
        ProcessedPacketData::FinalHop {
            identifier,
            payload,
            ..
        } => process_reply(
            controller,
            reconstructor,
            identifier,
            payload,
            packet.timestamp,
        ),
    }
}

/// A reply to a SURB this client built. Its recovery entry is taken out, so it is recovered at
/// most once; only reply data is accepted, its status applied to the conversation before its
/// content goes to reassembly, and only plain data is handed on, with no sender.
fn process_reply(
    controller: &ReplySurbController,
    reconstructor: &Mutex<MessageReconstructor>,
    identifier: SURBIdentifier,
    payload: Payload,
    arrived_at: Instant,
) -> Result<Option<ReconstructedMessage>, LpDataHandlerError> {
    let taken = controller
        .take_reply_recovery(&identifier)
        .ok_or_else(|| {
            LpDataHandlerError::other(
                "received a reply on a SURB with no recovery entry: expired, already used or never issued",
            )
        })?;

    // only reply data comes on a SURB: anything else would let Bob file SURBs into our store
    let PayloadFrame::ReplyData { status, data } =
        PayloadFrame::try_from_bytes(taken.recovery.recover_plaintext(payload)?)?
    else {
        return Err(LpDataHandlerError::other(
            "a SURB carried something other than reply data",
        ));
    };
    taken
        .conversation
        .record_reply(status, taken.epoch_id, arrived_at);

    match forward_frame::reassemble_message(reconstructor, &data)? {
        None => Ok(None),
        Some(LpMessage::Plain(data)) => Ok(Some(ReconstructedMessage {
            message: data,
            sender_tag: None,
        })),
        // anything else would let Bob pose as another sender through the SURBs we gave him
        Some(_) => Err(LpDataHandlerError::other(
            "a reply completed a message that is not plain data",
        )),
    }
}
