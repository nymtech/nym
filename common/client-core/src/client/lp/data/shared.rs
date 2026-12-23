// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;

use dashmap::DashMap;
use nym_lp::LpTransportSession;
use nym_lp_data::packet::header::LpReceiverIndex;
use nym_lp_data::packet::{EncryptedLpPacket, LpFrame};
use nym_lp_gateway_client::{extract_forwarded_response, prepare_send_packet};
use nym_sphinx::addressing::nodes::NodeIdentity;
use tokio::sync::watch;

use crate::client::lp::data::handler::error::LpDataHandlerError;

/// An established LP session with one gateway, and where its data packets go.
///
/// Both halves are here rather than with the transport, which holds neither: it moves packets
/// someone else has encrypted, to an address someone else names.
pub struct LpGatewaySession {
    /// Which gateway this is with, and what a dial for it would ask topology about.
    pub gateway: NodeIdentity,

    /// Named by the gateway during registration, so it can be addressed as well as read.
    pub session: LpTransportSession,

    /// The gateway's UDP address, not the TCP one the handshake ran on.
    pub data_address: SocketAddr,

    /// When the gateway last proved it still holds its half: registration, then every packet that
    /// decrypts on this session.
    pub last_heard: Instant,
}

/// What the session keeper needs to know about one gateway's current session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SessionLiveness {
    /// Which session this is, so a replaced one is told apart from the one it replaced.
    pub(crate) receiver_index: LpReceiverIndex,

    pub(crate) last_heard: Instant,
}

/// The sessions a client holds with gateways.
///
/// Shared rather than owned because both directions need to mutate a session: the handler encrypts
/// outbound frames on it, and every inbound worker decrypts on it. `DashMap` gives that per-entry,
/// which is what lets the whole unwrapping pipeline live in a worker.
///
/// Keyed by receiver index, the only thing an arriving packet knows about its session. A gateway is
/// *chosen* by identity and a packet on its way out is *addressed*; both of those find their session
/// by scanning, which is cheap because a client holds a handful of sessions, one per gateway.
///
/// Deliberately not `nym-node`'s `ActiveLpSessions`: TTLs, demotion and multi-peer indexing are
/// answers to a node's problem of holding sessions it did not ask for. A client holds a handful it
/// established itself, one per gateway: a new session with a gateway replaces the old one outright.
#[derive(Clone)]
pub struct LpGatewaySessions {
    by_index: Arc<DashMap<LpReceiverIndex, LpGatewaySession>>,

    /// Bumped whenever a session is added or removed, so a watcher learns of it without polling.
    changes: Arc<watch::Sender<u64>>,
}

impl Default for LpGatewaySessions {
    fn default() -> Self {
        LpGatewaySessions {
            by_index: Default::default(),
            changes: Arc::new(watch::channel(0).0),
        }
    }
}

impl LpGatewaySessions {
    /// Hold this session, in place of any earlier one with the same gateway.
    ///
    /// One per gateway, so that finding a gateway's session by identity or address is never a
    /// choice between two.
    pub fn insert(&self, session: LpGatewaySession) {
        self.by_index
            .retain(|_, existing| existing.gateway != session.gateway);
        self.by_index
            .insert(session.session.receiver_index(), session);

        self.changes.send_modify(|generation| *generation += 1);
    }

    /// Forget the session with `gateway`, if there is one.
    ///
    /// Nothing is said to the gateway: its half ages out on its own TTL once nothing touches it.
    pub(crate) fn remove(&self, gateway: NodeIdentity) {
        let mut removed = false;
        self.by_index.retain(|_, existing| {
            let keep = existing.gateway != gateway;
            removed |= !keep;
            keep
        });

        if removed {
            self.changes.send_modify(|generation| *generation += 1);
        }
    }

    /// A receiver that wakes whenever a session is added or removed.
    pub(crate) fn subscribe(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    /// The state of the session with `gateway`, if we hold one.
    pub(crate) fn liveness(&self, gateway: NodeIdentity) -> Option<SessionLiveness> {
        self.by_index
            .iter()
            .find(|entry| entry.gateway == gateway)
            .map(|entry| SessionLiveness {
                receiver_index: *entry.key(),
                last_heard: entry.last_heard,
            })
    }

    /// Where this gateway's data packets go, if we hold a session with it at all.
    ///
    /// The one crossing between naming a gateway and addressing it: a caller that has picked a
    /// gateway resolves it here, and what comes back is what the outbound pipeline carries from
    /// there on.
    pub(crate) fn data_address(&self, gateway: NodeIdentity) -> Option<SocketAddr> {
        self.by_index
            .iter()
            .find(|entry| entry.gateway == gateway)
            .map(|entry| entry.data_address)
    }

    /// Encrypt a frame on the session with whichever gateway answers to this address.
    pub(crate) fn prepare(
        &self,
        gateway: SocketAddr,
        frame: LpFrame,
    ) -> Result<EncryptedLpPacket, LpDataHandlerError> {
        let mut session = self
            .by_index
            .iter_mut()
            .find(|entry| entry.data_address == gateway)
            .ok_or_else(|| {
                LpDataHandlerError::other(format!("no LP session with a gateway at {gateway}"))
            })?;

        prepare_send_packet(frame, &mut session.session)
            .map_err(|source| LpDataHandlerError::other(format!("could not encrypt: {source}")))
    }

    /// Decrypt an arriving packet on whichever of our sessions it names.
    pub(crate) fn receive(&self, packet: EncryptedLpPacket) -> Result<LpFrame, LpDataHandlerError> {
        let index = packet.outer_header().receiver_idx;

        let mut session = self.by_index.get_mut(&index).ok_or_else(|| {
            LpDataHandlerError::other(format!(
                "no session of ours answers to receiver index {index}"
            ))
        })?;

        let frame = extract_forwarded_response(packet, &mut session.session)
            .map_err(|source| LpDataHandlerError::other(format!("could not decrypt: {source}")))?;

        // authenticated, so the gateway still holds its half
        session.last_heard = Instant::now();

        Ok(frame)
    }
}

/// What both directions of the data plane share.
///
/// Held behind an `Arc` and handed to each direction whole.
/// Anything only one direction touches belongs to that direction instead.
///
/// The state itself is never mutated: what has to change - a session's counters, a reassembly
/// buffer - carries its own interior sharing, which is what lets a whole pipeline run in a worker.
#[derive(Clone)]
pub struct SharedLpDataState {
    inner: Arc<SharedLpDataStateInner>,
}
struct SharedLpDataStateInner {
    /// The sessions this client holds with its gateways.
    sessions: LpGatewaySessions,
}

impl SharedLpDataState {
    pub fn new(sessions: LpGatewaySessions) -> Self {
        SharedLpDataState {
            inner: Arc::new(SharedLpDataStateInner { sessions }),
        }
    }

