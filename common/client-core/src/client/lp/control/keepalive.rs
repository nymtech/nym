// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! Keep-alives: regular pings to the gateways this client holds sessions with.
//!
//! A gateway can reach a client only at the address it last saw that client's packets come from,
//! and only while any NAT in between still maps it. A ping refreshes both, and asks the gateway to
//! answer, so that a client whose gateway has gone silent finds out.
//!
//! The pings are regular: traffic from the gateway does not put the next one off. Any packet from
//! it does count as hearing from it, and the session store records when that last happened. A
//! session whose gateway has been silent for the whole timeout is dead - the gateway restarted, or
//! evicted it, and keeps nothing that would let it say so - and is removed from the store.
//! Establishing a new one is not done here.
//!
//! # Shape
//!
//! `LpKeepalive` is one task pinging any number of gateways, each independently, and
//! [`LpSessionKeeper`] is the handle that says which. Each gateway's whole state is a
//! `KeepaliveState`, a pure function of the clock and the session, so the decisions are tested
//! without a task, a socket or a gateway. Each decision says what to do now and when to look
//! again; the task does what it says, then sleeps until the earliest of those.
//!
//! Pings go out through the data plane's input, as ordinary messages naming their gateway, which its
//! pipeline frames and encrypts.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use nym_lp_data::packet::header::LpReceiverIndex;
use nym_sphinx::addressing::clients::ClientAddress;
use nym_sphinx::addressing::nodes::NodeIdentity;
use nym_task::ShutdownToken;
use rand::RngExt;
use tokio::sync::mpsc;
use tracing::{trace, warn};

use crate::client::lp::data::input::{LpOutboundMessage, LpOutboundMessageSender};
use crate::client::lp::data::shared::{LpGatewaySessions, SessionLiveness};
use crate::config::LewesProtocol;

/// How far either side of the interval a ping may land, so clients do not ping in lockstep.
const JITTER: f64 = 0.1;

/// When the keeper pings, and when it gives a session up.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LpKeepaliveConfig {
    /// How often a gateway is pinged.
    interval: Duration,

    /// How long a gateway may go unheard from before its session is dead.
    timeout: Duration,
}

impl From<&LewesProtocol> for LpKeepaliveConfig {
    fn from(value: &LewesProtocol) -> Self {
        LpKeepaliveConfig {
            interval: value.keepalive_interval,
            timeout: value.keepalive_timeout,
        }
    }
}

/// What the keeper is asked to do.
#[derive(Debug)]
enum KeeperCommand {
    Maintain(NodeIdentity),
    Release(NodeIdentity),
}

/// Says which gateways this client pings.
///
/// Cheap to clone; every clone talks to the same task.
#[derive(Clone)]
pub struct LpSessionKeeper {
    commands: mpsc::UnboundedSender<KeeperCommand>,
}

impl LpSessionKeeper {
    /// Ping `gateway` once per interval whenever there is a session with it, and remove that
    /// session from the store if the gateway stops answering.
    pub fn maintain(&self, gateway: NodeIdentity) {
        self.send(KeeperCommand::Maintain(gateway))
    }

    /// Stop pinging `gateway`. Its session, if any, is left where it is.
    pub fn release(&self, gateway: NodeIdentity) {
        self.send(KeeperCommand::Release(gateway))
    }

    fn send(&self, command: KeeperCommand) {
        // fails only once the task has stopped, which it does on shutdown
        if let Err(err) = self.commands.send(command) {
            trace!("LP session keeper is gone, dropping {:?}", err.0);
        }
    }
}

/// Something to do about one gateway.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeepaliveAction {
    /// Ask the gateway whether it still holds its half.
    Ping { seq: u64 },

    /// The gateway has been silent for too long: its session is dead.
    Dead,
}

/// One decision about one gateway: what to do now, and when to decide again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct KeepaliveStep {
    action: Option<KeepaliveAction>,

    /// `None` while there is no session: only a new one can give this gateway anything to do.
    wake_at: Option<Instant>,
}

/// Everything known about pinging one gateway.
#[derive(Debug)]
struct KeepaliveState {
    config: LpKeepaliveConfig,

    /// The session the rest is about. A different one means starting over.
    session: Option<LpReceiverIndex>,

