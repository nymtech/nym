// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

use crate::mixnet::client_session::GatewaySessionConfig;
use nym_network_monitor_orchestrator_requests::models::{AgentMixAddresses, TestKind};
use nym_network_monitor_route_client::config::RouteSessionConfig;
use std::net::SocketAddr;
use std::num::NonZeroUsize;
use std::time::Duration;

/// How many batches a liveness probe spreads its packets over, which is what makes it paced rather
/// than bursted. Chosen as a count of dispatches rather than a batch size so that the pacing
/// survives the profile's provisional packet count and rate being retuned: at the profile's own
/// values this is five dispatches of ten packets, 200ms apart, across a one second send window.
const LIVENESS_DISPATCHES_PER_PROBE: usize = 5;

/// The sending knobs of ONE test kind's probe.
///
/// The two kinds specify themselves from opposite ends, which is why this is built through
/// constructors rather than by setting fields: a stress test is a RATE held for a DURATION with the
/// packet count falling out of the two, while a liveness probe is a per-target COUNT whose send
/// window falls out of it. Everything downstream reads the resolved values and does not care which
/// end they came from.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ProbeProfile {
    /// Total number of packets the probe intends to send to one target. Reported as the sent count
    /// on success regardless of how many were actually pushed, so a node that applies back-pressure
    /// is penalised rather than flattered.
    pub(crate) expected_packets: usize,

    /// Target rate of packets (per second) sent to ONE target. Deliberately independent of how many
    /// targets a wave carries, so that a node's delivery ratio is comparable between a narrow wave
    /// and a full one.
    pub(crate) target_rate: usize,

    /// How long the probe spends sending, i.e. `expected_packets / target_rate`.
    pub(crate) sending_duration: Duration,

    /// How long to wait for leftover packets once sending has finished.
    pub(crate) waiting_duration: Duration,

    /// Number of packets dispatched in a single batch. Together with [`Self::target_rate`] this
    /// determines the inter-batch interval.
    pub(crate) sending_batch_size: usize,
}

impl ProbeProfile {
    /// The stress profile: send at `target_rate` for `sending_duration`, with the packet count
    /// derived from the two.
    pub(crate) fn stress(
        target_rate: NonZeroUsize,
        sending_duration: Duration,
        waiting_duration: Duration,
        sending_batch_size: NonZeroUsize,
    ) -> Self {
        ProbeProfile {
            expected_packets: (target_rate.get() as f32 * sending_duration.as_secs_f32()).floor()
                as usize,
            target_rate: target_rate.get(),
            sending_duration,
            waiting_duration,
            sending_batch_size: sending_batch_size.get(),
        }
    }

    /// The liveness profile: send exactly `expected_packets` to the target at `target_rate`, with
    /// the send window derived from the two.
    pub(crate) fn liveness(
        expected_packets: NonZeroUsize,
        target_rate: NonZeroUsize,
        waiting_duration: Duration,
    ) -> Self {
        let expected_packets = expected_packets.get();
        let target_rate = target_rate.get();

        ProbeProfile {
            expected_packets,
            target_rate,
            sending_duration: Duration::from_secs_f64(expected_packets as f64 / target_rate as f64),
            waiting_duration,
            // derived, rather than inherited from the stress profile or taken as a knob. the
            // inter-batch interval is batch/rate, so a batch that is large relative to the count
            // collapses the send window into a couple of bursts: the stress batch of 50 at 10
            // packets/second would send 100 packets as two bursts five seconds apart. liveness
            // measures delivery, so putting the target under load is the one thing it must not do.
            // deriving it from the count instead pins the PACING (ten dispatches across the window)
            // rather than a packet count that only holds for today's provisional defaults
            sending_batch_size: (expected_packets / LIVENESS_DISPATCHES_PER_PROBE).max(1),
        }
    }

    /// Time between consecutive batch dispatches needed to sustain [`Self::target_rate`]:
    /// `sending_batch_size / target_rate` seconds.
    pub(crate) fn batch_interval(&self) -> Duration {
        Duration::from_secs_f64(self.sending_batch_size as f64 / self.target_rate as f64)
    }
}

/// Configuration for the [`NodeStressTester`], controlling packet sending behaviour during a test run.
#[derive(Debug, Clone, Copy)]
pub(crate) struct NodeTesterConfig {
    /// The sending knobs applied to a mixnode stress assignment.
    pub(crate) mixnode_stress_profile: ProbeProfile,

    /// The sending knobs applied to each of the two phases of a gateway stress assignment.
    pub(crate) gateway_stress_profile: ProbeProfile,

    /// The sending knobs applied to each target of a liveness assignment.
    pub(crate) liveness_profile: ProbeProfile,

    /// Hard deadline for ONE target of a liveness wave. A wave probes its targets concurrently, so
    /// its duration is bounded by this rather than by the sum over the wave, and it must therefore
    /// sit inside the lease the orchestrator stamped on the whole assignment.
    pub(crate) liveness_per_target_timeout: Duration,

