// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

use nym_crypto::asymmetric::ed25519;
use nym_crypto::asymmetric::ed25519::serde_helpers::bs58_ed25519_pubkey;
use nym_crypto::asymmetric::x25519;
use nym_crypto::asymmetric::x25519::serde_helpers::bs58_x25519_pubkey;
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;
use strum::Display;
use time::OffsetDateTime;

/// The pair of mixnet addresses announced by an agent. Depending on the family a tested node was
/// reached over, it sees one or the other as the source of the test traffic, so both are authorised
/// in the network monitors contract.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Copy, Clone, Serialize, Deserialize)]
pub struct AgentMixAddresses {
    /// V4 egress address of the agent node
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub v4: SocketAddr,

    /// V6 egress address of the agent node
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub v6: SocketAddr,
}

impl AgentMixAddresses {
    /// Whether the two addresses are actually one address of each family. `v6` must not hold an
    /// ipv4-mapped address either: nodes canonicalise the authorised agent addresses, so such an
    /// entry would collapse onto the ipv4 one and leave the agent with a single authorised ingress
    /// while both the contract and this orchestrator believe it has two.
    pub fn has_distinct_families(&self) -> bool {
        self.v4.is_ipv4() && self.v6.ip().to_canonical().is_ipv6()
    }

    /// The address a node at `tested_node_address` should send the test packets back to, i.e. the
    /// one of the same family, so that a test run exercises a single family in both directions.
    pub fn matching_family(&self, tested_node_address: SocketAddr) -> SocketAddr {
        if tested_node_address.ip().to_canonical().is_ipv6() {
            self.v6
        } else {
            self.v4
        }
    }
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
/// Body sent by an agent to announce its details to the orchestrator.
/// The orchestrator forwards this information to the smart contract so that
/// network nodes can whitelist connections from known agents.
pub struct AgentAnnounceRequest {
    /// Egress addresses of the agent node
    pub mix_addresses: AgentMixAddresses,

    /// Base-58 encoded noise key of the agent.
    #[serde(with = "bs58_x25519_pubkey")]
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub x25519_noise_key: x25519::PublicKey,

    /// Version of the noise protocol used by the agent.
    pub noise_version: u8,

    /// Base-58 encoded ed25519 identity the agent presents when opening a gateway client session.
    #[serde(with = "bs58_ed25519_pubkey")]
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub ed25519_identity: ed25519::PublicKey,

    /// The [`crate::PROTOCOL_VERSION`] the agent was built with.
    pub protocol_version: u32,
}

/// Confirmation returned to an agent after a successful announcement.
/// Currently empty — exists to give the response an explicit type rather than
/// relying on `Json(())`.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentAnnounceResponse {}

/// Request sent by an agent to ask the orchestrator for work.
/// Identifies the agent so the orchestrator can verify it has been announced.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkAssignmentRequest {
    /// Egress addresses of the agent node
    pub mix_addresses: AgentMixAddresses,

    /// Base-58 encoded noise key of the agent.
    #[serde(with = "bs58_x25519_pubkey")]
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub x25519_noise_key: x25519::PublicKey,

    /// The [`crate::PROTOCOL_VERSION`] the agent was built with.
    pub protocol_version: u32,
}

/// What a test run measures: one probe against one role of a node, so a dual-role node is due
/// separately for the mixnode and the gateway kind of each family.
///
/// Deliberately has no `Default` - the kind decides eligibility, cadence and the expected
/// measurement set, so a silently defaulted value would measure the wrong thing rather than fail.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Display)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum TestKind {
    /// Low-volume delivery-ratio probe of a node's mix forwarding, a wave of targets per assignment.
    MixnodeLiveness,

    /// Two-phase delivery-ratio probe of a gateway's client ingest and delivery, a wave of targets
    /// per assignment.
    GatewayLiveness,

    /// High-volume throughput probe of a node's mix forwarding, one target per assignment.
    MixnodeStress,

    /// The gateway liveness probe at high volume, one target per assignment.
    GatewayStress,
}

/// Response from the orchestrator when an agent requests work.
/// `assignment` is `None` when there is neither a five-hop mixnet run to hand out nor a node due for testing.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkAssignmentResponse {
    pub assignment: Option<WorkAssignment>,
}

/// Work handed to an agent: one-hop test runs of one kind, or a five-hop five-hop mixnet run.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkAssignment {
    OneHopMixnet(OneHopMixnetAssignment),
    FiveHopMixnet(FiveHopMixnetAssignment),
}

/// A five-hop mixnet run: one five-hop liveness session through each of its gateways.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FiveHopMixnetAssignment {
    pub id: i64,

    pub gateways: Vec<FiveHopMixnetGateway>,
}

/// A gateway a five-hop mixnet run's session goes through; the session finds the rest in the topology.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FiveHopMixnetGateway {
    pub node_id: u32,

    #[serde(with = "bs58_ed25519_pubkey")]
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub identity_key: ed25519::PublicKey,
}

/// One-hop mixnet test runs handed to an agent, one variant per [`TestKind`].
///
/// The stress and liveness variants of one role carry the same payload because they are the same
/// probe, differing only in the profile the agent applies, which the agent holds in its own config
/// and selects from the tag. A gateway target additionally carries what is needed to open a client
/// websocket session.
///
/// A stress assignment is ONE target; a liveness assignment is a WAVE the agent probes
/// concurrently, so the lease the orchestrator stamps is bounded by the slowest single target
/// rather than by their sum. A wave holds targets of one kind only, so a dual-role node is
/// assigned each of its liveness kinds separately.
///
/// An assignment with no targets is NOT a valid assignment. "No work" is expressed by an absent
/// assignment on [`WorkAssignmentResponse`], so the orchestrator must not emit an empty wave.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OneHopMixnetAssignment {
    MixnodeStress(Box<MixnetProbeTarget>),
    MixnodeLiveness(Vec<MixnetProbeTarget>),
    GatewayLiveness(Vec<GatewayProbeTarget>),
    GatewayStress(Box<GatewayProbeTarget>),
}

