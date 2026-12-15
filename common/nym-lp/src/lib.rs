// Copyright 2025 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

#![deny(clippy::indexing_slicing)]
#![cfg_attr(test, allow(clippy::indexing_slicing))]

pub mod codec;
pub mod error;
pub mod peer;
pub mod peer_config;
pub mod psq;
pub mod replay;
pub mod session;
mod session_integration;
pub mod session_manager;
pub mod transport;

pub use error::LpError;
pub use nym_kkt_ciphersuite::{
    Ciphersuite, HashFunction, HashLength, KEM, KEMKeyDigests, SignatureScheme,
};

#[cfg(any(feature = "mock", test))]
pub use replay::{ReceivingKeyCounterValidator, ReplayError};
pub use session::LpTransportSession;
pub use session_manager::SessionManager;

#[cfg(any(feature = "mock", test))]
use nym_test_utils::helpers::u64_seeded_rng;

#[cfg(any(feature = "mock", test))]
use crate::psq::{PSQ_MSG2_SIZE, initiator, psq_msg1_size, responder};

#[cfg(any(feature = "mock", test))]
use crate::session::PersistentSessionBinding;

#[cfg(any(feature = "mock", test))]
use crate::peer::LpLocalPeer;

#[cfg(any(feature = "mock", test))]
use libcrux_psq::{Channel, IntoSession};

#[cfg(any(feature = "mock", test))]
use nym_lp_data::packet::version;

#[cfg(any(feature = "mock", test))]
pub struct SessionsMock {
    pub initiator: LpTransportSession,
    pub responder: LpTransportSession,
}

#[cfg(any(feature = "mock", test))]
impl SessionsMock {
    // Unwrap in test is fine
    #![allow(clippy::unwrap_used)]
    #![allow(clippy::panic)]

    pub fn mock_seeded_post_handshake(seed: u64, kem: KEM) -> SessionsMock {
        let (init, resp) = crate::peer::mock_peers();
        Self::mock_seeded_between(seed, &init, &resp, kem)
    }

    /// A session pair between `init` and `resp`, as their handshake would leave it.
    ///
    /// PSQ runs in-process and KKT is skipped, with the responder's KEM key read straight from
    /// `resp`. The receiver index is drawn from `seed`, so sessions meant to coexist in one store
    /// need different seeds.
    pub fn mock_seeded_between(
        seed: u64,
        init: &LpLocalPeer,
        resp: &LpLocalPeer,
        kem: KEM,
    ) -> SessionsMock {
        use nym_lp_data::packet::header::LpReceiverIndex;
        use rand::RngExt;

        let resp_remote = resp.as_remote();

        let mut init_rng = u64_seeded_rng(seed);
        let resp_rng = u64_seeded_rng(seed + 1);

        let receiver_index: LpReceiverIndex = init_rng.random();

        let kem_keys = resp.kem_keypairs.as_ref().unwrap();

        // skip KKT by just deriving the kem key locally
        let encapsulation_key = kem_keys.encapsulation_key(kem).unwrap();
        let enc_key = encapsulation_key.clone();

        let initiator_ciphersuite =
            initiator::build_psq_ciphersuite(init, &resp_remote, &enc_key).unwrap();
        let mut initiator =
            initiator::build_psq_principal(init_rng, version::CURRENT, initiator_ciphersuite)
                .unwrap();

        let responder_ciphersuite = responder::build_psq_ciphersuite(resp, kem).unwrap();
        let mut responder =
            responder::build_psq_principal(resp_rng, version::CURRENT, responder_ciphersuite)
                .unwrap();

        // run PSQ
        let mut payload_buf_responder = vec![0u8; 4096];
        let mut payload_buf_initiator = vec![0u8; 4096];

        // Send first message
        let mut buf = vec![0u8; psq_msg1_size(kem)];
        let len_i = initiator.write_message(&[], &mut buf).unwrap();
        assert_eq!(len_i, buf.len());

        // Read first message
        let (_, _) = responder
            .read_message(&buf, &mut payload_buf_responder)
            .unwrap();

        // Get the authenticator out here, so we can deserialize the session later.
        let Some(initiator_authenticator) = responder.initiator_authenticator() else {
            panic!("No initiator authenticator found")
        };

        // Respond
        let mut buf = [0u8; PSQ_MSG2_SIZE];
        let len_r = responder.write_message(&[], &mut buf).unwrap();
        assert_eq!(len_r, buf.len());

        // Finalize on registration initiator
        let (_, _) = initiator
            .read_message(&buf, &mut payload_buf_initiator)
            .unwrap();

        assert!(initiator.is_handshake_finished());
        assert!(responder.is_handshake_finished());

        let binding = PersistentSessionBinding {
            initiator_authenticator,
            responder_ecdh_pk: resp_remote.x25519_public,
            responder_pq_pk: Some(encapsulation_key),
            initiator_pq_pk: None,
        };

        SessionsMock {
            initiator: LpTransportSession::new(
                initiator.into_session().unwrap(),
                binding.clone(),
                receiver_index,
                version::CURRENT,
            )
            .unwrap(),
            responder: LpTransportSession::new(
                responder.into_session().unwrap(),
                binding,
                receiver_index,
                version::CURRENT,
            )
            .unwrap(),
        }
    }

