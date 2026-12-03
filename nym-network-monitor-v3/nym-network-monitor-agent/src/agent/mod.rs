// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: GPL-3.0-only

use crate::agent::config::{FiveHopMixnetRunConfig, NodeTesterConfig};
use crate::agent::five_hop_mixnet::five_hop_mixnet_result;
use crate::agent::gateway::wave::GatewayWave;
use crate::agent::helpers::derive_client_identity;
use crate::agent::tested_node::{TestedGatewayDetails, TestedNodeDetails};
use crate::agent::wave::{MixnetWave, ProbeReport};
use anyhow::{Context, bail};
use nym_crypto::asymmetric::{ed25519, x25519};
use nym_http_api_client::HttpClientError;
use nym_network_monitor_orchestrator_requests::PROTOCOL_VERSION;
use nym_network_monitor_orchestrator_requests::client::OrchestratorClient;
use nym_network_monitor_orchestrator_requests::models::{
    AgentAnnounceRequest, AgentMixAddresses, FiveHopMixnetAssignment, GatewayProbeTarget,
    MixnetProbeTarget, OneHopMixnetAssignment, OneHopMixnetResult, TestKind, WorkAssignment,
    WorkAssignmentRequest, WorkResultSubmissionRequest,
};
use nym_network_monitor_route_client::session::{SessionGateway, run_sessions};
use nym_noise::LATEST_NOISE_VERSION;
use nym_sphinx_types::DestinationAddressBytes;
use nym_task::ShutdownToken;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::sleep;
use tracing::{debug, info, warn};

pub(crate) mod config;
pub(crate) mod five_hop_mixnet;
pub(crate) mod gateway;
pub(crate) mod helpers;
pub(crate) mod result;
pub(crate) mod tested_node;
pub(crate) mod tester;
pub(crate) mod wave;

/// How long an idle agent waits before asking for work again.
const IDLE_POLL_INTERVAL: Duration = Duration::from_secs(5);

/// How long the agent waits before repeating a call the orchestrator was away for.
const RETRY_DELAY: Duration = Duration::from_secs(5);

/// How many times a submission is repeated while the orchestrator is away before the result is dropped.
const SUBMISSION_RETRIES: usize = 3;

/// A network monitor agent that receives test assignments from the orchestrator,
/// stress-tests individual nym-nodes, and reports results back.
pub(crate) struct NetworkMonitorAgent {
    /// Tester configuration controlling rates, timeouts, and addressing.
    tester_config: NodeTesterConfig,

    /// What a five-hop mixnet run runs with.
    five_hop_mixnet_run_config: FiveHopMixnetRunConfig,

    /// Client used to communicate with the orchestrator API (port requests, announcements,
    /// work assignments, result submissions).
    orchestrator_client: OrchestratorClient,

    /// The tester's own Noise key pair, used to authenticate the egress connection.
    noise_key: Arc<x25519::KeyPair>,

    /// The ed25519 identity this agent presents when opening a gateway client session, derived from
    /// [`Self::noise_key`]. It is announced on chain, so it must stay stable for as long as the
    /// noise key does.
    ///
    /// Shared rather than owned because a gateway wave registers one session per target, all of them
    /// concurrently and all under this one identity.
    client_identity: Arc<ed25519::KeyPair>,

    /// The agent's ROOT shutdown token, from which every wave and every session derives a child.
    ///
    /// Held here rather than minted where it is used so that one cancel reaches all of them: a wave
    /// runs its targets concurrently, and each gateway target owns a spawned reader that nothing else
    /// has a handle to.
    shutdown: ShutdownToken,
}

impl NetworkMonitorAgent {
    /// Creates a new agent with the given tester configuration, pre-loaded noise key,
    /// and orchestrator client.
    pub(crate) fn new(
        tester_config: NodeTesterConfig,
        five_hop_mixnet_run_config: FiveHopMixnetRunConfig,
        noise_key: Arc<x25519::KeyPair>,
        orchestrator_client: OrchestratorClient,
        shutdown: ShutdownToken,
    ) -> anyhow::Result<Self> {
        let client_identity = Arc::new(derive_client_identity(&noise_key)?);

        Ok(NetworkMonitorAgent {
            tester_config,
            five_hop_mixnet_run_config,
            orchestrator_client,
            noise_key,
            client_identity,
            shutdown,
        })
    }

    /// This agent's client address, which every test packet carries as its sphinx destination and
    /// which a gateway resolves a delivered final-hop packet by.
    ///
    /// Derived from the ANNOUNCED identity, so it is the address a gateway that granted this agent a
    /// session holds a live entry under.
    fn client_address(&self) -> DestinationAddressBytes {
        self.client_identity
            .public_key()
            .derive_destination_address()
    }