impl OneHopMixnetAssignment {
    /// What this assignment measures. Determines the profile the agent applies, and the kind
    /// recorded against the resulting run.
    pub fn kind(&self) -> TestKind {
        match self {
            OneHopMixnetAssignment::MixnodeLiveness(_) => TestKind::MixnodeLiveness,
            OneHopMixnetAssignment::GatewayLiveness(_) => TestKind::GatewayLiveness,
            OneHopMixnetAssignment::MixnodeStress(_) => TestKind::MixnodeStress,
            OneHopMixnetAssignment::GatewayStress(_) => TestKind::GatewayStress,
        }
    }
}

/// A node to probe over its mixnet listener.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MixnetProbeTarget {
    pub node_id: u32,

    /// The node's ed25519 identity, as bonded in the mixnet contract. Every bonded node has one,
    /// so it is always available regardless of what else the orchestrator has learned about the
    /// node. Carried on every target rather than only where a probe consumes it today: the gateway
    /// probe authenticates the node with it during the client registration handshake, and it is the
    /// key any future signature check over a node's responses would verify against.
    #[serde(with = "bs58_ed25519_pubkey")]
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub identity_key: ed25519::PublicKey,

    /// The address of the node that should be tested, i.e. the one the agent is expected to send
    /// the test packets to. Always one of [`Self::node_ips`] combined with the node's mix port.
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub node_address: SocketAddr,

    /// Every ip address the node has announced. The node isn't guaranteed to send the test packets
    /// back from the address it was reached on (it may be multi-homed, or reached over a different
    /// family than it replies over), so the agent has to accept a return connection from any of
    /// them.
    #[cfg_attr(feature = "openapi", schema(value_type = Vec<String>))]
    pub node_ips: Vec<IpAddr>,

    #[serde(with = "bs58_x25519_pubkey")]
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub noise_key: x25519::PublicKey,

    #[serde(with = "bs58_x25519_pubkey")]
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub sphinx_key: x25519::PublicKey,

    pub key_rotation_id: u32,
}

/// A node to probe as an entry gateway: its mixnet listener for the egress phase, plus the client
/// websocket details for the ingress phase.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GatewayProbeTarget {
    pub mixnet: MixnetProbeTarget,

    /// Port of the node's PLAIN client websocket listener. The session is established against
    /// `ws://<one of the mixnet target's ips>:<this port>`, never an announced hostname or a wss
    /// entry, so that no proxy sits between the agent and the gateway. The identity the handshake
    /// authenticates the gateway against is [`MixnetProbeTarget::identity_key`].
    pub clients_ws_port: u16,
}

/// Round-trip time statistics computed over the test packets received during a run.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LatencyDistribution {
    /// Minimum round-trip time of a test packet.
    #[serde(with = "humantime_serde")]
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub minimum: Duration,

    /// Average round-trip time of a test packet.
    #[serde(with = "humantime_serde")]
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub mean: Duration,

    /// Median round-trip time of a test packet.
    /// For an even number of samples, this is the arithmetic mean of the two middle values.
    #[serde(with = "humantime_serde")]
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub median: Duration,

    /// Maximum round-trip time of a test packet.
    #[serde(with = "humantime_serde")]
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub maximum: Duration,

    /// The standard deviation of the test packets' round-trip times.
    #[serde(with = "humantime_serde")]
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub standard_deviation: Duration,
}

/// Request sent by an agent to submit the result of the work it was assigned.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkResultSubmissionRequest {
    OneHopMixnet(Box<OneHopMixnetResult>),
    FiveHopMixnet(FiveHopMixnetResult),
}

/// One target's result of a one-hop assignment, submitted as soon as that target finishes.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OneHopMixnetResult {
    pub node_id: u32,

    /// The address that was actually tested. A node may announce several addresses and only some
    /// of them may be healthy, so the result is meaningless without knowing which one it refers to.
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub tested_address: SocketAddr,

    pub result: TestRunResult,
}

/// What one run measured, shaped by its kind: one measurement per interface the kind exercises.
///
/// The variant IS the kind, and its fields ARE the interfaces it is expected to produce, so a result
/// can neither omit an interface its kind requires nor carry one it does not, and its kind cannot
/// disagree with what it measured. Each interface is named for the node FUNCTION under measurement
/// rather than a route, because every one traverses the mixnet in some form. A gateway's two are
/// kept apart because averaging them at the agent would make a healthy ingest with a dead delivery
/// indistinguishable from a uniformly half-lossy node.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunMeasurements {
    /// The node forwarding as a mixing hop, measured by the two-hop self-loop through its mixnet
    /// listener.
    MixnodeLiveness {
        mix_forwarding: InterfaceMeasurement,
    },

    /// The node accepting packets from a client session and injecting them into the mixnet, and
    /// taking final-hop packets off the mixnet and delivering them to a client session.
    GatewayLiveness {
        client_ingest: InterfaceMeasurement,
        client_delivery: InterfaceMeasurement,
    },

    /// The node forwarding as a mixing hop under load.
    MixnodeStress {
        mix_forwarding: InterfaceMeasurement,
    },

    /// The node's client ingest and client delivery under load.
    GatewayStress {
        client_ingest: InterfaceMeasurement,
        client_delivery: InterfaceMeasurement,
    },
}