    pub(crate) fn sessions(&self) -> &LpGatewaySessions {
        &self.inner.sessions
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nym_crypto::asymmetric::ed25519;
    use nym_kkt_ciphersuite::KEM;
    use nym_lp::SessionsMock;
    use nym_lp_data::packet::frame::LpFrameKind;
    use nym_lp_gateway_client::prepare_send_packet;

    fn gateway() -> NodeIdentity {
        *ed25519::KeyPair::new(&mut rand::rng()).public_key()
    }

    /// A session with `gateway`, and the gateway's half of it.
    fn session_with(
        gateway: NodeIdentity,
        seed: u64,
        data_address: &str,
    ) -> (LpGatewaySession, LpTransportSession) {
        let pair = SessionsMock::mock_seeded_post_handshake(seed, KEM::MlKem768);
        let session = LpGatewaySession {
            gateway,
            session: pair.initiator,
            data_address: data_address.parse().unwrap(),
            last_heard: Instant::now(),
        };
        (session, pair.responder)
    }

    fn from_gateway(gateway_half: &mut LpTransportSession) -> EncryptedLpPacket {
        prepare_send_packet(LpFrame::new(LpFrameKind::Opaque, vec![1]), gateway_half).unwrap()
    }

    #[test]
    fn a_session_is_heard_from_whenever_a_packet_decrypts_on_it() {
        let sessions = LpGatewaySessions::default();
        let gateway = gateway();
        let (session, mut gateway_half) = session_with(gateway, 1, "10.0.0.1:51264");
        sessions.insert(session);

        let before = Instant::now();
        sessions.receive(from_gateway(&mut gateway_half)).unwrap();

        assert!(sessions.liveness(gateway).unwrap().last_heard >= before);
    }

    #[test]
    fn a_removed_session_is_gone_from_every_index() {
        let sessions = LpGatewaySessions::default();
        let gateway = gateway();
        let (session, mut gateway_half) = session_with(gateway, 1, "10.0.0.1:51264");
        let address = session.data_address;
        sessions.insert(session);

        sessions.remove(gateway);

        assert!(sessions.liveness(gateway).is_none());
        assert!(sessions.data_address(gateway).is_none());
        assert!(
            sessions
                .prepare(address, LpFrame::new(LpFrameKind::Opaque, vec![1]))
                .is_err()
        );
        assert!(sessions.receive(from_gateway(&mut gateway_half)).is_err());
    }

    #[test]
    fn a_new_session_with_a_gateway_retires_the_old_one() {
        let sessions = LpGatewaySessions::default();
        let gateway = gateway();

        let (old, mut old_gateway_half) = session_with(gateway, 1, "10.0.0.1:51264");
        let old_index = old.session.receiver_index();
        sessions.insert(old);

        let (new, mut new_gateway_half) = session_with(gateway, 2, "10.0.0.1:51264");
        let new_index = new.session.receiver_index();
        assert_ne!(old_index, new_index, "the test needs two distinct sessions");
        sessions.insert(new);

        assert_eq!(
            new_index,
            sessions.liveness(gateway).unwrap().receiver_index
        );
        assert!(
            sessions
                .receive(from_gateway(&mut new_gateway_half))
                .is_ok()
        );
        assert!(
            sessions
                .receive(from_gateway(&mut old_gateway_half))
                .is_err(),
            "the replaced session still decrypts"
        );
    }

    #[test]
    fn adding_and_removing_sessions_is_announced() {
        let sessions = LpGatewaySessions::default();
        let mut changes = sessions.subscribe();
        let gateway = gateway();

        let (session, _) = session_with(gateway, 1, "10.0.0.1:51264");
        sessions.insert(session);
        assert!(changes.has_changed().unwrap());
        changes.mark_unchanged();

        sessions.remove(gateway);
        assert!(changes.has_changed().unwrap());
        changes.mark_unchanged();

        // nothing to remove, so nothing to announce
        sessions.remove(gateway);
        assert!(!changes.has_changed().unwrap());
    }
}