    /// When the last ping on [`Self::session`] went out.
    last_sent: Option<Instant>,

    /// The interval to the next ping, jittered; drawn afresh after every one.
    next_interval: Duration,

    seq: u64,
}

impl KeepaliveState {
    fn new(config: LpKeepaliveConfig) -> Self {
        KeepaliveState {
            config,
            session: None,
            last_sent: None,
            next_interval: config.interval,
            seq: 0,
        }
    }

    fn next(&mut self, now: Instant, liveness: Option<SessionLiveness>) -> KeepaliveStep {
        let Some(liveness) = liveness else {
            self.session = None;
            return KeepaliveStep {
                action: None,
                wake_at: None,
            };
        };

        // a new session: nothing has been sent on it, and the gateway has never been reached at
        // wherever we are now, so it is pinged straight away
        if self.session != Some(liveness.receiver_index) {
            self.session = Some(liveness.receiver_index);
            self.last_sent = None;
        }

        let dead_at = liveness.last_heard + self.config.timeout;
        if now >= dead_at {
            self.session = None;
            return KeepaliveStep {
                action: Some(KeepaliveAction::Dead),
                wake_at: None,
            };
        }

        let due = self
            .last_sent
            .is_none_or(|last_sent| now >= last_sent + self.next_interval);
        let action = due.then(|| self.ping(now));

        // `last_sent` is always set by now: either it was, or the ping just set it
        let ping_at = self.last_sent.unwrap_or(now) + self.next_interval;

        KeepaliveStep {
            action,
            wake_at: Some(ping_at.min(dead_at)),
        }
    }

    fn ping(&mut self, now: Instant) -> KeepaliveAction {
        self.last_sent = Some(now);
        self.next_interval = self
            .config
            .interval
            .mul_f64(rand::rng().random_range(1.0 - JITTER..=1.0 + JITTER));
        self.seq = self.seq.wrapping_add(1);

        KeepaliveAction::Ping { seq: self.seq }
    }
}

/// Pings every gateway it is told to maintain. See the [module docs](self).
pub(crate) struct LpKeepalive {
    /// Read for when each gateway was last heard from; dead sessions are removed from it.
    sessions: LpGatewaySessions,

    /// Where pings are handed to the data plane, alongside what the client itself sends.
    input_tx: LpOutboundMessageSender,

    /// What a ping carries: the address the gateway knows us by, the same for every gateway.
    client_address: ClientAddress,

    config: LpKeepaliveConfig,

    commands: mpsc::UnboundedReceiver<KeeperCommand>,
    maintained: HashMap<NodeIdentity, KeepaliveState>,

    shutdown: ShutdownToken,
}

impl LpKeepalive {
    pub(crate) fn new(
        sessions: LpGatewaySessions,
        input_tx: LpOutboundMessageSender,
        client_address: ClientAddress,
        config: LpKeepaliveConfig,
        shutdown: ShutdownToken,
    ) -> (Self, LpSessionKeeper) {
        let (commands_tx, commands) = mpsc::unbounded_channel();

        let keepalive = LpKeepalive {
            sessions,
            input_tx,
            client_address,
            config,
            commands,
            maintained: HashMap::new(),
            shutdown,
        };

        (
            keepalive,
            LpSessionKeeper {
                commands: commands_tx,
            },
        )
    }

    pub(crate) async fn run(mut self) {
        let mut session_changes = self.sessions.subscribe();

        loop {
            let wake_at = self.act(Instant::now()).await;

            let sleep = async {
                match wake_at {
                    Some(at) => tokio::time::sleep_until(at.into()).await,
                    None => std::future::pending().await,
                }
            };

            tokio::select! {
                biased;
                _ = self.shutdown.cancelled() => {
                    trace!("LP session keeper: received shutdown signal");
                    break;
                }

                // no pattern for `None`: once every handle is gone, the set of gateways is final
                Some(command) = self.commands.recv() => self.apply(command),

                // a session was established, or went away
                Ok(()) = session_changes.changed() => {}

                _ = sleep => {}
            }
        }
    }