impl RunMeasurements {
    /// The kind these measurements were taken for.
    pub fn kind(&self) -> TestKind {
        match self {
            RunMeasurements::MixnodeLiveness { .. } => TestKind::MixnodeLiveness,
            RunMeasurements::GatewayLiveness { .. } => TestKind::GatewayLiveness,
            RunMeasurements::MixnodeStress { .. } => TestKind::MixnodeStress,
            RunMeasurements::GatewayStress { .. } => TestKind::GatewayStress,
        }
    }

    /// Every measurement the run carries, for a consumer that treats them all alike.
    pub fn all(&self) -> Vec<&InterfaceMeasurement> {
        match self {
            RunMeasurements::MixnodeLiveness { mix_forwarding }
            | RunMeasurements::MixnodeStress { mix_forwarding } => vec![mix_forwarding],
            RunMeasurements::GatewayLiveness {
                client_ingest,
                client_delivery,
            }
            | RunMeasurements::GatewayStress {
                client_ingest,
                client_delivery,
            } => vec![client_ingest, client_delivery],
        }
    }
}

/// The counts and timings gathered against ONE of a node's interfaces.
///
/// Fields are populated incrementally as the test progresses; absent values (`None`) indicate
/// that the corresponding step was not reached or did not produce a result.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InterfaceMeasurement {
    /// Duration of the Noise handshake on the ingress (responder) side, if completed.
    #[serde(default, with = "humantime_serde")]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>))]
    pub ingress_noise_handshake: Option<Duration>,

    /// Duration of the Noise handshake on the egress (initiator) side, if completed.
    #[serde(default, with = "humantime_serde")]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>))]
    pub egress_noise_handshake: Option<Duration>,

    /// The (constant) delay of the sphinx packet set during the test run.
    #[serde(default, with = "humantime_serde")]
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub sphinx_packet_delay: Duration,

    /// Number of sphinx packets successfully sent to the node under test.
    pub packets_sent: usize,

    /// Number of sphinx packets returned by the node and successfully received.
    pub packets_received: usize,

    /// Round-trip time of the very first probe packet, sent in isolation before any load is applied.
    /// Because the node is idle at this point, this value approximates the baseline network latency
    /// to the node without any queuing or processing overhead from the stress test itself.
    /// `None` if the initial probe did not complete successfully.
    #[serde(default, with = "humantime_serde")]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>))]
    pub approximate_latency: Option<Duration>,

    /// RTT statistics computed over all received packets, or `None` if no packets were received.
    pub packets_statistics: Option<LatencyDistribution>,

    /// Whether any packet was received with an ID that had already been seen in this test run.
    /// Duplicates should never occur under normal operation; their presence may indicate a
    /// misbehaving or malicious node replaying packets.
    pub received_duplicates: bool,
}

impl InterfaceMeasurement {
    /// Delivery ratio for this interface, clamped to `[0.0, 1.0]`. A measurement that sent nothing
    /// scores zero rather than being treated as absent: a node that could not be measured must not
    /// score better than one measured as broken.
    pub fn received_ratio(&self) -> f64 {
        if self.packets_sent == 0 {
            return 0.0;
        }
        let received = self.packets_received.min(self.packets_sent);
        received as f64 / self.packets_sent as f64
    }
}

/// Captures the outcome of a single test run against a nym node: the run-level facts plus the
/// measurements its kind defines.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TestRunResult {
    /// Total duration of the test run, including the time it took to establish the connections.
    /// Covers every measurement, since a gateway run holds one session open across both phases.
    #[serde(default, with = "humantime_serde")]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>))]
    pub time_taken: Duration,

    /// Human-readable description of the first error that caused the test to abort if any.
    /// Run-level rather than per-measurement: an aborted run stops the whole test.
    pub error: Option<String>,

    /// What the run measured, which also says which kind it was. A phase that produced nothing is
    /// still reported, as a zeroed measurement, so the denominator downstream stays fixed.
    pub measurements: RunMeasurements,
}

impl TestRunResult {
    /// The kind this run was performed as.
    pub fn kind(&self) -> TestKind {
        self.measurements.kind()
    }
}

/// A five-hop mixnet run's sessions, submitted together once the run ends.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FiveHopMixnetResult {
    pub run_id: i64,

    /// One entry per gateway of the run.
    pub sessions: Vec<FiveHopMixnetSessionSubmission>,
}

/// What became of the five-hop mixnet session through one gateway of a run.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FiveHopMixnetSessionSubmission {
    pub gateway_node_id: u32,

    pub outcome: FiveHopMixnetSessionOutcome,
}

/// A five-hop mixnet session's batch, or why it has none.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FiveHopMixnetSessionOutcome {
    /// The session's records, packed by the route records crate.
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    Batch(#[serde(with = "nym_serde_helpers::base64")] Vec<u8>),

    Error(String),
}

/// Confirmation returned to an agent after a successful result submission.
/// Currently empty — exists to give the response an explicit type rather than
/// relying on `Json(())`.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkResultSubmissionResponse {}

// ------------------------------------------------------------------------
// Response shapes for the read-only results API (`/v1/results/*`). These are
// the public, serialisation-stable types returned to callers; conversion from
// the storage layer's sqlx rows happens in `orchestrator/storage/models.rs`.
// ------------------------------------------------------------------------

pub const PAGINATION_SIZE_DEFAULT: usize = 50;
pub const PAGINATION_SIZE_MAX: usize = 200;
pub const PAGINATION_PAGE_DEFAULT: usize = 0;

