// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! Taking a packet off the wire and handing back the message it carried.
//!
//! The mirror of [`outbound`](super::outbound), stage for stage:
//! transport unwrap, unframing, sphinx, the payload frame, reassembly.

use crate::client::lp::data::handler::error::LpDataHandlerError;
use crate::client::lp::data::handler::messages::ClientMessage;
use crate::client::lp::data::shared::SharedLpDataState;
use crate::client::lp::message::LpMessage;
use crate::client::lp::payload_frame::PayloadFrame;
use crate::client::lp::stages::forward_frame::{self, SurbIdentifierExt};
use nym_crypto::asymmetric::x25519;
use nym_sphinx::receiver::ReconstructedMessage;

use nym_lp_data::clients::traits::ClientUnwrappingPipeline;
use nym_lp_data::common::traits::{FramingUnwrap, TransportUnwrap, WireUnwrappingPipeline};
use nym_lp_data::fragmentation::fragment::Fragment as LpFragment;
use nym_lp_data::fragmentation::reconstruction::MessageReconstructor as LpFrameReconstructor;
use nym_lp_data::packet::frame::LpFrameKind;
use nym_lp_data::packet::{EncryptedLpPacket, LpFrame};
use nym_lp_data::{TimedData, TimedPayload};
use nym_sphinx::chunking::reconstruction::MessageReconstructor;
use nym_sphinx::{Payload, ProcessedPacketData, SURBIdentifier, SphinxPacket};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tracing::warn;

/// Takes a packet off the wire and hands back the message it was carrying.
///
/// One of these per worker, so several run at once, each a clone of the one the client was built
/// with. Every field is a handle, so cloning is what makes the sharing below happen: the sessions a
/// packet is decrypted on, and the reconstructors a fragment is inserted into, are the same ones for
/// every worker.
#[derive(Clone)]
pub struct LpInboundPipeline {
    /// The sessions a packet is decrypted on and the reply SURB controller an arriving batch is
    /// filed through and a reply's recovery material taken from, both shared with the outbound
    /// direction.
    shared_state: SharedLpDataState,

    /// This client's own keys, which the sphinx layer is peeled with.
    ///
    /// Only this direction needs them: outbound routes to recipients with their public keys, and
    /// never with ours.
    encryption_keys: Arc<x25519::KeyPair>,

    /// Where the frames carrying one sphinx packet accumulate.
    ///
    /// Shares its own state internally, so every worker holds the same one.
    frame_reconstructor: LpFrameReconstructor,

    /// Where the fragments of one message accumulate.
    ///
    /// Shared across the pool because round-robin dispatch scatters them across every worker;
    /// whichever inserts the last one is handed the result.
    reconstructor: Arc<Mutex<MessageReconstructor>>,
}

impl LpInboundPipeline {
    pub fn new(shared_state: SharedLpDataState, encryption_keys: Arc<x25519::KeyPair>) -> Self {
        LpInboundPipeline {
            shared_state,
            encryption_keys,
            frame_reconstructor: LpFrameReconstructor::default(),
            reconstructor: Arc::new(Mutex::new(MessageReconstructor::new())),
        }
    }

    /// Peel a sphinx packet this client is the final hop of: a forward packet's frame is taken as a
    /// service provider takes it, a reply's through the SURB it came on.
    fn process_sphinx(
        &self,
        packet: TimedPayload,
    ) -> Result<Option<ReconstructedMessage>, LpDataHandlerError> {
        let processed = SphinxPacket::from_bytes(&packet.data)?
            .process(self.encryption_keys.private_key().as_ref())?;

        match processed.data {
            // the LP path ends here: a client is nobody's next hop
            ProcessedPacketData::ForwardHop { .. } => Err(LpDataHandlerError::ForwardHop),
            ProcessedPacketData::FinalHop {
                identifier,
                payload,
                ..
            } if identifier.is_zero() => forward_frame::process_forward_frame(
                &self.reconstructor,
                self.shared_state.reply_surb_controller(),
                PayloadFrame::try_from_bytes(payload.recover_plaintext()?)?,
                packet.timestamp,
            ),
            ProcessedPacketData::FinalHop {
                identifier,
                payload,
                ..
            } => self.process_reply(identifier, payload, packet.timestamp),
        }
    }

