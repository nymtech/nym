// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! A sphinx packet addressed to this client.
//!
//! The client is the last sphinx hop on the LP path, so peeling the packet yields a bare chunk
//! of an [`LpMessage`] - no SURB-ack and no payload wrapper. See the [outbound pipeline's module
//! docs](crate::client::lp::data::handler::pipeline::outbound) for why.
//!
//! Public because a client is not the only thing that is the last sphinx hop on an LP path: a
//! service provider running inside its gateway is too, and takes a forward packet's chunk exactly
//! the same way. One implementation, so the two cannot drift apart without somebody noticing. A
//! client also receives replies to the SURBs it built, so it peels in its own pipeline; a provider
//! builds none and peels through [`recover_forward_chunk`].

use std::sync::Mutex;
use std::time::Instant;

use nym_sphinx::chunking::reconstruction::MessageReconstructor;
use nym_sphinx::{IDENTIFIER_LENGTH, ProcessedPacketData, SURBIdentifier, SphinxPacket};
use tracing::trace;

use crate::client::lp::data::handler::error::LpDataHandlerError;
use crate::client::lp::data::handler::pipeline::chunking;
use crate::client::lp::message::{LpMessage, LpReceivedMessage};
use crate::client::lp::reply_surbs::store::SharedReplySurbStore;
use nym_crypto::asymmetric::x25519;

/// The identifier a sphinx packet's final hop carries.
pub(crate) trait SurbIdentifierExt {
    /// All zero on every forward packet; a reply carries its SURB's identifier, which
    /// `generate_reply_surb_for_lp` never makes zero.
    fn is_zero(&self) -> bool;
}

impl SurbIdentifierExt for SURBIdentifier {
    fn is_zero(&self) -> bool {
        *self == [0; IDENTIFIER_LENGTH]
    }
}

/// Peel the sphinx layer this side is the final hop of, down to the chunk a forward packet carries.
///
/// Refuses a packet with a non-zero identifier: a reply to a SURB this side did not build.
pub fn recover_forward_chunk(
    encryption_keys: &x25519::KeyPair,
    packet: &[u8],
) -> Result<Vec<u8>, LpDataHandlerError> {
    let sphinx_packet = SphinxPacket::from_bytes(packet)?;

    let processed = sphinx_packet.process(encryption_keys.private_key().as_ref())?;

    match processed.data {
        // the LP path ends here: a client is nobody's next hop
        ProcessedPacketData::ForwardHop { .. } => Err(LpDataHandlerError::ForwardHop),
        ProcessedPacketData::FinalHop {
            identifier,
            payload,
            ..
        } => {
            if !identifier.is_zero() {
                return Err(LpDataHandlerError::other(
                    "received a reply to a SURB this side did not build",
                ));
            }
            Ok(payload.recover_plaintext()?)
        }
    }
}

/// Take a forward packet's chunk to the message it completes, if any: data is handed on with the
/// sender tag it carried, and a batch of reply SURBs is filed into `store` against the time it
/// arrived.
///
/// `Ok(None)` is the ordinary outcome for a chunk that legitimately yields nothing to hand on: cover
/// traffic, a fragment that is not the last of its message, or a batch.
pub fn process_chunk(
    reconstructor: &Mutex<MessageReconstructor>,
    store: &SharedReplySurbStore,
    chunk: &[u8],
    arrived_at: Instant,
) -> Result<Option<LpReceivedMessage>, LpDataHandlerError> {
    let Some(message) = reassemble_message(reconstructor, chunk)? else {
        return Ok(None);
    };

    match message {
        LpMessage::Plain(data) => Ok(Some(LpReceivedMessage {
            data,
            sender_tag: None,
        })),
        LpMessage::Conversation { sender_tag, data } => Ok(Some(LpReceivedMessage {
            data,
            sender_tag: Some(sender_tag),
        })),
        LpMessage::SurbBatch { sender_tag, batch } => {
            store.file_batch(sender_tag, batch, arrived_at);
            Ok(None)
        }
    }
}