/// Query parameters for paginated endpoints. `size` defaults to
/// [`PAGINATION_SIZE_DEFAULT`] and is capped at [`PAGINATION_SIZE_MAX`];
/// `page` defaults to [`PAGINATION_PAGE_DEFAULT`].
#[cfg_attr(feature = "openapi", derive(utoipa::IntoParams))]
#[cfg_attr(feature = "openapi", into_params(parameter_in = Query))]
#[derive(Debug, Copy, Clone, Serialize, Deserialize)]
pub struct Pagination {
    pub per_page: Option<usize>,
    pub page: Option<usize>,
}

impl Default for Pagination {
    fn default() -> Self {
        Self {
            per_page: Some(PAGINATION_SIZE_DEFAULT),
            page: Some(PAGINATION_PAGE_DEFAULT),
        }
    }
}

impl Pagination {
    pub fn new(per_page: Option<usize>, page: Option<usize>) -> Self {
        Self { per_page, page }
    }

    /// Resolved page size — defaults to [`PAGINATION_SIZE_DEFAULT`] when absent
    /// and is capped at [`PAGINATION_SIZE_MAX`].
    pub fn per_page(&self) -> usize {
        self.per_page
            .unwrap_or(PAGINATION_SIZE_DEFAULT)
            .min(PAGINATION_SIZE_MAX)
    }

    /// Resolved page index — defaults to [`PAGINATION_PAGE_DEFAULT`] when absent.
    pub fn page(&self) -> usize {
        self.page.unwrap_or(PAGINATION_PAGE_DEFAULT)
    }

    /// Value to bind to a SQL `LIMIT ?` clause. Equivalent to
    /// [`Self::per_page`] cast to the `i64` sqlx bind type.
    pub fn limit(&self) -> i64 {
        self.per_page() as i64
    }

    /// Value to bind to a SQL `OFFSET ?` clause, i.e. `page * per_page`.
    /// Saturating to avoid overflow on absurdly large `page` values from a client.
    pub fn offset(&self) -> i64 {
        (self.page() as i64).saturating_mul(self.limit())
    }
}

/// Generic wrapper for a single page of results.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct PagedResult<T> {
    pub page: usize,
    pub per_page: usize,
    pub total: usize,
    pub items: Vec<T>,
}

/// A completed test run as exposed by the results API.
///
/// Unlike the agent-facing [`TestRunResult`], this carries the database id,
/// the node that was tested, and the timestamp at which the result was
/// recorded by the orchestrator.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TestRunData {
    /// Database-assigned identifier of the test run.
    pub id: i64,

    /// Node that was tested.
    pub node_id: u32,

    /// The address of that node that was tested.
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub tested_address: SocketAddr,

    /// The agent the run was handed to, by the ipv4 mixnet address it announced. `None` for a run
    /// stored before agents were recorded.
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>))]
    pub agent: Option<SocketAddr>,

    /// When the test run completed and was recorded.
    /// Serialised as an RFC 3339 timestamp string.
    #[serde(with = "time::serde::rfc3339")]
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub test_timestamp: OffsetDateTime,

    /// The test run result itself.
    pub result: TestRunResult,
}

/// Public snapshot of a nym-node as tracked by the orchestrator: its on-chain bond, plus what the
/// node last reported about itself.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NymNodeData {
    pub node_id: u32,

    /// Ed25519 identity key of the node, serialised as a base58 string.
    #[serde(with = "bs58_ed25519_pubkey")]
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub identity_key: ed25519::PublicKey,

    /// When this node was last observed as bonded in the contract.
    #[serde(with = "time::serde::rfc3339")]
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub last_seen_bonded: OffsetDateTime,

    /// `None` until the node has answered a refresh completely, and again once it is no longer
    /// bonded. A node without one is never tested.
    pub description: Option<NymNodeDescriptionData>,
}

/// What a node last reported about itself through its own endpoint.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NymNodeDescriptionData {
    /// Port of the node's mixnet listener, on each of its announced addresses.
    pub mix_port: u16,

    /// Every ip address the node announced, each of which is tested in turn.
    #[cfg_attr(feature = "openapi", schema(value_type = Vec<String>))]
    pub announced_ips: Vec<IpAddr>,

    /// X25519 public key used for Noise handshakes.
    #[serde(with = "bs58_x25519_pubkey")]
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub noise_key: x25519::PublicKey,

    /// Sphinx public key used for packet encryption, and the key rotation epoch it belongs to.
    #[serde(with = "bs58_x25519_pubkey")]
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub sphinx_key: x25519::PublicKey,
    pub key_rotation_id: u32,

    /// The roles the node reports. `gateway_enabled` is the entry-gateway role.
    pub mixnode_enabled: bool,
    pub gateway_enabled: bool,

    /// Port of the node's plain client websocket listener. Present exactly when
    /// `gateway_enabled` is set.
    pub clients_ws_port: Option<u16>,
}

/// Node snapshot paired with its most recent completed run of each kind.
///
/// A field is `None` when the node has never been tested by that kind, or when its most recent
/// run has been evicted by the stale-result sweeper.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NymNodeWithTestRuns {
    pub node: NymNodeData,

    pub latest_mixnode_liveness: Option<TestRunData>,
    pub latest_gateway_liveness: Option<TestRunData>,
    pub latest_mixnode_stress: Option<TestRunData>,
    pub latest_gateway_stress: Option<TestRunData>,
}