    /// The addresses this agent announces to the orchestrator, and thus the ones the nodes it
    /// tests will see its traffic coming from.
    fn mix_addresses(&self) -> AgentMixAddresses {
        AgentMixAddresses {
            v4: self.tester_config.external_mixnet_address_v4,
            v6: self.tester_config.external_mixnet_address_v6,
        }
    }

    /// Waits for `duration`, ending early on the stop signal.
    async fn wait_unless_stopped(&self, duration: Duration) {
        tokio::select! {
            _ = self.shutdown.cancelled() => {}
            _ = sleep(duration) => {}
        }
    }

    /// Announces this agent's details (mixnet address, noise key, protocol version, client identity)
    /// to the orchestrator so they can be registered in the smart contract, repeating the
    /// announcement while the orchestrator is away.
    async fn announce_agent(&self) -> anyhow::Result<()> {
        let request = AgentAnnounceRequest {
            mix_addresses: self.mix_addresses(),
            x25519_noise_key: *self.noise_key.public_key(),
            // we're always using the latest noise version available
            noise_version: LATEST_NOISE_VERSION.into(),
            ed25519_identity: *self.client_identity.public_key(),
            protocol_version: PROTOCOL_VERSION,
        };

        while !self.shutdown.is_cancelled() {
            match self.orchestrator_client.announce_agent(&request).await {
                Ok(_) => return Ok(()),
                Err(err) if is_client_error(&err) => {
                    return Err(err).context("the orchestrator refused the announcement");
                }
                Err(err) => {
                    warn!("the orchestrator is away, announcing again in {RETRY_DELAY:?}: {err}");
                    self.wait_unless_stopped(RETRY_DELAY).await;
                }
            }
        }

        Ok(())
    }

    /// Probes every target of a mixnet wave, submitting each result the moment that target finishes.
    ///
    /// Both mixnode kinds come through here: a stress assignment is a wave of exactly one, so the two
    /// share a path rather than drifting apart. The kind selects the profile and the per-target
    /// deadline, and is echoed onto every result.
    async fn run_mixnet_wave(
        &self,
        kind: TestKind,
        targets: Vec<MixnetProbeTarget>,
    ) -> anyhow::Result<()> {
        let targets = targets
            .into_iter()
            .map(TestedNodeDetails::from_probe_target)
            .collect();

        MixnetWave::new(
            self.tester_config,
            kind,
            self.client_address(),
            self.noise_key.clone(),
            targets,
            self.shutdown.child_token(),
        )?
        .run(|report| self.submit(report))
        .await
    }

    /// Probes every target of a gateway wave, submitting each result as that target finishes.
    ///
    /// A separate path from [`run_mixnet_wave`](Self::run_mixnet_wave) rather than the gateway kinds
    /// flowing through it: the two share a listener and a reporting shape, but a gateway target is a
    /// client session measuring two interfaces where a mixnode target is a Noise connection measuring
    /// one, so folding them together would mean a probe that is two probes behind one name.
    ///
    /// Both gateway kinds come through here, a stress assignment as a wave of exactly one. The kind
    /// selects the profile and the per-target deadline, and is echoed onto every result.
    async fn run_gateway_wave(
        &self,
        kind: TestKind,
        targets: Vec<GatewayProbeTarget>,
    ) -> anyhow::Result<()> {
        let targets = targets
            .into_iter()
            .map(TestedGatewayDetails::from_probe_target)
            .collect();

        GatewayWave::new(
            self.tester_config,
            kind,
            self.client_identity.clone(),
            self.noise_key.clone(),
            targets,
            self.shutdown.child_token(),
        )?
        .run(|report| self.submit(report))
        .await
    }

    /// Runs one session through each gateway of a five-hop mixnet run and submits them together once the run ends.
    async fn run_five_hop_mixnet(&self, assignment: FiveHopMixnetAssignment) {
        let gateways = assignment
            .gateways
            .iter()
            .map(|gateway| SessionGateway {
                node_id: gateway.node_id,
                identity_key: gateway.identity_key,
            })
            .collect();

        let config = &self.five_hop_mixnet_run_config;
        let outcomes = run_sessions(
            &config.session,
            gateways,
            &self.shutdown.child_token(),
            config.timeout,
        )
        .await;

        self.submit_result(WorkResultSubmissionRequest::FiveHopMixnet(
            five_hop_mixnet_result(&assignment, outcomes),
        ))
        .await;
    }

    /// Submits one target's result.
    ///
    /// A node-level failure is submitted even when zeroed: submission is what advances that pairing's
    /// staleness, so withholding it would leave the node maximally overdue and reassigned the moment
    /// its lease expired.
    async fn submit(&self, report: ProbeReport) -> anyhow::Result<()> {
        let ProbeReport {
            node_id,
            tested_address,
            result,
        } = report;

        // every target of an assignment carries one; only the manual `test-node` command probes a
        // node it has no id for, and that path never reaches here
        let Some(node_id) = node_id else {
            bail!("cannot submit a result for {tested_address}: the target carries no node id")
        };

        self.submit_result(WorkResultSubmissionRequest::OneHopMixnet(Box::new(
            OneHopMixnetResult {
                node_id,
                tested_address,
                result: result.into(),
            },
        )))
        .await;
        Ok(())
    }