    /// Hard deadline for a mixnode stress probe. Must sit inside the orchestrator's stress lease.
    pub(crate) mixnode_stress_per_target_timeout: Duration,

    /// Hard deadline for a gateway stress probe. Must sit inside the orchestrator's stress lease.
    pub(crate) gateway_stress_per_target_timeout: Duration,

    /// Timeout for opening a gateway's client websocket.
    pub(crate) session_connect_timeout: Duration,

    /// Timeout for negotiating and registering on a gateway client session.
    pub(crate) session_registration_timeout: Duration,

    /// How long the target node should delay the packet (i.e. the sphinx delay)
    pub(crate) packet_delay: Duration,

    /// Timeout for establishing the egress connection to the node under test.
    pub(crate) egress_connection_timeout: Duration,

    /// Timeout for the completing the noise handshake.
    pub(crate) noise_handshake_timeout: Duration,

    /// Whether the agent should reuse the same header for all packets, and consequently replay them.
    pub(crate) reuse_header: bool,

    /// Local socket address the agent binds its mixnet listener on to receive returning packets.
    pub(crate) mixnet_bind_address: SocketAddr,

    /// The ipv4 mixnet address announced in the contract, where the tested nodes will send their packets to.
    pub(crate) external_mixnet_address_v4: SocketAddr,

    /// The ipv6 mixnet address announced in the contract, where the tested nodes will send their packets to.
    pub(crate) external_mixnet_address_v6: SocketAddr,
}

impl NodeTesterConfig {
    /// The sending knobs a probe of this kind applies. Both liveness kinds share one profile.
    ///
    /// Derived from the kind rather than taken alongside it, so the two cannot be set to disagree:
    /// the assignment's kind is the only input, exactly as it is on the wire.
    pub(crate) fn profile_for(&self, kind: TestKind) -> ProbeProfile {
        match kind {
            TestKind::MixnodeLiveness | TestKind::GatewayLiveness => self.liveness_profile,
            TestKind::MixnodeStress => self.mixnode_stress_profile,
            TestKind::GatewayStress => self.gateway_stress_profile,
        }
    }

    /// How long ONE target of a wave of this kind may take before it is cut off.
    ///
    /// A stress test needs one as well: a node exerting TCP back-pressure can stall its batch writes
    /// indefinitely, and a result arriving after the orchestrator's lease is no longer accepted.
    pub(crate) fn per_target_timeout(&self, kind: TestKind) -> Duration {
        match kind {
            TestKind::MixnodeLiveness | TestKind::GatewayLiveness => {
                self.liveness_per_target_timeout
            }
            TestKind::MixnodeStress => self.mixnode_stress_per_target_timeout,
            TestKind::GatewayStress => self.gateway_stress_per_target_timeout,
        }
    }

    /// The timeouts a gateway client session of this kind is held to.
    ///
    /// The receive timeout is the straggler wait of the kind's profile rather than a knob of its own,
    /// so that both of a gateway run's legs wait the same length for a late packet as a mixnode probe
    /// does: the mixnet inbox is built with exactly that value.
    pub(crate) fn gateway_session_config(&self, kind: TestKind) -> GatewaySessionConfig {
        GatewaySessionConfig {
            connect_timeout: self.session_connect_timeout,
            registration_timeout: self.session_registration_timeout,
            receive_timeout: self.profile_for(kind).waiting_duration,
        }
    }

    /// The address the tested node should return the test packets to, encoded as the final hop of
    /// the sphinx route. It follows the family the node itself is being reached over, so that a
    /// test run exercises the same family in both directions rather than measuring the node's
    /// ipv6 ingress and its ipv4 egress.
    pub(crate) fn return_address_for(&self, tested_node_address: SocketAddr) -> SocketAddr {
        self.announced_addresses()
            .matching_family(tested_node_address)
    }

    /// The pair of addresses this agent has announced to the orchestrator.
    pub(crate) fn announced_addresses(&self) -> AgentMixAddresses {
        AgentMixAddresses {
            v4: self.external_mixnet_address_v4,
            v6: self.external_mixnet_address_v6,
        }
    }
}

/// What a five-hop mixnet run runs with.
#[derive(Debug, Clone)]
pub(crate) struct FiveHopMixnetRunConfig {
    /// What each session of the run runs with.
    pub(crate) session: RouteSessionConfig,

    /// Deadline for the whole run, inside the orchestrator's five-hop mixnet run timeout.
    pub(crate) timeout: Duration,
}