/// Marker for a test run that has been handed out to an agent but whose result
/// hasn't been submitted yet. Stripped of test-payload fields because by
/// definition none of them exist yet - what it does carry is what the
/// orchestrator chose when it dispatched the run.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TestRunInProgressData {
    pub node_id: u32,

    /// What this run was dispatched to measure, which for a dual-role node
    /// also says which of its roles.
    pub test_kind: TestKind,

    /// The agent the run was handed to, by the ipv4 mixnet address it announced. `None` for a run
    /// handed out before agents were recorded.
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>))]
    pub agent: Option<SocketAddr>,

    /// When the test run was handed out to an agent. Serialised as an
    /// RFC 3339 timestamp string.
    #[serde(with = "time::serde::rfc3339")]
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub started_at: OffsetDateTime,

    /// When the lease expires and the node is freed for reassignment whether or
    /// not a result ever arrives. A row already past this is waiting on the next
    /// eviction sweep rather than still being worked on, which is what tells a
    /// slow run apart from an abandoned one.
    #[serde(with = "time::serde::rfc3339")]
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub expires_at: OffsetDateTime,
}

/// The evidence behind one kind's aggregate: the value and how many runs it was averaged over.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct KindAggregate {
    /// Mean of the per-run scores in the window, in `[0.0, 1.0]`.
    pub score: f64,

    /// How many runs that mean was taken over, which is the only ground truth about how much
    /// evidence stands behind the score.
    pub samples: u32,
}

/// One node's config score for an epoch, with the subcomponents that produced it.
///
/// Unlike a probe kind's [`KindAggregate`], config score is not a windowed measurement but a
/// snapshot taken as the epoch began, so the parts are carried alongside the number to say WHY it
/// landed where it did: a stale version, unaccepted terms, the wrong binary, or no chain funds.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ConfigScore {
    /// The config score in `[0.0, 1.0]`.
    pub score: f64,

    /// Weighted versions behind the newest version on chain, or `None` when the reported version did
    /// not parse, which forces the score to zero.
    pub versions_behind: Option<u32>,

    /// Whether the node accepted the operator terms and conditions.
    pub accepted_terms_and_conditions: bool,

    /// Whether the node reports running the `nym-node` binary.
    pub runs_nym_node_binary: bool,

    /// Whether the node's cached on-chain balance met the minimum at score time.
    pub has_sufficient_tokens: bool,

    /// Whether the node is a fee-grant grantee, which lets it transact without holding the balance
    /// itself.
    pub is_feegrant_grantee: bool,
}

/// One node's materialised figures for one mixnet epoch: its config score and separate one-hop
/// liveness, stress and five-hop liveness entries.
///
/// An entry with no value is `None` rather than a zero, so an unmeasured node stays
/// distinguishable from one measured at zero. Entries are named fields rather than a map because
/// they do not share one value type: config score carries its own decomposition and five-hop
/// liveness is a bare value, rather than the score-and-count pair the probe kinds use. A new
/// sibling is a new optional field, which is additive.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NodeEpochAggregates {
    pub node_id: u32,

    pub mixnet_epoch: u32,

    /// The config score, or `None` if none was computed for this node in this epoch: the node was not
    /// described as the epoch began, its on-chain standing was not cached yet, or the epoch was
    /// backfilled.
    pub config_score: Option<ConfigScore>,

    /// The one-hop liveness aggregate over the node's mixnode and gateway liveness runs together, not
    /// scaled by five-hop liveness, or `None` if neither kind has a run for this node in the window.
    pub one_hop_liveness: Option<KindAggregate>,

    /// The stress aggregate over the node's mixnode and gateway stress runs together, or `None` if
    /// neither kind has a run for this node in the window.
    pub stress: Option<KindAggregate>,

    /// The five-hop liveness in `[0.0, 1.0]` measured and filed under this epoch, scored from the
    /// five-hop mixnet sessions of the epoch before, never a carried-forward value, or `None` if
    /// none was.
    pub five_hop_liveness: Option<f64>,
}

impl NodeEpochAggregates {
    /// Assembles a node's record from each entry already extracted, each free to be its own type
    /// and sourced from its own place rather than another arm in a loop over one row list.
    pub fn new(
        node_id: u32,
        mixnet_epoch: u32,
        config_score: Option<ConfigScore>,
        one_hop_liveness: Option<KindAggregate>,
        stress: Option<KindAggregate>,
        five_hop_liveness: Option<f64>,
    ) -> Self {
        NodeEpochAggregates {
            node_id,
            mixnet_epoch,
            config_score,
            one_hop_liveness,
            stress,
            five_hop_liveness,
        }
    }
}

/// One five-hop mixnet session of an epoch, as the results API exports it.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FiveHopMixnetSessionData {
    /// The five-hop mixnet run it belonged to.
    pub run_id: i64,

    pub gateway_node_id: u32,

    /// Whether the discard rule kept it for scoring, judged against its run when submitted.
    pub kept: bool,

    /// Its test messages in the order sent.
    pub test_messages: Vec<TestMessageData>,
}

/// One packet's or ack's trip through three mixnodes.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct TestMessageData {
    /// Unix time in milliseconds at which its test packet was sent; an ack's is its packet's.
    pub sent_at_ms: u64,

    /// Node ids of the three mixnodes on its path, in path order.
    pub path: [u32; 3],

    pub came_back: bool,
}

// ------------------------------------------------------------------------
// Response shapes of the public routes, served without a token from memory. The build information
// route returns the existing `BinaryBuildInformationOwned`.
// ------------------------------------------------------------------------

/// Answer of the health route, given with status 200 whenever the orchestrator serves.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Copy, Clone, Serialize, Deserialize)]
pub struct HealthResponse {
    pub status: HealthStatus,

    /// Seconds since the process started.
    pub uptime: u64,

    /// Whether the latest status in the summary says the monitor is running behind, true until the
    /// first telemetry pass completes.
    pub running_behind: bool,
}

/// Whether the orchestrator is up; it does not answer otherwise.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Copy, Clone, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HealthStatus {
    Up,
}