    /// Act on every maintained gateway, and say when the earliest of them needs looking at again.
    ///
    /// `None` when none does: nothing is maintained, or nothing maintained has a session.
    async fn act(&mut self, now: Instant) -> Option<Instant> {
        let steps: Vec<_> = self
            .maintained
            .iter_mut()
            .map(|(gateway, state)| (*gateway, state.next(now, self.sessions.liveness(*gateway))))
            .collect();

        let mut wake_at: Option<Instant> = None;
        for (gateway, step) in steps {
            match step.action {
                Some(KeepaliveAction::Ping { seq }) => self.send_ping(gateway, seq).await,
                Some(KeepaliveAction::Dead) => {
                    warn!(
                        "LP gateway {gateway} has not been heard from in {}, dropping its session",
                        humantime::format_duration(self.config.timeout)
                    );
                    self.sessions.remove(gateway);
                }
                None => {}
            }

            wake_at = match (wake_at, step.wake_at) {
                (Some(earliest), Some(at)) => Some(earliest.min(at)),
                (earliest, at) => earliest.or(at),
            };
        }

        wake_at
    }

    async fn send_ping(&self, gateway: NodeIdentity, seq: u64) {
        trace!("LP session keeper: ping {seq} to {gateway}");

        let ping = LpOutboundMessage::ping(gateway, seq, self.client_address);

        // awaited rather than tried: the input is shared with what the client sends, so a ping
        // that gave up whenever a message was waiting would leave a busy client's gateway unpinged.
        // Fails only once the data plane has stopped, which it does on shutdown
        if self.input_tx.send(ping).await.is_err() {
            trace!("LP session keeper: the data plane is gone, ping {seq} to {gateway} dropped");
        }
    }