#[cfg(test)]
impl NodeTesterConfig {
    /// A config carrying the documented defaults, with every timeout shortened so a test that is
    /// meant to fail fails within a test run rather than within a deployment's patience.
    pub(crate) fn new_test() -> Self {
        // SAFETY: all non-zero literals
        #[allow(clippy::unwrap_used)]
        let nonzero = |value: usize| NonZeroUsize::new(value).unwrap();

        NodeTesterConfig {
            mixnode_stress_profile: ProbeProfile::stress(
                nonzero(1000),
                Duration::from_millis(50),
                Duration::from_millis(50),
                nonzero(50),
            ),
            gateway_stress_profile: ProbeProfile::stress(
                nonzero(200),
                Duration::from_millis(50),
                Duration::from_millis(50),
                nonzero(10),
            ),
            liveness_profile: ProbeProfile::liveness(
                nonzero(4),
                nonzero(50),
                Duration::from_millis(50),
            ),
            liveness_per_target_timeout: Duration::from_secs(5),
            mixnode_stress_per_target_timeout: Duration::from_secs(5),
            gateway_stress_per_target_timeout: Duration::from_secs(5),
            session_connect_timeout: Duration::from_millis(200),
            session_registration_timeout: Duration::from_millis(200),
            packet_delay: Duration::from_millis(1),
            egress_connection_timeout: Duration::from_millis(200),
            noise_handshake_timeout: Duration::from_millis(200),
            reuse_header: true,
            mixnet_bind_address: "127.0.0.1:0".parse().expect("bad test bind address"),
            external_mixnet_address_v4: "127.0.0.1:1789".parse().expect("bad test v4 address"),
            external_mixnet_address_v6: "[::1]:1789".parse().expect("bad test v6 address"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn nonzero(value: usize) -> NonZeroUsize {
        NonZeroUsize::new(value).expect("test used a zero where the type forbids it")
    }

    fn stress(target_rate: usize, sending_duration: Duration, batch_size: usize) -> ProbeProfile {
        ProbeProfile::stress(
            nonzero(target_rate),
            sending_duration,
            Duration::from_secs(5),
            nonzero(batch_size),
        )
    }

    fn liveness(expected_packets: usize, target_rate: usize) -> ProbeProfile {
        ProbeProfile::liveness(
            nonzero(expected_packets),
            nonzero(target_rate),
            Duration::from_secs(5),
        )
    }

    // the stress profile is specified as a rate held for a duration, with the count falling out
    // r[verify nmv3.load-test]
    #[test]
    fn stress_derives_its_packet_count_from_rate_and_duration() {
        let profile = stress(1000, Duration::from_secs(30), 50);
        assert_eq!(profile.expected_packets, 30_000);
        assert_eq!(profile.sending_duration, Duration::from_secs(30));
    }

    #[test]
    fn expected_packets_floors_fractional_result() {
        // 1000 * 0.5s = 500.0 — exact, no rounding needed
        assert_eq!(
            stress(1000, Duration::from_millis(500), 50).expected_packets,
            500
        );
    }

    #[test]
    fn expected_packets_floors_not_rounds() {
        // 3 * 1.5s = 4.5 -> 4, so a fractional product truncates rather than rounding up
        assert_eq!(
            stress(3, Duration::from_millis(1500), 50).expected_packets,
            4
        );
    }

    // the liveness profile inverts it: the count is the knob and the send window derives from it
    #[test]
    fn liveness_derives_its_send_window_from_the_packet_count() {
        let profile = liveness(100, 10);
        assert_eq!(profile.expected_packets, 100);
        assert_eq!(profile.sending_duration, Duration::from_secs(10));
    }

    // r[verify nmv3.load-test]
    #[test]
    fn batch_interval_is_batch_size_over_rate() {
        // 100 packets / 1000 pps = 100ms
        let interval = stress(1000, Duration::from_secs(30), 100).batch_interval();
        assert_eq!(interval, Duration::from_millis(100));
    }

    #[test]
    fn batch_interval_smaller_than_one_ms() {
        // 1 packet / 1000 pps = 1ms
        let interval = stress(1000, Duration::from_secs(30), 1).batch_interval();
        assert_eq!(interval, Duration::from_millis(1));
    }

    // a liveness probe must be PACED rather than bursted: it exists to measure delivery, so putting
    // the target under load is the one thing it must not do. inheriting the stress batch of 50
    // would send all 100 packets as two bursts five seconds apart, since the interval is
    // batch/rate. the batch is therefore derived rather than inherited or configured
    #[test]
    fn a_liveness_probe_is_paced_in_milliseconds_not_seconds() {
        // the profile's own values: 50 packets at 50/s, so five dispatches of ten over one second
        let profile = liveness(50, 50);
        assert_eq!(profile.sending_batch_size, 10);
        assert_eq!(profile.batch_interval(), Duration::from_millis(200));
    }

    // the batch tracks the COUNT rather than being pinned to today's provisional numbers: a fixed
    // batch is what made the stress value wrong here in the first place, and every one of these
    // values is required to be tunable without a code change
    #[test]
    fn the_liveness_batch_tracks_the_packet_count() {
        assert_eq!(liveness(500, 50).sending_batch_size, 100);
        assert_eq!(liveness(30, 10).sending_batch_size, 6);
    }

    // a count smaller than the dispatch target still has to send at least one packet per tick,
    // rather than flooring to a batch of zero and sending nothing at all
    #[test]
    fn a_tiny_liveness_count_still_sends_one_packet_per_tick() {
        let profile = liveness(3, 10);
        assert_eq!(profile.sending_batch_size, 1);
        assert_eq!(profile.batch_interval(), Duration::from_millis(100));
    }
}