    /// A reply to a SURB this client built. Its recovery entry is taken out, so it is recovered at
    /// most once; only reply data is accepted, its status applied to the conversation before its
    /// content goes to reassembly, and only plain data is handed on, with no sender.
    fn process_reply(
        &self,
        identifier: SURBIdentifier,
        payload: Payload,
        arrived_at: Instant,
    ) -> Result<Option<ReconstructedMessage>, LpDataHandlerError> {
        let taken = self
            .shared_state
            .reply_surb_controller()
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

        match forward_frame::reassemble_message(&self.reconstructor, &data)? {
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
}

impl TransportUnwrap<EncryptedLpPacket> for LpInboundPipeline {
    type Frame = LpFrame;
    type Error = LpDataHandlerError;

    fn packet_to_frame(
        &mut self,
        packet: EncryptedLpPacket,
        timestamp: Instant,
    ) -> Result<TimedData<Self::Frame>, Self::Error> {
        Ok(TimedData::new(
            timestamp,
            self.shared_state.sessions().receive(packet)?,
        ))
    }
}

impl FramingUnwrap<ClientMessage> for LpInboundPipeline {
    type Frame = LpFrame;

    fn frame_to_message(
        &mut self,
        frame: TimedData<Self::Frame>,
    ) -> Option<(TimedPayload, ClientMessage)> {
        let timestamp = frame.timestamp;

        // a sphinx packet is larger than one frame, so it arrives as several - the frame we want is
        // the one they reassemble into, and it only exists once the last has landed
        let frame = match frame.data.kind() {
            LpFrameKind::FragmentedData => {
                let fragment = LpFragment::try_from(frame.data)
                    .inspect_err(|err| warn!("LP inbound: malformed frame fragment: {err}"))
                    .ok()?;

                self.frame_reconstructor
                    .insert_new_fragment(fragment, timestamp)?
                    .inspect_err(|err| warn!("LP inbound: could not rebuild a frame: {err}"))
                    .ok()?
            }
            _ => frame.data,
        };

        let kind = ClientMessage::from_frame_header(frame.header.clone())
            .inspect_err(|err| warn!("LP inbound: unusable frame: {err}"))
            .ok()?;

        Some((TimedPayload::new(timestamp, frame.content.into()), kind))
    }
}

impl WireUnwrappingPipeline<EncryptedLpPacket, ClientMessage> for LpInboundPipeline {}

impl ClientUnwrappingPipeline<EncryptedLpPacket, ClientMessage, ReconstructedMessage>
    for LpInboundPipeline
{
    /// Hand the frame to whatever handles its kind.
    ///
    /// Every arm reports failure the same way, so a new [`ClientMessage`] variant is a new arm
    /// beside the sphinx one.
    fn process_unwrapped(
        &mut self,
        payload: TimedPayload,
        kind: ClientMessage,
    ) -> Option<ReconstructedMessage> {
        let processed = match kind {
            // the metadata only carries key rotation info, which is irrelevant to clients
            ClientMessage::Sphinx(_metadata) => self.process_sphinx(payload),
        };

        processed
            .inspect_err(|err| warn!("LP inbound: {err}"))
            .ok()
            .flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nym_lp_data::fragmentation::fragment::fragment_lp_message;

    /// A sphinx packet does not fit in one LP frame, so the outbound side splits it and this side
    /// has to put it back - the seam `to_frame` and `frame_to_message` sit on either side of.
    #[test]
    fn a_frame_too_big_for_one_survives_being_split() {
        let original = LpFrame::new(LpFrameKind::SphinxPacket, vec![9u8; 3 * 1024]);

        let fragments = fragment_lp_message(&mut rand::rng(), original.clone(), 1024).unwrap();
        assert!(
            fragments.len() > 1,
            "the point of this test is a frame that had to be split"
        );

        let reconstructor = LpFrameReconstructor::default();

        // arrival order is whatever the network felt like
        let mut rebuilt = None;
        for fragment in fragments.into_iter().rev() {
            assert!(rebuilt.is_none(), "a frame completed before its last piece");
            rebuilt = reconstructor
                .insert_new_fragment(fragment, Instant::now())
                .map(|res| res.unwrap());
        }

        assert_eq!(Some(original), rebuilt);
    }
}