    fn apply(&mut self, command: KeeperCommand) {
        match command {
            KeeperCommand::Maintain(gateway) => {
                self.maintained
                    .entry(gateway)
                    .or_insert_with(|| KeepaliveState::new(self.config));
            }
            KeeperCommand::Release(gateway) => {
                self.maintained.remove(&gateway);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::lp::data::handler::pipeline::LpOutboundKind;
    use crate::client::lp::data::shared::LpGatewaySession;
    use nym_crypto::asymmetric::ed25519;
    use nym_kkt_ciphersuite::KEM;
    use nym_lp::SessionsMock;

    const INTERVAL: Duration = Duration::from_secs(15);
    const TIMEOUT: Duration = Duration::from_secs(45);

    /// The shortest and furthest a jittered interval can stretch.
    fn shortest_interval() -> Duration {
        INTERVAL.mul_f64(1.0 - JITTER)
    }

    fn longest_interval() -> Duration {
        INTERVAL.mul_f64(1.0 + JITTER)
    }

    fn config() -> LpKeepaliveConfig {
        LpKeepaliveConfig {
            interval: INTERVAL,
            timeout: TIMEOUT,
        }
    }

    fn state() -> KeepaliveState {
        KeepaliveState::new(config())
    }

    fn liveness(index: LpReceiverIndex, last_heard: Instant) -> Option<SessionLiveness> {
        Some(SessionLiveness {
            receiver_index: index,
            last_heard,
        })
    }

    fn is_ping(step: KeepaliveStep) -> bool {
        matches!(step.action, Some(KeepaliveAction::Ping { .. }))
    }

    #[test]
    fn a_new_session_is_pinged_at_once() {
        let mut state = state();
        let now = Instant::now();

        assert!(is_ping(state.next(now, liveness(1, now))));
    }

    #[test]
    fn a_ping_says_when_the_next_one_is_due() {
        let mut state = state();
        let now = Instant::now();

        let step = state.next(now, liveness(1, now));
        assert!(is_ping(step));

        let wake_at = step
            .wake_at
            .expect("a session with a gateway always has a next ping");
        assert!(wake_at >= now + shortest_interval());
        assert!(wake_at <= now + longest_interval());
    }

    #[test]
    fn a_session_hearing_traffic_is_still_pinged_every_interval() {
        let mut state = state();
        let start = Instant::now();
        assert!(is_ping(state.next(start, liveness(1, start))));

        // something arrives every second, for far longer than any interval
        let mut pings = 0;
        for step in 1..=100u32 {
            let now = start + Duration::from_secs(1) * step;
            let step = state.next(now, liveness(1, now));

            match step.action {
                Some(KeepaliveAction::Ping { .. }) => pings += 1,
                None => {}
                Some(action) => panic!("a session that keeps hearing traffic asked for {action:?}"),
            }
            assert!(step.wake_at.is_some_and(|at| at > now));
        }

        // 100s of traffic spans at least five of the longest intervals and at most seven of the
        // shortest
        assert!((5..=7).contains(&pings), "pinged {pings} times");
    }

    #[test]
    fn a_quiet_session_is_pinged_once_per_interval() {
        let mut state = state();
        let heard = Instant::now();
        assert!(is_ping(state.next(heard, liveness(1, heard))));

        // within the shortest interval: nothing to do
        let early = heard + shortest_interval() - Duration::from_millis(1);
        assert_eq!(None, state.next(early, liveness(1, heard)).action);

        // past the longest: pinged again, and then not again straight away
        let late = heard + longest_interval();
        assert!(is_ping(state.next(late, liveness(1, heard))));
        assert_eq!(None, state.next(late, liveness(1, heard)).action);
    }

    #[test]
    fn a_quiet_session_wakes_no_later_than_its_timeout() {
        let mut state = state();
        let heard = Instant::now();
        state.next(heard, liveness(1, heard));

        // pinged here, the next ping would land past the moment the session dies
        let late = heard + TIMEOUT - Duration::from_secs(1);
        let step = state.next(late, liveness(1, heard));
        assert!(step.wake_at.is_some_and(|at| at <= heard + TIMEOUT));
    }

    #[test]
    fn pings_carry_increasing_sequence_numbers() {
        let mut state = state();
        let heard = Instant::now();

        let Some(KeepaliveAction::Ping { seq: first }) =
            state.next(heard, liveness(1, heard)).action
        else {
            panic!("a new session was not pinged");
        };
        let Some(KeepaliveAction::Ping { seq: second }) = state
            .next(heard + longest_interval(), liveness(1, heard))
            .action
        else {
            panic!("a quiet session was not pinged");
        };

        assert!(second > first);
    }

    #[test]
    fn a_session_hearing_traffic_never_dies() {
        let mut state = state();
        let start = Instant::now();

        for step in 0..100u32 {
            let now = start + Duration::from_secs(5) * step;
            assert_ne!(
                Some(KeepaliveAction::Dead),
                state.next(now, liveness(1, now)).action
            );
        }
    }

    #[test]
    fn a_silent_session_dies_at_the_timeout() {
        let mut state = state();
        let heard = Instant::now();
        state.next(heard, liveness(1, heard));

        let before = heard + TIMEOUT - Duration::from_millis(1);
        assert_ne!(
            Some(KeepaliveAction::Dead),
            state.next(before, liveness(1, heard)).action
        );
        assert_eq!(
            KeepaliveStep {
                action: Some(KeepaliveAction::Dead),
                wake_at: None,
            },
            state.next(heard + TIMEOUT, liveness(1, heard))
        );
    }

    #[test]
    fn a_replaced_session_starts_over() {
        let mut state = state();
        let heard = Instant::now();
        state.next(heard, liveness(1, heard));

        // pinged a moment ago on the old one, so it would otherwise wait out the interval
        let now = heard + Duration::from_secs(1);
        assert!(is_ping(state.next(now, liveness(2, now))));
    }

    #[test]
    fn a_gateway_without_a_session_waits_for_one() {
        let mut state = state();
        let now = Instant::now();

        assert_eq!(
            KeepaliveStep {
                action: None,
                wake_at: None,
            },
            state.next(now, None)
        );

        // and pings it as soon as there is one
        assert!(is_ping(state.next(now, liveness(1, now))));
    }

    fn gateway_session(gateway: NodeIdentity, seed: u64, last_heard: Instant) -> LpGatewaySession {
        LpGatewaySession {
            gateway,
            session: SessionsMock::mock_seeded_post_handshake(seed, KEM::MlKem768).initiator,
            data_address: format!("10.0.0.{}:51264", seed + 1).parse().unwrap(),
            last_heard,
        }
    }

    /// A keeper over gateways that each already have a session, and where its pings go.
    fn keeper_over(
        count: usize,
    ) -> (
        LpSessionKeeper,
        LpGatewaySessions,
        Vec<NodeIdentity>,
        mpsc::Receiver<LpOutboundMessage>,
        ShutdownToken,
    ) {
        let sessions = LpGatewaySessions::default();
        let gateways: Vec<NodeIdentity> = (0..count)
            .map(|_| *ed25519::KeyPair::new(&mut rand::rng()).public_key())
            .collect();

        for (i, gateway) in gateways.iter().enumerate() {
            sessions.insert(gateway_session(*gateway, i as u64, Instant::now()));
        }

        let (input_tx, input_rx) = mpsc::channel(16);
        let shutdown = ShutdownToken::new();
        let (keepalive, keeper) = LpKeepalive::new(
            sessions.clone(),
            input_tx,
            ClientAddress::from_bytes([7; ClientAddress::LEN]),
            config(),
            shutdown.clone(),
        );
        tokio::spawn(keepalive.run());

        (keeper, sessions, gateways, input_rx, shutdown)
    }

    /// Every ping the keeper sends within `within`.
    async fn pings_within(
        input_rx: &mut mpsc::Receiver<LpOutboundMessage>,
        within: Duration,
    ) -> Vec<LpOutboundMessage> {
        tokio::time::sleep(within).await;

        let mut pings = Vec::new();
        while let Ok(ping) = input_rx.try_recv() {
            pings.push(ping);
        }
        pings
    }

    #[tokio::test]
    async fn every_maintained_gateway_is_pinged() {
        let (keeper, _sessions, gateways, mut input_rx, shutdown) = keeper_over(2);
        for gateway in &gateways {
            keeper.maintain(*gateway);
        }

        let pings = pings_within(&mut input_rx, Duration::from_millis(200)).await;

        assert_eq!(2, pings.len());
        for gateway in &gateways {
            assert!(pings.iter().any(|ping| ping.gateway == Some(*gateway)));
        }

        for ping in &pings {
            let LpOutboundKind::Ping { sender, .. } = ping.options else {
                panic!(
                    "the keeper sent something other than a ping: {:?}",
                    ping.options
                );
            };
            assert_eq!(ClientAddress::from_bytes([7; ClientAddress::LEN]), sender);
        }

        shutdown.cancel();
    }

    #[tokio::test]
    async fn a_gateway_not_maintained_is_left_alone() {
        let (keeper, _sessions, gateways, mut input_rx, shutdown) = keeper_over(2);
        keeper.maintain(gateways[0]);

        let pings = pings_within(&mut input_rx, Duration::from_millis(200)).await;
        assert_eq!(1, pings.len());
        assert_eq!(Some(gateways[0]), pings[0].gateway);

        shutdown.cancel();
    }

    #[tokio::test]
    async fn a_dead_session_is_removed_from_the_store() {
        let (keeper, sessions, gateways, mut input_rx, shutdown) = keeper_over(1);

        // last heard from longer ago than the timeout allows
        let long_ago = Instant::now() - TIMEOUT - Duration::from_secs(1);
        sessions.insert(gateway_session(gateways[0], 9, long_ago));

        keeper.maintain(gateways[0]);
        tokio::time::sleep(Duration::from_millis(200)).await;

        assert!(sessions.liveness(gateways[0]).is_none());
        assert!(
            pings_within(&mut input_rx, Duration::ZERO).await.is_empty(),
            "a dead session was pinged"
        );

        shutdown.cancel();
    }

    #[tokio::test]
    async fn a_released_gateway_keeps_its_session_and_loses_its_pings() {
        let (keeper, sessions, gateways, mut input_rx, shutdown) = keeper_over(1);
        keeper.maintain(gateways[0]);
        assert_eq!(
            1,
            pings_within(&mut input_rx, Duration::from_millis(200))
                .await
                .len()
        );

        keeper.release(gateways[0]);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(sessions.liveness(gateways[0]).is_some());

        // a new session would be pinged at once, were the gateway still maintained
        sessions.insert(gateway_session(gateways[0], 9, Instant::now()));
        assert!(
            pings_within(&mut input_rx, Duration::from_millis(200))
                .await
                .is_empty()
        );

        shutdown.cancel();
    }
}