/// Take a chunk to the message it completes, if any, whichever way the chunk came.
///
/// `Ok(None)` for cover traffic and for a fragment that is not the last of its message.
pub(crate) fn reassemble_message(
    reconstructor: &Mutex<MessageReconstructor>,
    chunk: &[u8],
) -> Result<Option<LpMessage>, LpDataHandlerError> {
    // nothing sends cover traffic on LP yet; this is the stage that would have to notice when
    // something does
    if nym_sphinx::cover::is_cover(chunk) {
        trace!("LP inbound: dropping a cover message");
        return Ok(None);
    }

    let Some(message) = chunking::reassemble(reconstructor, chunk)? else {
        return Ok(None);
    };

    Ok(Some(LpMessage::try_from_bytes(message)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::lp::reply_surbs::test_helpers::shared_store;
    use nym_crypto::asymmetric::{ed25519, x25519};
    use nym_lp_data::TimedPayload;
    use nym_sphinx::NymPacket;
    use nym_sphinx::addressing::clients::Recipient;
    use nym_sphinx::params::PacketSize;
    use nym_sphinx::routing::generate_hop_delays;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    /// What a pipeline does with an arriving packet: peel it, then take its chunk as far as it
    /// goes, keeping only the data.
    fn process(
        encryption_keys: &x25519::KeyPair,
        reconstructor: &Mutex<MessageReconstructor>,
        payload: TimedPayload,
    ) -> Result<Option<Vec<u8>>, LpDataHandlerError> {
        let chunk = recover_forward_chunk(encryption_keys, &payload.data)?;
        let received = process_chunk(reconstructor, &shared_store(), &chunk, payload.timestamp)?;
        Ok(received.map(|message| message.data))
    }

    /// A client, and the keys its pipeline peels packets with.
    struct TestClient {
        recipient: Recipient,
        encryption_keys: Arc<x25519::KeyPair>,
    }

    impl TestClient {
        fn new() -> Self {
            let encryption_keys = Arc::new(x25519::KeyPair::new(&mut rand::rng()));
            let identity = ed25519::KeyPair::new(&mut rand::rng());
            let gateway = ed25519::KeyPair::new(&mut rand::rng());

            let recipient = Recipient::new(
                *identity.public_key(),
                *encryption_keys.public_key(),
                *gateway.public_key(),
            );

            TestClient {
                recipient,
                encryption_keys,
            }
        }

        /// What arrives on the wire for this client: a sphinx packet it is the last hop of, built
        /// the way [`prepare_chunk_for_lp`] builds one.
        ///
        /// The route is the recipient alone. Mix hops in front change nothing about the final-hop
        /// processing under test, and each would need a node to route through.
        ///
        /// [`prepare_chunk_for_lp`]: nym_sphinx::preparer::MessagePreparer::prepare_chunk_for_lp
        fn packet_carrying(&self, fragment: Vec<u8>) -> TimedPayload {
            let route = vec![self.recipient.as_sphinx_node()];
            let delays = generate_hop_delays(Duration::from_millis(1), route.len());

            let packet = NymPacket::sphinx_build(
                PacketSize::RegularPacket.payload_size(),
                fragment,
                &route,
                &self.recipient.as_sphinx_destination(),
                &delays,
            )
            .unwrap();

            TimedPayload::new(Instant::now(), packet.to_bytes().unwrap())
        }
    }

    /// The bytes an LP payload actually carries: a bare chunk of a plain LP message, with no
    /// SURB-ack and no NymPayload wrapper, exactly as `prepare_chunk_for_lp` is handed them.
    fn lp_payloads(data: Vec<u8>) -> Vec<Vec<u8>> {
        chunking::split(
            &mut rand::rng(),
            LpMessage::Plain(data).into_bytes(),
            PacketSize::RegularPacket.plaintext_size(),
        )
    }

    #[test]
    fn a_multi_packet_message_comes_back_whole() {
        let client = TestClient::new();
        let original = vec![42u8; 10 * 1024];
        let payloads = lp_payloads(original.clone());
        assert!(
            payloads.len() > 1,
            "the point of this test is a message that had to be split"
        );

        let reconstructor = Mutex::new(MessageReconstructor::new());

        // arrival order is whatever the network felt like
        let mut recovered = None;
        for payload in payloads.into_iter().rev() {
            assert!(
                recovered.is_none(),
                "a message completed before its last fragment"
            );
            recovered = process(
                &client.encryption_keys,
                &reconstructor,
                client.packet_carrying(payload),
            )
            .unwrap();
        }

        assert_eq!(Some(original), recovered);
    }

    #[test]
    fn fragments_scattered_across_workers_still_reassemble() {
        let client = TestClient::new();
        let original = vec![7u8; 10 * 1024];
        let payloads = lp_payloads(original.clone());

        // what round-robin dispatch does: consecutive fragments land on different workers, each
        // holding its own pipeline. Only the shared reconstructor lets them find each other.
        let shared = Arc::new(Mutex::new(MessageReconstructor::new()));
        let workers = [
            shared.clone(),
            shared.clone(),
            shared.clone(),
            shared.clone(),
        ];

        let mut recovered = None;
        for (i, payload) in payloads.into_iter().enumerate() {
            let out = process(
                &client.encryption_keys,
                &workers[i % workers.len()],
                client.packet_carrying(payload),
            )
            .unwrap();

            if out.is_some() {
                assert!(
                    recovered.is_none(),
                    "more than one worker completed the message"
                );
                recovered = out;
            }
        }

        assert_eq!(Some(original), recovered);
    }

    /// The property that makes the LP payload format its own thing: what comes out of the sphinx
    /// layer is the fragment itself, with nothing prepended.
    #[test]
    fn the_sphinx_payload_is_a_bare_fragment() {
        let client = TestClient::new();
        let payload = lp_payloads(vec![3u8; 128]).pop().unwrap();

        let recovered = recover_forward_chunk(
            &client.encryption_keys,
            &client.packet_carrying(payload.clone()).data,
        )
        .unwrap();

        assert_eq!(payload, recovered);
    }

    #[test]
    fn a_packet_carrying_something_that_is_not_a_fragment_is_an_error() {
        let client = TestClient::new();
        let reconstructor = Mutex::new(MessageReconstructor::new());

        let packet = client.packet_carrying(vec![0u8; 4]);

        assert!(process(&client.encryption_keys, &reconstructor, packet).is_err());
    }

    #[test]
    fn a_packet_someone_else_is_the_last_hop_of_cannot_be_peeled() {
        let client = TestClient::new();
        let someone_else = TestClient::new();
        let reconstructor = Mutex::new(MessageReconstructor::new());

        let packet = someone_else.packet_carrying(lp_payloads(vec![1u8; 128]).pop().unwrap());

        assert!(process(&client.encryption_keys, &reconstructor, packet).is_err());
    }
}