/// The answer of `GET /v1/summary`.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SummaryResponse {
    /// Absent until the first telemetry pass completes.
    pub summary: Option<Summary>,
}

/// The summary the scheduling-telemetry pass rebuilds, each setting beside what it governs.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Summary {
    /// When the telemetry pass built this snapshot.
    #[serde(with = "time::serde::rfc3339")]
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub snapshot_at: OffsetDateTime,

    /// When the process started.
    #[serde(with = "time::serde::rfc3339")]
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub started_at: OffsetDateTime,

    pub status: MonitorStatus,

    pub tests: TestsSummary,

    pub agents: AgentsSummary,

    /// The newest epoch with materialised aggregates, absent until a materialisation pass completes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_materialised_epoch: Option<u32>,

    pub performance_submission: PerformanceSubmissionSummary,

    pub config_score: ConfigScoreSettings,
}

/// Whether the monitor is running behind, with the result of every check that applies.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Copy, Clone, Serialize, Deserialize)]
pub struct MonitorStatus {
    /// True when any check that applies failed.
    pub running_behind: bool,

    pub checks_passed: ChecksPassed,
}

impl MonitorStatus {
    /// The status over `checks_passed`: running behind when any check that applies failed.
    pub fn new(checks_passed: ChecksPassed) -> Self {
        let ChecksPassed {
            agents,
            cadence,
            materialisation,
            submission,
            five_hop_sessions,
        } = checks_passed;
        let all_passed = agents
            && cadence
            && materialisation
            && submission.unwrap_or(true)
            && five_hop_sessions.unwrap_or(true);

        MonitorStatus {
            running_behind: !all_passed,
            checks_passed,
        }
    }
}

/// The checks behind the status, each true when it passed and absent when it does not apply.
///
/// What a reader has to know beside each check: `cadence` looks only at nodes tested at least once,
/// and the never-tested ones are a count of their own; `five_hop_sessions` passes after a restart
/// until the next epoch is scored; `materialisation` and `submission` lag by up to an epoch; no check
/// looks at an individual agent or at the balance.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Copy, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChecksPassed {
    /// Passes when at least one agent is alive: within 30 seconds of its last request for work or
    /// of the end of its lease. A failure means the fleet is gone, so nothing is being tested.
    /// Always present.
    pub agents: bool,

    /// Passes when, for every switched-on test kind, the most overdue node is no more than one test
    /// interval late. A failure means tests are not keeping pace with the population, usually too
    /// few or too slow agents. Always present.
    pub cadence: bool,

    /// Passes when the materialiser completed a pass, filing the epoch's aggregates and config
    /// scores, within the last two epoch lengths. A failure means per-epoch figures have stopped
    /// being produced: passes failing, or the chain unreadable. Always present.
    pub materialisation: bool,

    /// Passes when the newest epoch fully sent to the performance contract is the last materialised
    /// one or the one before. A failure means two epochs in a row went unsent: out of funds,
    /// authorisation revoked, or transactions failing. Absent while submission to the performance
    /// contract is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submission: Option<bool>,

    /// Passes when the epoch scored last kept at least one five-hop session. A failure means
    /// five-hop runs are not happening or are all discarded, for instance no gateway reaches the
    /// bar. Absent while five-hop liveness is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub five_hop_sessions: Option<bool>,
}

/// Every test the monitor runs, with its settings and figures.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Copy, Clone, Serialize, Deserialize)]
pub struct TestsSummary {
    pub mixnode_liveness: TestKindSummary,
    pub gateway_liveness: TestKindSummary,
    pub mixnode_stress: TestKindSummary,
    pub gateway_stress: TestKindSummary,
    pub five_hop_liveness: FiveHopLivenessSummary,
}

/// One one-hop test kind: its settings, its scheduling figures and its last submission.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Copy, Clone, Serialize, Deserialize)]
pub struct TestKindSummary {
    pub enabled: bool,

    /// How often each node is due for this kind.
    #[serde(with = "humantime_serde")]
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub test_interval: Duration,

    /// How far back this kind's aggregate reaches, shared by the two kinds of its probe family.
    #[serde(with = "humantime_serde")]
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub aggregation_window: Duration,

    /// The nodes this kind can test.
    pub population: u32,

    /// The testable nodes this kind holds no result for.
    pub never_tested: u32,

    /// The nodes due for a test and not in flight, absent while the kind is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<u32>,

    /// The test runs handed out and not yet submitted, absent while the kind is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_flight: Option<u32>,

    /// How overdue the most overdue node tested at least once is, absent while the kind is off.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "humantime_serde"
    )]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>))]
    pub head_lateness: Option<Duration>,

    /// Whether the coverage guard omitted this kind from `performance_submission.last_complete_epoch`,
    /// absent while that is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub omitted_from_submission: Option<bool>,
}

/// Five-hop liveness: its settings and the sessions of the epoch scored last.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Copy, Clone, Serialize, Deserialize)]
pub struct FiveHopLivenessSummary {
    pub enabled: bool,

    /// Minimum time between the starts of two submitted five-hop mixnet runs.
    #[serde(with = "humantime_serde")]
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub run_interval: Duration,

    /// Maximum number of gateways a five-hop mixnet run carries.
    pub gateways_per_run: u32,

    /// Bar for a gateway's latest gateway liveness and gateway stress scores.
    pub min_gateway_score: f64,

    /// Share of candidate gateways, in `[0, 1]`, that must reach the minimum for it to be the bar.
    pub min_gateway_share: f64,

    /// The bar when too few candidates reach the minimum.
    pub fallback_min_gateway_score: f64,

    /// Margin, in `[0, 1]`, by which a session's loss rate may exceed its run's other session's.
    pub session_loss_margin: f64,