    pub fn mock_post_handshake(kem: KEM) -> SessionsMock {
        Self::mock_seeded_post_handshake(1, kem)
    }

    // we just need a dummy 'valid' session for simpler tests
    pub fn mock_initiator() -> LpTransportSession {
        Self::mock_post_handshake(KEM::default()).initiator
    }
}

#[cfg(any(feature = "mock", test))]
pub fn sessions_for_tests() -> (LpTransportSession, LpTransportSession) {
    let sessions = SessionsMock::mock_post_handshake(KEM::default());
    (sessions.initiator, sessions.responder)
}

#[cfg(any(feature = "mock", test))]
pub fn mock_session_for_test() -> LpTransportSession {
    SessionsMock::mock_initiator()
}

#[cfg(test)]
pub(crate) mod test_helpers {
    use crate::codec::{decrypt_lp_packet, encrypt_lp_packet};
    use crate::session::{LpAction, LpInput, LpTransportSession};
    use libcrux_psq::session::Transport;
    use nym_lp_data::packet::{LpFrame, LpHeader, LpPacket};

    /// Sends `payload` from `sender` and asserts that `receiver` delivers it unchanged.
    pub(crate) fn assert_frame_delivered(
        sender: &mut LpTransportSession,
        receiver: &mut LpTransportSession,
        payload: &[u8],
    ) {
        let frame = LpFrame::new_opaque(payload.to_vec());
        let LpAction::SendPacket(packet) = sender
            .process_input(LpInput::SendFrame(frame.clone()))
            .unwrap()
        else {
            panic!("expected SendPacket")
        };
        let LpAction::DeliverFrame(delivered) = receiver
            .process_input(LpInput::ReceivePacket(packet))
            .unwrap()
        else {
            panic!("expected DeliverFrame")
        };
        assert_eq!(delivered, frame);
    }

    /// Asserts that `session` and a bare libcrux `transport` derived on the other side of the same
    /// handshake share keys, by exchanging one packet in each direction.
    pub(crate) fn assert_session_matches_transport(
        session: &mut LpTransportSession,
        transport: &mut Transport,
    ) {
        let to_transport = LpFrame::new_opaque(b"Derived session hey".to_vec());
        let LpAction::SendPacket(packet) = session
            .process_input(LpInput::SendFrame(to_transport.clone()))
            .unwrap()
        else {
            panic!("expected SendPacket")
        };
        let decrypted = decrypt_lp_packet(packet, transport).unwrap();
        assert_eq!(decrypted.into_frame(), to_transport);

        let to_session = LpFrame::new_opaque(b"Derived session ho".to_vec());
        let header = LpHeader::new(session.receiver_index(), 0, session.negotiated_version());
        let packet =
            encrypt_lp_packet(LpPacket::new(header, to_session.clone()), transport).unwrap();
        let LpAction::DeliverFrame(delivered) = session
            .process_input(LpInput::ReceivePacket(packet))
            .unwrap()
        else {
            panic!("expected DeliverFrame")
        };
        assert_eq!(delivered, to_session);
    }
}