    /// Submits one result, repeating it a few times while the orchestrator is away; a refused result
    /// is dropped.
    async fn submit_result(&self, request: WorkResultSubmissionRequest) {
        for attempt in 0..=SUBMISSION_RETRIES {
            let Err(err) = self.orchestrator_client.submit_work_result(&request).await else {
                return;
            };

            if is_client_error(&err) {
                warn!("the orchestrator refused the result, dropping it: {err}");
                return;
            }

            if attempt == SUBMISSION_RETRIES {
                warn!("the orchestrator is still away, dropping the result: {err}");
                return;
            }

            warn!(
                "the orchestrator is away, submitting the result again in {RETRY_DELAY:?}: {err}"
            );
            self.wait_unless_stopped(RETRY_DELAY).await;
        }
    }

    /// Asks the orchestrator for work, `None` when it has none.
    async fn request_work_assignment(&self) -> Result<Option<WorkAssignment>, HttpClientError> {
        let request = WorkAssignmentRequest {
            mix_addresses: self.mix_addresses(),
            x25519_noise_key: *self.noise_key.public_key(),
            protocol_version: PROTOCOL_VERSION,
        };

        Ok(self
            .orchestrator_client
            .request_work_assignment(&request)
            .await?
            .assignment)
    }

    /// Executes one assignment, submitting its results as its targets finish.
    async fn perform_work_assignment(&self, work_assignment: WorkAssignment) -> anyhow::Result<()> {
        info!("retrieved the following work assignment: {work_assignment:?}");

        // each kind submits its own results as its targets finish, rather than the results being
        // collected and submitted here: a wave's targets have to release their in-flight locks
        // independently of one another. a five-hop mixnet run submits once, when it ends
        match work_assignment {
            WorkAssignment::OneHopMixnet(OneHopMixnetAssignment::MixnodeStress(target)) => {
                self.run_mixnet_wave(TestKind::MixnodeStress, vec![*target])
                    .await
            }
            WorkAssignment::OneHopMixnet(OneHopMixnetAssignment::MixnodeLiveness(targets)) => {
                self.run_mixnet_wave(TestKind::MixnodeLiveness, targets)
                    .await
            }
            WorkAssignment::OneHopMixnet(OneHopMixnetAssignment::GatewayLiveness(targets)) => {
                self.run_gateway_wave(TestKind::GatewayLiveness, targets)
                    .await
            }
            WorkAssignment::OneHopMixnet(OneHopMixnetAssignment::GatewayStress(target)) => {
                self.run_gateway_wave(TestKind::GatewayStress, vec![*target])
                    .await
            }
            WorkAssignment::FiveHopMixnet(assignment) => {
                self.run_five_hop_mixnet(assignment).await;
                Ok(())
            }
        }
    }

    /// Announces once, then requests and executes assignments until the stop signal.
    pub(crate) async fn run(&self) -> anyhow::Result<()> {
        // 1. announce the agent to the orchestrator, so that it would be registered in the smart
        // contract (if it hasn't been announced before)
        info!("announcing agent information to the orchestrator");
        self.announce_agent().await?;

        // 2. request and execute assignments until the stop signal. checked before every request,
        // since work requested after it would lease targets nobody tests
        while !self.shutdown.is_cancelled() {
            match self.request_work_assignment().await {
                Ok(Some(work_assignment)) => self.perform_work_assignment(work_assignment).await?,
                Ok(None) => {
                    debug!("no work available, asking again in {IDLE_POLL_INTERVAL:?}");
                    self.wait_unless_stopped(IDLE_POLL_INTERVAL).await;
                }
                // a 400 included: an agent the orchestrator no longer knows exits, and the restart's
                // announcement registers it again
                Err(err) if is_client_error(&err) => {
                    return Err(err).context("the orchestrator refused the request for work");
                }
                Err(err) => {
                    warn!(
                        "the orchestrator is away, asking for work again in {RETRY_DELAY:?}: {err}"
                    );
                    self.wait_unless_stopped(RETRY_DELAY).await;
                }
            }
        }

        Ok(())
    }
}

/// Whether the orchestrator refused a call as the agent's fault (a 4xx) rather than being away.
fn is_client_error(err: &HttpClientError) -> bool {
    // the client reports a 404 without its status
    matches!(err, HttpClientError::NotFound { .. })
        || err
            .status_code()
            .is_some_and(|status| status.is_client_error())
}