    /// Rate per epoch at which a carried five-hop liveness fades towards full liveness.
    pub decay_per_epoch: f64,

    /// Sessions kept for scoring in the epoch scored last, absent while five-hop liveness is off or
    /// until an epoch is scored since the process started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept_sessions: Option<u32>,

    /// Sessions discarded in the epoch scored last, absent when `kept_sessions` is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discarded_sessions: Option<u32>,
}

/// The agents alive and what each returned recently.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentsSummary {
    /// The agents within 30 seconds of their last request for work or of the end of their lease.
    pub alive: u32,

    /// One entry per agent that returned a one-hop result in the last hour.
    pub recent_results: Vec<AgentRecentResultsData>,
}

/// The one-hop results one agent returned in the last hour.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Copy, Clone, Serialize, Deserialize)]
pub struct AgentRecentResultsData {
    /// The agent, by the ipv4 mixnet address it announced.
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub agent: SocketAddr,

    pub results: u32,

    /// The results with no packet back on any interface their kind measures.
    pub received_nothing: u32,
}

/// Submission to the performance contract: its settings and the newest epoch fully sent.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Copy, Clone, Serialize, Deserialize)]
pub struct PerformanceSubmissionSummary {
    pub enabled: bool,

    /// Share of a kind's eligible nodes, in `[0, 1]`, that must have an aggregate above zero for
    /// the kind to be submitted.
    pub coverage_threshold: f64,

    /// The newest epoch with nothing left to send, absent while submission is off or until an
    /// epoch is fully sent since the process started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_complete_epoch: Option<u32>,
}

/// The config score's chain standing settings.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigScoreSettings {
    /// Balance a node must hold to count as able to transact, such as `1000000unym`.
    pub minimum_node_balance: String,

    /// Penalty, in `[0, 1]`, for a node that can neither transact nor use a fee grant.
    pub chain_interactions_penalty: f64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addresses(v4: &str, v6: &str) -> AgentMixAddresses {
        AgentMixAddresses {
            v4: v4.parse().unwrap(),
            v6: v6.parse().unwrap(),
        }
    }

    #[test]
    fn a_plain_address_of_each_family_has_distinct_families() {
        assert!(addresses("1.1.1.1:1789", "[aaaa::1]:1789").has_distinct_families());
    }

    #[test]
    fn swapped_or_duplicated_families_do_not() {
        assert!(!addresses("[aaaa::1]:1789", "1.1.1.1:1789").has_distinct_families());
        assert!(!addresses("1.1.1.1:1789", "1.1.1.1:1789").has_distinct_families());
        assert!(!addresses("[aaaa::1]:1789", "[aaaa::1]:1789").has_distinct_families());
    }

    // nodes store the authorised agent addresses under their canonical form, so an ipv4-mapped
    // address in the v6 field collapses onto the v4 one instead of authorising a second ingress
    fn mixnet_target() -> MixnetProbeTarget {
        let mut rng = nym_test_utils::helpers::deterministic_rng();
        let x_key = x25519::PublicKey::from(&x25519::PrivateKey::new(&mut rng));
        MixnetProbeTarget {
            node_id: 42,
            identity_key: *ed25519::KeyPair::new(&mut rng).public_key(),
            node_address: "1.1.1.1:1789".parse().unwrap(),
            node_ips: vec!["1.1.1.1".parse().unwrap(), "aaaa::1".parse().unwrap()],
            noise_key: x_key,
            sphinx_key: x_key,
            key_rotation_id: 7,
        }
    }

    #[test]
    fn a_stress_assignment_round_trips_as_a_single_target() {
        let json = serde_json::to_string(&OneHopMixnetAssignment::MixnodeStress(Box::new(
            mixnet_target(),
        )))
        .unwrap();
        assert!(json.contains(r#"{"mixnode_stress":{"#), "{json}");

        let parsed: OneHopMixnetAssignment = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.kind(), TestKind::MixnodeStress);

        let OneHopMixnetAssignment::MixnodeStress(target) = parsed else {
            panic!("round-tripped into the wrong variant: {json}");
        };
        assert_eq!(target.node_id, 42);
        assert_eq!(target.key_rotation_id, 7);
    }

    // The assignment is EXTERNALLY tagged, which is load-bearing rather than stylistic: a liveness
    // variant carries a WAVE, and serde cannot internally tag a sequence. Switching to
    // `#[serde(tag = ...)]` would compile and then fail at runtime for exactly these variants, so
    // pin that a wave serialises as an array under its tag.
    #[test]
    fn a_liveness_assignment_round_trips_as_a_wave() {
        let wave = vec![mixnet_target(), mixnet_target()];
        let json = serde_json::to_string(&OneHopMixnetAssignment::MixnodeLiveness(wave)).unwrap();
        assert!(json.contains(r#"{"mixnode_liveness":[{"#), "{json}");

        let parsed: OneHopMixnetAssignment = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.kind(), TestKind::MixnodeLiveness);

        let OneHopMixnetAssignment::MixnodeLiveness(wave) = parsed else {
            panic!("round-tripped into the wrong variant: {json}");
        };
        assert_eq!(wave.len(), 2);
    }

    #[test]
    fn a_gateway_wave_keeps_its_nested_mixnet_target_and_ws_port() {
        let wave = vec![GatewayProbeTarget {
            mixnet: mixnet_target(),
            clients_ws_port: 9000,
        }];
        let json = serde_json::to_string(&OneHopMixnetAssignment::GatewayLiveness(wave)).unwrap();
        assert!(json.contains(r#"{"gateway_liveness":[{"#), "{json}");

        let parsed: OneHopMixnetAssignment = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.kind(), TestKind::GatewayLiveness);

        let OneHopMixnetAssignment::GatewayLiveness(wave) = parsed else {
            panic!("round-tripped into the wrong variant: {json}");
        };
        assert_eq!(wave[0].clients_ws_port, 9000);
        // the egress phase targets the node's mixnet listener, so the nested target has to survive
        assert_eq!(wave[0].mixnet.node_id, 42);
        assert_eq!(wave[0].mixnet.key_rotation_id, 7);
    }

    // The two mixnode probes carry the SAME per-target payload and differ only in tag and arity,
    // so nothing in the target itself can tell the agent which profile to apply.
    #[test]
    fn the_tag_is_what_distinguishes_the_two_mixnode_probes() {
        let target_json = serde_json::to_string(&mixnet_target()).unwrap();

        let stress = serde_json::to_string(&OneHopMixnetAssignment::MixnodeStress(Box::new(
            mixnet_target(),
        )))
        .unwrap();
        let liveness = serde_json::to_string(&OneHopMixnetAssignment::MixnodeLiveness(vec![
            mixnet_target(),
        ]))
        .unwrap();

        assert!(stress.contains(&target_json), "{stress}");
        assert!(liveness.contains(&target_json), "{liveness}");
        assert_ne!(stress, liveness);
    }

    // deliberately awkward values: each field gets a distinct one so a transposition is caught, and
    // the durations carry nanosecond remainders because every one of them crosses the wire through
    // `humantime_serde`, where silent precision loss would corrupt the measurement rather than fail
    fn distribution(seed: u64) -> LatencyDistribution {
        LatencyDistribution {
            minimum: Duration::from_nanos(seed * 1_000 + 1),
            mean: Duration::from_nanos(seed * 2_000 + 2),
            median: Duration::from_nanos(seed * 3_000 + 3),
            maximum: Duration::from_nanos(seed * 4_000 + 4),
            standard_deviation: Duration::from_nanos(seed * 5_000 + 5),
        }
    }

    fn measurement(sent: usize, received: usize) -> InterfaceMeasurement {
        InterfaceMeasurement {
            ingress_noise_handshake: Some(Duration::from_micros(1_234)),
            egress_noise_handshake: Some(Duration::from_micros(5_678)),
            sphinx_packet_delay: Duration::from_millis(50),
            packets_sent: sent,
            packets_received: received,
            approximate_latency: Some(Duration::from_nanos(1_500_250)),
            packets_statistics: Some(distribution(1)),
            received_duplicates: false,
        }
    }

    #[test]
    fn a_gateway_liveness_run_round_trips_both_of_its_measurements() {
        let run = TestRunResult {
            time_taken: Duration::from_millis(2_500),
            error: None,
            measurements: RunMeasurements::GatewayLiveness {
                client_ingest: measurement(100, 100),
                client_delivery: measurement(100, 0),
            },
        };

        let json = serde_json::to_string(&run).unwrap();
        let parsed: TestRunResult = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed.kind(), TestKind::GatewayLiveness);

        // the healthy phase must not be readable as the dead one. this is the whole reason the two
        // are kept apart instead of averaged at the agent
        let RunMeasurements::GatewayLiveness {
            client_ingest,
            client_delivery,
        } = &parsed.measurements
        else {
            panic!("round-tripped into the wrong kind: {json}");
        };
        assert_eq!(client_ingest.received_ratio(), 1.0);
        assert_eq!(client_delivery.received_ratio(), 0.0);

        // re-serialising reproduces the bytes, so nothing was dropped, reordered or rounded
        assert_eq!(serde_json::to_string(&parsed).unwrap(), json);
    }

    #[test]
    fn a_single_measurement_run_round_trips_unchanged() {
        let run = TestRunResult {
            time_taken: Duration::from_secs(30),
            error: Some("connection reset".to_string()),
            measurements: RunMeasurements::MixnodeStress {
                mix_forwarding: measurement(10_000, 9_997),
            },
        };

        let json = serde_json::to_string(&run).unwrap();
        let parsed: TestRunResult = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed.kind(), TestKind::MixnodeStress);
        assert_eq!(parsed.time_taken, Duration::from_secs(30));
        assert_eq!(parsed.error.as_deref(), Some("connection reset"));

        let RunMeasurements::MixnodeStress {
            mix_forwarding: measured,
        } = &parsed.measurements
        else {
            panic!("round-tripped into the wrong kind: {json}");
        };
        assert_eq!(measured.packets_sent, 10_000);
        assert_eq!(measured.packets_received, 9_997);
        assert_eq!(
            measured.ingress_noise_handshake,
            Some(Duration::from_micros(1_234))
        );
        assert_eq!(
            measured.egress_noise_handshake,
            Some(Duration::from_micros(5_678))
        );
        assert_eq!(measured.sphinx_packet_delay, Duration::from_millis(50));
        // sub-millisecond value with a nanosecond remainder, intact
        assert_eq!(
            measured.approximate_latency,
            Some(Duration::from_nanos(1_500_250))
        );
        assert_eq!(
            measured.packets_statistics.unwrap().median,
            Duration::from_nanos(3_003)
        );
        assert_eq!(
            measured.packets_statistics.unwrap().standard_deviation,
            Duration::from_nanos(5_005)
        );

        assert_eq!(serde_json::to_string(&parsed).unwrap(), json);
    }

    #[test]
    fn an_ipv4_mapped_v6_address_does_not() {
        assert!(!addresses("1.1.1.1:1789", "[::ffff:1.1.1.1]:1789").has_distinct_families());
        assert!(!addresses("1.1.1.1:1789", "[::ffff:2.2.2.2]:1789").has_distinct_families());
    }
}
