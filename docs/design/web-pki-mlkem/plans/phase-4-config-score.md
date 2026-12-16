# Phase 4: Config Score Penalties for the Gateway TLS Configuration Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The config score checks the TLS configuration of each entry gateway and has four new soft penalties for gateways. The main penalty is for an announced IP address that does not serve a valid, unexpired IP address certificate, for an announced address that does not answer, and for a gateway that announces no WSS port. Two smaller penalties are for a gateway that does not negotiate `X25519MLKEM768` and for a served certificate key type below P-384. The fourth penalty, for a public `ws://` listener, stays. Each penalty starts as a warning only (`0.0`) and rises in announced steps. The breakdown shows every check result, also the hostname certificate result, which has no penalty of its own. The orchestrator reports the share of entry gateways that pass the IP address certificate check, and operators get an ansible setting that stops public `ws://`.

**Architecture:** `nym-config-score` gains four optional inputs and four penalty factors that multiply the score the way `chain_interactions_penalty` does. The network-monitor-v3 orchestrator runs every TLS probe, stores the result in a new capability table next to `node_chain_capability`, and the config-score materialiser reads it from there. The orchestrator already submits its config scores to the performance contract (`nym-network-monitor-v3/nym-network-monitor-orchestrator/src/submission/mod.rs`), and nym-api in contract mode serves the config score from the contract medians (`nym-api/src/node_status_api/cache/contract_annotations.rs`). For the nym-api path that computes the config score itself (`nym-api/src/node_status_api/cache/refresher.rs:440-449`), the orchestrator also sends the probe results to nym-api as a signed batch, next to the liveness and stress batches that `src/orchestrator/result_submitter.rs` already posts. nym-api's own network monitor (`nym-api/src/network_monitor`) gets no TLS check. The penalties are configuration values with a code default of `0.0`; the deployment sets the starting values below. The ansible nym role gets `ws_localhost_only`, which binds the nym-node WebSocket listener to `127.0.0.1:9000` once nginx serves a valid WSS certificate.

**Tech Stack:** Rust (rustls 0.23 on aws-lc-rs, tokio-rustls, tokio-tungstenite, sqlx/SQLite, clap), Ansible, MDX on the Nextra docs site (`documentation/docs`, pnpm).

**Spec:** `docs/design/web-pki-mlkem/2026-12-07-gateway-pq-tls-design.md`, section "Phase 4". Shared names: `docs/design/web-pki-mlkem/plans/README.md`.

Changed on 2026-12-08: phase 2 no longer adds the self-described fields `wss_covered_ips` and `https_port`. The monitor reads the announced `ip_addresses`, `hostname` and `wss_port` from the data it already fetches, and the description table gains no column for covered addresses or an HTTPS port. A gateway that announces `wss_port` must have a certificate that covers every announced address. A certificate for only some of them is the operator's error, and this phase scores it with `uncovered_wss_penalty`.

Changed on 2026-12-08 (final decisions D10, D14, N1, N2, N3):

- D14: the checks are about a valid certificate, not only a present one. For each announced IP address the probe checks a valid, unexpired IP address certificate (trusted chain, the IP address in the SAN, not expired). When the gateway announces a hostname, the probe also checks the hostname certificate. It records the key type of each served certificate and whether `X25519MLKEM768` is offered. An announced address that does not answer counts as no valid certificate. A gateway that announces no WSS port fails the check before phase 5, and cannot be an entry gateway from phase 5.
- N2: the starting penalty values and the steps are in Global Constraints. The `offers_plain_ws` penalty stays.
- N3: the network-monitor-v3 orchestrator runs the checks and sends the results to nym-api. No binary gate: the checks apply to every node that announces the entry gateway role.
- N1: the orchestrator reports the coverage share, the share of entry gateways where the check passes on every announced IP address (Task 3). Phase 5 reads it.
- D10: every node serves the node HTTPS site on `8443`. The HTTPS probe tries `8443`, then `443` for nodes that have not moved yet.

## Global Constraints

- The four penalties have a code default of `0.0`. With all four at zero every node's config score equals its score before this phase.
- Penalty values, starting values (decided 2026-12-08, N2). A penalty `p` multiplies the config score by `1 - p`, and the penalties multiply with each other and with `chain_interactions_penalty`. nym-api multiplies the weighted node performance by the config score (`nym-api/src/node_status_api/cache/refresher.rs:882` on `develop`), so `0.10` off the config score is 10% off the node performance value. The changelog announces each step before it applies.

| Penalty | When the check ships | 4 weeks later | 8 weeks later |
|---|---|---|---|
| `uncovered_wss_penalty` (main: an announced IP address without a valid IP address certificate, an announced address that does not answer, or no WSS port before phase 5) | `0.0`, warning only | `0.10` | `0.25` |
| `no_mlkem_penalty` (no `X25519MLKEM768`) | `0.0`, warning only | `0.025` | `0.0625` |
| `weak_key_penalty` (a served certificate key type below P-384) | `0.0`, warning only | `0.025` | `0.0625` |
| `plain_ws_penalty` (`offers_plain_ws`) | `0.0` | `0.0` | `0.0` |

- The two smaller penalties are one quarter of the main penalty at each step. `plain_ws_penalty` stays `0.0` until a later client release that the changelog names is in wide use, because an older client reaches a gateway without a hostname over `ws://` only. Its value is not set yet, and the changelog announces it before it applies. The hostname certificate result (`hostname_certificate_valid`) is recorded and shown in the breakdown, and it has no penalty of its own in these starting values.
- The checks apply to every node that announces the entry gateway role, with no binary gate. A node without that role has no probe result and gets no penalty.
- The IP address certificate check (`uncovered_wss_address`) runs on each announced IP address. It opens a TLS handshake to the WSS port with the IP address as the certificate name and no SNI, with validation on. The check passes on an address only when the chain is trusted, the IP address is in the SAN and the certificate has not expired. A refused or timed-out connection on an announced address fails the check for that address: an address that does not answer counts as no valid certificate. A gateway that announces no WSS port fails the check before phase 5.
- The hostname certificate check runs when the gateway announces a hostname: a TLS handshake to the WSS port on each announced address with the hostname as SNI and as the certificate name, validation on.
- The key type check records the key type of each certificate the probes receive. A key below P-384 (P-256, or RSA) sets `weak_certificate_key`.
- The ML-KEM probe offers only `X25519MLKEM768`, over TLS 1.3, to the node HTTPS site on port `8443`, then `443`, and to the WSS port. It uses the IP address path on each announced address, and the hostname path too when a hostname is announced. It does not validate certificates, so a certificate fault does not also cost the ML-KEM penalty. A gateway that completes every handshake on the connections it accepts passes. A gateway that fails one, or offers no TLS, gets the penalty.
- The `ws://` probe opens a plain WebSocket connection to the announced `clients_ws_port` on a public address. A gateway that accepts it gets the penalty.
- The orchestrator reports the coverage share: the share of all current entry gateways whose latest IP address certificate check passes on every announced IP address. A gateway without a result, or with a result older than twice the sweep interval, counts as not passing. Above 50%, NymVPN mixnet mode can rely on `wss://<ip>`. At 80% or more for 4 weeks in a row, phase 5 starts (decided 2026-12-08, N1).
- The calculator never contacts a node. Probe results reach it through the capability cache.
- `ws_localhost_only` defaults to `false` in this phase. It binds `ws_bind_address` to `127.0.0.1:9000`, and the nginx WSS proxy points at `127.0.0.1:9000`. It does not depend on the firewall.
- SUPPLIED DURING BUILDING, not in this plan: how often the orchestrator runs the probes, and from how many vantage points. Do not invent them. Everything else that the first version of this plan left open is decided: the penalty values and steps (N2), and the component that runs the probes (N3, the network-monitor-v3 orchestrator).
- Operator docs (Tasks 7, 8, 11, 12 and 13) state the N2 starting values and say that the changelog announces each step before it applies. A release name that is not known yet is written as "a later client release that the changelog names" (or "a later `nym-node` release that the changelog names"). A `ws://` date is written as "not set; the changelog announces it". Task 13 checks that no marker reaches a published file.
- Every Rust task ends with `cargo fmt`, `cargo clippy --all-targets` on the touched crates, the tests, then a commit. Plain commit messages, no trailers, never push.

## Resolved: how the network monitor measures a gateway without public `ws://`

Decision (2026-12-07): the network-monitor-v3 agent connects to gateways over `wss://`, through nginx, and nginx forwards the client address to nym-node. Tasks 9 and 10 implement it. They are in this phase for two reasons: the agent needs the gateway's hostname and WSS port in the orchestrator's description, which Task 2 adds, and `ws_localhost_only` (Task 6) is the first change that closes the agent's old path. Task 6 must not be released before Tasks 9 and 10 are live on the monitor and in a nym-node release.

What the decision changes:

- The agent loses its "no operator proxy in the measurement path" property (`nym-network-monitor-v3/nym-network-monitor-agent/src/mixnet/client_session/mod.rs:50-59`). nginx is now inside the client phase of a gateway liveness run, as it is for every client.
- The gateway does not need the agent's source IP to grant the monitor session. It grants it by the on-chain identity that the registration handshake proves (`gateway/src/node/client_handling/websocket/connection_handler/fresh.rs:476-491`), and that comment forbids the source IP as a ground. The forwarded address therefore serves the handler's `peer_address` (logs and the tracing span), not authorisation.

## Review Focus

1. A gateway with no probe row yet (new bond, or the prober has not run). Expected: no penalty and no deferral of its score. Test in Task 4 (`unprobed_gateway_is_scored_without_tls_penalties`).
2. A gateway that announces no WSS port. Expected: `negotiates_mlkem = false` and `uncovered_wss_address = Some(true)` (the main penalty before phase 5) with no TLS connection attempt. Test in Task 3 (`no_wss_port_fails_the_checks`).
3. The HTTPS port. Expected: the probe tries 8443, then 443, and passes if either completes. Test in Task 3 (`https_port_candidates`).
4. An orchestrator database from before this phase, and an agent or API consumer that reads the stored breakdown. Expected: the migration adds nullable columns and old rows read as `None`. Test in Task 2 (`config_score_row_without_tls_columns_reads_as_none`).
5. A first deploy with `ws_localhost_only=true` before a certificate exists. Expected: the listener stays public, the role says why, and WSS is not lost. Pinned by Task 6, step 5.
6. A client that reaches the public `ws://` port and sends its own `X-Real-IP` header. Expected: nym-node ignores the header, because the TCP peer is not a loopback address. Test in Task 9 (`forwarded_address_is_ignored_from_a_public_peer`).
7. A gateway that announces WSS and serves a certificate the agent does not trust. Expected: the run fails as a measurement, with no fall back to `ws://`. Test in Task 10 (`untrusted_certificate_fails_the_session`).
8. A gateway that announces `wss_port` and has a certificate that covers IPv4 only. Expected: the IP address certificate check sets `uncovered_wss_address = Some(true)`, and a liveness run at the IPv6 address fails as a measurement, because the agent uses `wss://` at every announced address of a gateway that announces WSS. Test in Task 3 (`uncovered_address_is_reported`) and Task 10 (`hostless_gateway_uses_wss_with_the_ip`). The same gateway cannot bind `ws://` to localhost: Task 6 fails the play and names the IPv6 address. Pinned by Task 6, step 7.
9. An announced address that does not answer. Expected: `uncovered_wss_address = Some(true)`: an address that does not answer counts as no valid certificate. Test in Task 3 (`unreachable_address_fails_the_check`). The vantage point question (a prober without an IPv6 route) is part of the open decision on vantage points: until it is made, the orchestrator runs from a host with IPv4 and IPv6.
10. A certificate that is present and not valid: expired, or with a P-256 key. Expected: an expired certificate fails the IP address certificate check, and a P-256 key sets `weak_certificate_key = Some(true)` without failing the coverage check. Tests in Task 3 (`expired_certificate_fails_the_check`, `p256_key_is_reported_as_weak`).
11. A gateway with a valid IP address certificate and a hostname certificate that does not validate. Expected: `uncovered_wss_address = Some(false)`, `hostname_certificate_valid = Some(false)`, and no penalty for the hostname result. Test in Task 3 (`invalid_hostname_certificate_is_recorded`).

## File Structure

- `common/nym-config-score/src/lib.rs`: inputs, penalties, breakdown, tests.
- `nym-network-monitor-v3/nym-network-monitor-orchestrator/migrations/07_gateway_tls_capability.sql` (new).
- `nym-network-monitor-v3/nym-network-monitor-orchestrator/src/orchestrator/gateway_tls_prober.rs` (new): targets, the probes, the `GatewayTlsProber` trait.
- `nym-network-monitor-v3/nym-network-monitor-orchestrator/src/orchestrator/gateway_tls_refresher.rs` (new): the sweep, modelled on `chain_capability_refresher.rs`.
- `.../src/orchestrator/node_refresher.rs`, `.../src/storage/{models.rs,manager.rs,mod.rs}`, `.../src/aggregation/materialiser/{config_score.rs,mod.rs}`, `.../src/orchestrator/{config.rs,mod.rs,result_submitter.rs,prometheus.rs}`, `.../src/cli/{run_orchestrator.rs,env.rs}`, `.../src/http/api/v1/` (the coverage share route, to be written).
- `nym-network-monitor-v3/nym-network-monitor-orchestrator-requests/src/models.rs:682-703` (`ConfigScore`).
- `nym-api/nym-api-requests/src/models/node_status.rs:659-715` (`ConfigScoreV2`), `nym-api/src/node_status_api/cache/config_score.rs`, `nym-api/src/node_status_api/cache/refresher.rs:70,100,440-449`, `nym-api/src/support/config/mod.rs:773,795-800,814`, `common/client-libs/validator-client/src/nym_api/mod.rs:1691-1734` (the submission client methods), and a new nym-api route that accepts the signed gateway TLS batches (to be written; Task 5).
- `ansible/nym-node/roles/nym/defaults/main.yml`, `roles/nym/tasks/config.yml`, `roles/nginx/tasks/templates/wss-config.conf.j2:31`.
- `scripts/nym-node-setup/setup-nginx-proxy-wss.sh`, the WSS proxy block (`proxy_pass http://localhost:9000;` at `:327` on `feature/nginx-mlkem-phase-2-ops`).
- Operator docs, explanation (Task 11): `documentation/docs/.nym-codex/snippets/operators/shared/node-perf-mixnet/gateway-tls-penalties.mdx` (new), `config-score-calculation.mdx` in the same directory, and the two pages that import them, `documentation/docs/content/operators/tokenomics/mixnet-rewards.mdx` and `documentation/docs/content/operators/performance-and-testing/index.mdx`.
- Operator docs, changelog (Tasks 8 and 12): `documentation/docs/content/operators/changelog.mdx` and four new files in `documentation/docs/components/operators/snippets/`: `wss-only-changelog-entry.mdx`, `wss-only-upgrade-manual.mdx`, `wss-only-upgrade-ansible.mdx`, `wss-only-penalty-announcement.mdx`.
- Operator docs, how-to (Task 7): `documentation/docs/.nym-codex/snippets/operators/nodes/nym-node/configuration/proxy-configuration/`, `documentation/docs/content/operators/orchestration/ansible.mdx`.
- `gateway/src/node/client_handling/websocket/listener.rs`, `gateway/src/node/client_handling/websocket/connection_handler/fresh.rs:124,165-180`, `connection_handler/mod.rs:105` (Task 9).
- `nym-network-monitor-v3/nym-network-monitor-orchestrator-requests/src/models.rs:226-236`, `nym-network-monitor-v3/nym-network-monitor-orchestrator/src/storage/models.rs:765`, `nym-network-monitor-v3/nym-network-monitor-agent/src/agent/tested_node.rs:85-108`, `nym-network-monitor-v3/nym-network-monitor-agent/src/mixnet/client_session/mod.rs:46-135` (Task 10).

---

### Task 1: `nym-config-score` inputs and penalties

**Files:**
- Modify: `common/nym-config-score/src/lib.rs:14-122`, tests from `:131`
- Modify (struct literals): `nym-api/src/node_status_api/cache/config_score.rs:14-27`, `nym-network-monitor-v3/nym-network-monitor-orchestrator/src/aggregation/materialiser/config_score.rs:127-132`

**Interfaces:**
- Produces:
  - `NodeConfigInputs::offers_plain_ws: Option<bool>`, `NodeConfigInputs::negotiates_mlkem: Option<bool>`, `NodeConfigInputs::uncovered_wss_address: Option<bool>`, `NodeConfigInputs::weak_certificate_key: Option<bool>` (true when a served certificate key type is below P-384), `NodeConfigInputs::hostname_certificate_valid: Option<bool>` (recorded for the breakdown; no penalty).
  - The same five fields on `ConfigScoreBreakdown`, copied from the inputs.
  - `pub fn with_gateway_tls_penalties(mut self, plain_ws_penalty: f64, no_mlkem_penalty: f64, uncovered_wss_penalty: f64, weak_key_penalty: f64) -> Self` on `ConfigScoreCalculator`. `ConfigScoreCalculator::new` keeps its signature and sets all four to `0.0`.

Scoring rule, inside the existing `Some(reported_version)` branch after the chain penalty: when `offers_plain_ws == Some(true)`, `score *= 1.0 - plain_ws_penalty`; when `negotiates_mlkem == Some(false)`, `score *= 1.0 - no_mlkem_penalty`; when `uncovered_wss_address == Some(true)`, `score *= 1.0 - uncovered_wss_penalty`; when `weak_certificate_key == Some(true)`, `score *= 1.0 - weak_key_penalty`. `hostname_certificate_valid` changes nothing. `None` changes nothing.

- [ ] **Step 1: Write the failing tests.** Add the five new fields as `None` to the eight existing input literals (`common/nym-config-score/src/lib.rs` has eight tests on `develop`), and add a helper `gateway_inputs(ws: Option<bool>, mlkem: Option<bool>) -> NodeConfigInputs` (head version, terms accepted, balance at the minimum, the other new fields `None`). The test penalties `0.1`, `0.3`, `0.5` and `0.05` are arbitrary test values, not the production values.

```rust
#[test]
fn zero_penalties_leave_every_score_unchanged() {
    let calc = calculator(); // penalties default to 0.0
    for (ws, mlkem) in [(Some(true), Some(false)), (Some(false), Some(true)), (None, None)] {
        assert_eq!(calc.score(&gateway_inputs(ws, mlkem)).score, 1.0);
    }
}

#[test]
fn plain_ws_applies_its_penalty() {
    let calc = calculator().with_gateway_tls_penalties(0.1, 0.3, 0.5, 0.05);
    let outcome = calc.score(&gateway_inputs(Some(true), Some(true)));
    assert!((outcome.score - 0.9).abs() < 1e-9);
    assert_eq!(outcome.offers_plain_ws, Some(true));
}

#[test]
fn missing_mlkem_applies_its_penalty() {
    let calc = calculator().with_gateway_tls_penalties(0.1, 0.3, 0.5, 0.05);
    let outcome = calc.score(&gateway_inputs(Some(false), Some(false)));
    assert!((outcome.score - 0.7).abs() < 1e-9);
    assert_eq!(outcome.negotiates_mlkem, Some(false));
}

#[test]
fn both_penalties_multiply_with_the_chain_penalty() {
    let calc = calculator().with_gateway_tls_penalties(0.1, 0.3, 0.5, 0.05);
    let mut inputs = gateway_inputs(Some(true), Some(false));
    inputs.balance = Some(coin(MINIMUM - 1));
    // 1.0 * (1 - 0.2) * (1 - 0.1) * (1 - 0.3)
    assert!((calc.score(&inputs).score - 0.504).abs() < 1e-9);
}

#[test]
fn a_node_without_probe_results_gets_no_tls_penalty() {
    let calc = calculator().with_gateway_tls_penalties(0.1, 0.3, 0.5, 0.05);
    assert_eq!(calc.score(&gateway_inputs(None, None)).score, 1.0);
}

#[test]
fn a_wss_only_mlkem_gateway_gets_no_tls_penalty() {
    let calc = calculator().with_gateway_tls_penalties(0.1, 0.3, 0.5, 0.05);
    assert_eq!(calc.score(&gateway_inputs(Some(false), Some(true))).score, 1.0);
}

#[test]
fn uncovered_wss_address_applies_its_penalty() {
    let calc = calculator().with_gateway_tls_penalties(0.1, 0.3, 0.5, 0.05);
    let mut inputs = gateway_inputs(Some(false), Some(true));
    inputs.uncovered_wss_address = Some(true);
    let outcome = calc.score(&inputs);
    assert!((outcome.score - 0.5).abs() < 1e-9);
    assert_eq!(outcome.uncovered_wss_address, Some(true));
}

#[test]
fn weak_certificate_key_applies_its_penalty() {
    let calc = calculator().with_gateway_tls_penalties(0.1, 0.3, 0.5, 0.05);
    let mut inputs = gateway_inputs(Some(false), Some(true));
    inputs.weak_certificate_key = Some(true);
    let outcome = calc.score(&inputs);
    assert!((outcome.score - 0.95).abs() < 1e-9);
    assert_eq!(outcome.weak_certificate_key, Some(true));
}

#[test]
fn hostname_certificate_result_carries_no_penalty() {
    let calc = calculator().with_gateway_tls_penalties(0.1, 0.3, 0.5, 0.05);
    let mut inputs = gateway_inputs(Some(false), Some(true));
    inputs.hostname_certificate_valid = Some(false);
    let outcome = calc.score(&inputs);
    assert_eq!(outcome.score, 1.0);
    assert_eq!(outcome.hostname_certificate_valid, Some(false));
}
```

- [ ] **Step 2: Run them.** `cargo test -p nym-config-score`. Expected: compile errors.

- [ ] **Step 3: Implement** the fields, the builder method and the rule. In the two caller files add the five new fields as `None` to the literals so the workspace compiles; Tasks 4 and 5 replace them.

- [ ] **Step 4: Run the tests.** Expected: 17 passed (8 existing, 9 new).

- [ ] **Step 5: fmt, clippy, tests, commit**

```bash
cargo fmt -p nym-config-score -p nym-api -p nym-network-monitor-orchestrator
cargo clippy -p nym-config-score -p nym-api -p nym-network-monitor-orchestrator --all-targets -- -D warnings
cargo test -p nym-config-score
git add common/nym-config-score nym-api nym-network-monitor-v3
git commit -m "config-score: optional gateway TLS inputs with penalties that default to zero"
```

### Task 2: Orchestrator storage for probe targets, probe results and the breakdown

**Files:**
- Create: `nym-network-monitor-v3/nym-network-monitor-orchestrator/migrations/07_gateway_tls_capability.sql`
- Modify: `.../src/storage/models.rs:478-520` (`NodeDescription`), `:853` (`ConfigScoreCandidate`), `:885` (`MixnetEpochConfigScore`)
- Modify: `.../src/storage/manager.rs:892` (`store_refresh`), `:2052` (`get_config_score_candidates`), `:2091` and `:2132` (insert and read of `mixnet_epoch_config_score`); `.../src/storage/mod.rs:567-620`. Line numbers are on `develop`.
- Modify: `.../src/orchestrator/node_refresher.rs:140-178`
- Modify: `nym-network-monitor-v3/nym-network-monitor-orchestrator-requests/src/models.rs:682-703`

**Interfaces:**
- Consumes: `WebSockets::wss_port`, `HostInformation::hostname`, and the announced `ip_addresses` the description already holds. No field from phase 2.
- Produces:
  - Columns on `nym_node_description`, all nullable: `hostname TEXT`, `clients_wss_port INTEGER`. Same-named fields on `NodeDescription`. No column for covered addresses or an HTTPS port (changed on 2026-12-08).
  - Table `node_gateway_tls_capability (node_id INTEGER PRIMARY KEY REFERENCES nym_node_bond (node_id) NOT NULL, offers_plain_ws BOOLEAN NOT NULL, negotiates_mlkem BOOLEAN NOT NULL, uncovered_wss_address BOOLEAN NOT NULL, weak_certificate_key BOOLEAN, hostname_certificate_valid BOOLEAN, certificate_key_types TEXT, refreshed_at TIMESTAMP NOT NULL, next_refresh_due_at TIMESTAMP NOT NULL)`. `certificate_key_types` holds the key types the probes saw, for example `P-384` or `P-256,RSA-2048`, for the breakdown and the operator explanation.
  - Table `gateway_tls_coverage (measured_at TIMESTAMP PRIMARY KEY NOT NULL, entry_gateways INTEGER NOT NULL, passing INTEGER NOT NULL)`: one row for each completed sweep, with the number of all current entry gateways (described nodes that report the entry gateway role) and the number whose latest row in `node_gateway_tls_capability` has `uncovered_wss_address = false` (N1). A sweep probes only the gateways that are due, so the counts come from the latest row of each gateway, not from the results of that sweep. A current entry gateway with no row counts as not passing, and so does a gateway whose row is older than twice the interval (changed on 2026-12-10: the first version counted only the gateways probed in the sweep, so a sweep of a small due subset could move the phase 5 gate).
  - Columns on `mixnet_epoch_config_score`, nullable: `offers_plain_ws BOOLEAN`, `negotiates_mlkem BOOLEAN`, `uncovered_wss_address BOOLEAN`, `weak_certificate_key BOOLEAN`, `hostname_certificate_valid BOOLEAN`. Same-named `Option<bool>` fields on `MixnetEpochConfigScore` and on the public `ConfigScore` (`#[serde(default)]`).
  - `pub(crate) struct NodeGatewayTlsCapability { node_id: i64, offers_plain_ws: bool, negotiates_mlkem: bool, uncovered_wss_address: bool, weak_certificate_key: Option<bool>, hostname_certificate_valid: Option<bool>, certificate_key_types: Vec<String>, refreshed_at: OffsetDateTime, next_refresh_due_at: OffsetDateTime }`.
  - `pub(crate) struct GatewayTlsTarget { node_id: i64, announced_ips: Vec<IpAddr>, clients_ws_port: u16, hostname: Option<String>, clients_wss_port: Option<u16> }`.
  - Storage methods: `batch_upsert_node_gateway_tls_capabilities(&self, rows: &[NodeGatewayTlsCapability])`, `get_gateways_awaiting_tls_refresh(&self) -> anyhow::Result<Vec<GatewayTlsTarget>>` (described nodes that report the entry gateway role, with no row or a row past `next_refresh_due_at`; no binary gate), `count_gateway_tls_coverage(&self, fresh_since: OffsetDateTime) -> anyhow::Result<(i64, i64)>` (all current entry gateways, and those whose latest row passes and has `refreshed_at` after `fresh_since`; a gateway with no row does not pass), `insert_gateway_tls_coverage(&self, measured_at, entry_gateways, passing)` and `get_gateway_tls_coverage_since(&self, since: OffsetDateTime) -> anyhow::Result<Vec<GatewayTlsCoverage>>`.
  - `ConfigScoreCandidate` gains `gateway_enabled: bool` and the five probe fields as `Option<bool>`; `get_config_score_candidates` left-joins the new table.

`uncovered_wss_address` is the scored IP address certificate check of the rule "a gateway that announces `wss_port` has a valid certificate for every announced address" (D14). It is true when an announced IP address does not serve a valid, unexpired IP address certificate, when an announced address does not answer, or when the gateway announces no WSS port (before phase 5). `hostname_certificate_valid` is `NULL` when the gateway announces no hostname. `weak_certificate_key` is `NULL` when no handshake completed. The first version of this table had `wss_certificate_valid`, recorded and not scored; `uncovered_wss_address` and `hostname_certificate_valid` replace it.

- [ ] **Step 1: Write the failing tests** in the storage test module of `manager.rs` (`mod tests` from `:2494`, with an in-memory database helper):

- `gateway_tls_capability_round_trips`: upsert one row, read the candidates, assert `offers_plain_ws == Some(true)`, `negotiates_mlkem == Some(false)`, `weak_certificate_key == Some(true)` and `hostname_certificate_valid == Some(false)` for that node and `None` for a second described node with no row.
- `gateway_tls_coverage_round_trips`: insert two coverage rows, read them back in order with `get_gateway_tls_coverage_since`.
- `gateway_tls_coverage_counts_every_entry_gateway`: four described entry gateways and one mixnode; two gateways have a passing row, one has a failing row, one has no row; with `fresh_since` before every row, assert `count_gateway_tls_coverage` returns `(4, 2)`.
- `gateways_awaiting_tls_refresh_skips_mixnodes_and_fresh_rows`: three described nodes (a mixnode, a gateway with a row due tomorrow, a gateway with no row); assert only the third is returned, with its `announced_ips`, `hostname` and `clients_wss_port` as stored.
- `config_score_row_without_tls_columns_reads_as_none`: insert a `MixnetEpochConfigScore` with the five new fields `None`, read it back through `get_mixnet_epoch_config_scores`, assert `None`, and assert `api::ConfigScore::from(row)` has all five `None`.

- [ ] **Step 2: Run them.** `cargo test -p nym-network-monitor-orchestrator -- gateway_tls config_score_row_without`. Expected: compile errors.

- [ ] **Step 3: Write the migration** with the DDL above, in the commented style of `05_config_score.sql`. `build.rs` applies it to the compile-time database on the next build.

- [ ] **Step 4: Implement** the models, queries and conversions. In `node_refresher.rs:148-160` read `wss_port` from the same `websockets` value and the hostname from the host information the refresher already fetched, and replace the comment at `:146-147` that says the wss port is not read.

- [ ] **Step 5: Run the tests.** Expected: PASS.

- [ ] **Step 6: fmt, clippy, tests, commit**

```bash
cargo fmt -p nym-network-monitor-orchestrator -p nym-network-monitor-orchestrator-requests
cargo clippy -p nym-network-monitor-orchestrator -p nym-network-monitor-orchestrator-requests --all-targets -- -D warnings
cargo test -p nym-network-monitor-orchestrator -p nym-network-monitor-orchestrator-requests
git add nym-network-monitor-v3
git commit -m "monitor orchestrator: store gateway TLS probe targets, results and score factors"
```

### Task 3: The probes and the sweep that runs them

**Files:**
- Create: `.../src/orchestrator/gateway_tls_prober.rs`, `.../src/orchestrator/gateway_tls_refresher.rs`
- Modify: `.../src/orchestrator/mod.rs:34` (module list), `:363-368` (next to the chain capability refresher), and the task start block near `:428`; `.../src/orchestrator/prometheus.rs` (the coverage gauge); `.../src/http/api/v1/mod.rs` and a new `.../src/http/api/v1/gateway_tls/mod.rs` (the coverage route)
- Modify: `.../src/orchestrator/config.rs:215-231`, `:379-386`, `:534-538`; `.../src/cli/run_orchestrator.rs:232-254`, `:336-340`; `.../src/cli/env.rs:91-100`
- Modify: `nym-network-monitor-v3/nym-network-monitor-orchestrator/Cargo.toml`

Line numbers are on `develop`.

**Interfaces:**
- Consumes: `GatewayTlsTarget`, `NodeGatewayTlsCapability`, the storage methods (Task 2).
- Produces:
  - `pub(crate) struct GatewayTlsProbeResult { pub offers_plain_ws: bool, pub negotiates_mlkem: bool, pub uncovered_wss_address: bool, pub weak_certificate_key: Option<bool>, pub hostname_certificate_valid: Option<bool>, pub certificate_key_types: Vec<String> }`.
  - `#[async_trait] pub(crate) trait GatewayTlsProber: Send + Sync { async fn probe(&self, target: &GatewayTlsTarget) -> GatewayTlsProbeResult; }`.
  - `pub(crate) struct NetworkGatewayTlsProber { roots: RootCertStore, timeout: Duration }` implementing it.
  - Pure functions: `fn tls_targets(target: &GatewayTlsTarget) -> Vec<TlsTarget>` with `enum TlsTarget { Ip { addr: SocketAddr }, Hostname { addr: SocketAddr, name: ServerName<'static> } }`: one `Ip` entry for each announced address (the address is the certificate name, no SNI), and one `Hostname` entry for each announced address when a hostname is announced (dial the address, the hostname as SNI and certificate name). Empty without `clients_wss_port`. It replaces `tls_server_name` of the first version, which picked the hostname over the IP address. `fn https_port_candidates() -> [u16; 2]` (`[8443, 443]`: every node serves the node HTTPS site on `8443`, and `443` stays for nodes that have not moved yet). `fn key_type_is_weak(key_type: &str) -> bool` (true below P-384: `P-256`, and any RSA key).
  - `fn mlkem_only_client_config() -> Arc<ClientConfig>`: aws-lc-rs default provider with `kx_groups = vec![aws_lc_rs::kx_group::X25519MLKEM768]`, TLS 1.3 only, and a certificate verifier that accepts every certificate (it still checks the handshake signatures). This probe measures the key exchange only; the other checks score the certificates (changed on 2026-12-10).
  - `pub(crate) struct GatewayTlsRefresher<P>` with `new(config: GatewayTlsProbeConfig, prober: P, storage, shutdown_token)` and `run()`, shaped like `ChainCapabilityRefresher`. `GatewayTlsProbeConfig { enabled: bool, ttl: Duration, jitter: Duration, concurrency: NonZeroUsize, timeout: Duration }`. After each sweep it writes one `gateway_tls_coverage` row from `count_gateway_tls_coverage`, over all current entry gateways, with `fresh_since` set to the sweep time minus twice the interval.
  - Coverage share (N1): the route `GET /v1/gateway-tls/coverage` on the orchestrator HTTP API returns `{ "measured_at", "entry_gateways", "passing", "share" }` for the latest sweep and the rows of the last 28 days, and the Prometheus gauge `gateway_tls_coverage_share` holds the latest share. Above `0.5`, NymVPN mixnet mode can rely on `wss://<ip>`. At `0.8` or more for 4 weeks in a row, phase 5 starts. Phase 5 reads this value as "the coverage share that phase 4 reports".
  - Flags: `--gateway-tls-probe-enabled` (env `NYM_NETWORK_MONITOR_GATEWAY_TLS_PROBE_ENABLED`, `action = Set`, default `false`), `--gateway-tls-probe-interval` (env `..._GATEWAY_TLS_PROBE_INTERVAL`), `--gateway-tls-probe-jitter`, `--gateway-tls-probe-concurrency`, `--gateway-tls-probe-timeout`.

This task builds its own ML-KEM-only config and does not need phase 3. Add to the orchestrator manifest: `rustls = { workspace = true, features = ["std", "aws-lc-rs"] }`, `tokio-rustls`, `webpki-roots`, `tokio-tungstenite`, `x509-parser` or the key type from the rustls peer certificate (all workspace where they exist), and dev-dependency `rcgen = "0.13"` (0.13.2 is already in `Cargo.lock`).

Probe rules (decided 2026-12-08, D14). The checks apply to every described node that reports the entry gateway role. There is no binary gate.

- `offers_plain_ws`: for each address in `announced_ips`, a WebSocket client handshake to `ws://{SocketAddr::new(ip, clients_ws_port)}` within `timeout`. True when any completes the upgrade.
- `uncovered_wss_address` (the IP address certificate check): `true` without a WSS port (before phase 5). Otherwise, for each `Ip` entry of `tls_targets`, a TCP connection and a TLS handshake with the IP address as the server name, the unrestricted aws-lc-rs provider and certificate validation on. The address passes only when the chain is trusted, the IP address is in the SAN and the certificate has not expired. `true` when one announced address fails: a failed handshake, a failed validation, a refused connection or a timeout. An address that does not answer counts as no valid certificate. `false` when every announced address passes. A hostname gateway whose certificate has no IP address SANs therefore gets `true`: its clients try `wss://<ip>` first.
- `hostname_certificate_valid`: `None` without a hostname or a WSS port. Otherwise the result of the `Hostname` entries of `tls_targets`: `Some(true)` when each completes with the hostname certificate validated, `Some(false)` when one fails. No penalty.
- `weak_certificate_key`: `None` when no handshake completed. Otherwise `Some(true)` when one certificate that a completed handshake returned has a key type below P-384, else `Some(false)`. `certificate_key_types` lists the key types seen.
- `negotiates_mlkem`: false without a WSS port. Otherwise a TLS handshake with `mlkem_only_client_config` must complete to the WSS port on each entry of `tls_targets`, and one to a port of `https_port_candidates` on each announced address (by hostname too when a hostname is announced). Certificate validation is off for this probe, so an invalid hostname certificate or a missing IP address certificate does not make `negotiates_mlkem` false: the hostname result has no penalty, and `uncovered_wss_address` already scores the IP address certificate. An entry whose TCP connection is refused or times out is left out, because no handshake took place. For a WSS entry `uncovered_wss_address` already counts the address. For an HTTPS entry this is on purpose: HTTPS reachability is not a score input, and a `false` would report a port closed at the provider as missing ML-KEM, which points the operator to the wrong fix (changed on 2026-12-14: the first version gave the WSS reason for both). `true` when at least one handshake completes and no handshake on an accepted connection fails. Changed on 2026-12-10: the first version had certificate validation on, so one cause gave a hostname gateway without an IP address certificate both the main penalty and the ML-KEM penalty.

- [ ] **Step 1: Read the open point.** N3 decided the component: the network-monitor-v3 orchestrator runs the probes and sends the results to nym-api (Task 5). SUPPLIED DURING BUILDING: how often the sweep runs and from how many vantage points. This plan wires the prober into the orchestrator as one sweep from one vantage point, off by default. The interval, jitter, concurrency and timeout flags have no default in this plan: take them from that decision. A stored result can be out of date by up to the interval plus the jitter, for example after the gateway announces a new address, so the interval must stay well below the 4-week window of the coverage gate (24 hours or less). The jitter MUST NOT exceed half the interval, and the orchestrator refuses to start otherwise. The coverage share counts only results younger than twice the interval; an older result stays cached for the score but counts as not passing in the coverage row. Do not delete a row to force a new probe: a gateway without a row has no inputs and so no penalty (decided 2026-12-14). Until it is made, run the sweep from a host with IPv4 and IPv6, because an address that does not answer fails the check.

- [ ] **Step 2: Write the failing tests** in `gateway_tls_prober.rs`. Helpers: `plain_ws_server()` (a `TcpListener` plus `tokio_tungstenite::accept_async`), `tls_server(kx_groups, sans, key, not_after)` (a `tokio_rustls::TlsAcceptor` with an `rcgen` certificate, returning the port and a `RootCertStore` that trusts it), `target(...)` with `announced_ips = [127.0.0.1]`.

| Test | Setup | Assert |
|---|---|---|
| `open_plain_ws_is_reported` | `plain_ws_server` on the ws port | `offers_plain_ws == true` |
| `closed_plain_ws_is_not_reported` | ws port bound then dropped | `offers_plain_ws == false` |
| `mlkem_passes_when_every_handshake_completes` | two `tls_server(aws-lc-rs default groups, IP SAN 127.0.0.1, P-384)`, WSS port announced, HTTPS on the first candidate port | `negotiates_mlkem == true`, `uncovered_wss_address == false`, `weak_certificate_key == Some(false)` |
| `mlkem_fails_against_a_classical_server` | two `tls_server([X25519, SECP384R1])` | `negotiates_mlkem == false`, `uncovered_wss_address == false` |
| `mlkem_passes_when_https_refuses` | WSS server default groups, nothing listens on the HTTPS candidate ports | `negotiates_mlkem == true` |
| `mlkem_fails_when_only_wss_supports_it` | WSS server default groups, HTTPS server classical | `negotiates_mlkem == false` |
| `no_wss_port_fails_the_checks` | no hostname, no WSS port | `negotiates_mlkem == false`, `uncovered_wss_address == true`, `hostname_certificate_valid == None`, no TLS connection attempted, and `tls_targets(&target)` is empty |
| `uncovered_address_is_reported` | `announced_ips = [127.0.0.1, 127.0.0.2]`, WSS server with IP SAN `127.0.0.1` only, listening on both | `uncovered_wss_address == true` |
| `unreachable_address_fails_the_check` | `announced_ips = [127.0.0.1, 192.0.2.1]`, WSS server with IP SAN `127.0.0.1` | `uncovered_wss_address == true` (the first version of this test, `unreachable_address_gives_no_coverage_result`, expected `false`) |
| `untrusted_certificate_fails_the_check` | `tls_server` with aws-lc-rs default groups whose certificate is not in the prober's roots | `uncovered_wss_address == true`, `negotiates_mlkem == true` (the ML-KEM probe does not validate certificates) |
| `expired_certificate_fails_the_check` | `tls_server` with IP SAN `127.0.0.1` and `not_after` in the past | `uncovered_wss_address == true` |
| `p256_key_is_reported_as_weak` | `tls_server` with IP SAN `127.0.0.1` and a P-256 key | `uncovered_wss_address == false`, `weak_certificate_key == Some(true)`, `certificate_key_types == ["P-256"]` |
| `invalid_hostname_certificate_is_recorded` | hostname `gw.example`; the server, with aws-lc-rs default groups, presents a valid IP certificate without SNI and a certificate for `other.example` for SNI `gw.example` | `uncovered_wss_address == false`, `hostname_certificate_valid == Some(false)`, `negotiates_mlkem == true` |
| `https_port_candidates` | none | `[8443, 443]` |
| `probe_checks_the_ip_and_the_hostname` | hostname `gw.example`, `announced_ips = [127.0.0.1]`, WSS port announced | `tls_targets` returns one `Ip` entry for `127.0.0.1` and one `Hostname` entry for `gw.example` at `127.0.0.1` (the first version, `hostname_wins_over_the_ip`, returned the hostname only) |

In `gateway_tls_refresher.rs`, with a mock `GatewayTlsProber` and the in-memory storage: `sweep_stores_a_row_per_due_gateway` (two due gateways, mock returns fixed results, assert two rows with a `next_refresh_due_at` between `ttl` and `ttl + jitter` ahead), `sweep_records_the_coverage_share` (three entry gateways, one due and two with fresh rows; the due gateway and one fresh gateway pass; assert one `gateway_tls_coverage` row with `entry_gateways = 3`, `passing = 2`, so the gateways that the sweep did not probe count too), `coverage_share_skips_results_older_than_twice_the_interval` (two entry gateways with passing rows, one probed less than twice the interval ago and one probed earlier; assert `passing = 1`) and `disabled_sweep_probes_nothing` (`enabled: false`, assert the mock was not called).

In `config.rs`: `jitter_above_half_the_interval_is_refused` (probe enabled, jitter greater than half the interval; assert that validation fails).

- [ ] **Step 3: Run them.** `cargo test -p nym-network-monitor-orchestrator -- gateway_tls_`. Expected: compile errors.

- [ ] **Step 4: Implement** the prober, the refresher, the coverage route and gauge, and the wiring: build `GatewayTlsRefresher` next to `chain_capability_refresher` (`orchestrator/mod.rs:363`) with `NetworkGatewayTlsProber` on the webpki roots, and spawn it with the other tasks. Add the config fields, flags and env constants. Validation in `config.rs`: when enabled, interval and timeout must be set and non-zero, and the jitter must not exceed half the interval.

- [ ] **Step 5: Run the tests.** Expected: PASS.

- [ ] **Step 6: Check against real gateways.** Run the orchestrator against a test network with the probe enabled and four gateways: Debian 13 with an IP certificate and `ws_localhost_only`, Ubuntu 24.04 with a hostname, one hostless gateway without TLS, and one gateway whose certificate has a P-256 key. `sqlite3 <db> 'SELECT node_id, offers_plain_ws, negotiates_mlkem, uncovered_wss_address, weak_certificate_key, hostname_certificate_valid FROM node_gateway_tls_capability'` and `curl -s http://127.0.0.1:<http port>/v1/gateway-tls/coverage`.
Expected rows: `(0, 1, 0, 0, NULL)`; `(1, 0, 1, 0, 1)` when the hostname gateway has no IP certificate yet and `(1, 0, 0, 0, 1)` when it has one; `(1, 0, 1, NULL, NULL)`; and `weak_certificate_key = 1` for the P-256 gateway. The coverage route counts the gateways with `uncovered_wss_address = 0`.

- [ ] **Step 7: fmt, clippy, tests, commit**

```bash
cargo fmt -p nym-network-monitor-orchestrator
cargo clippy -p nym-network-monitor-orchestrator --all-targets -- -D warnings
cargo test -p nym-network-monitor-orchestrator
git add nym-network-monitor-v3 Cargo.lock
git commit -m "monitor orchestrator: probe the gateway TLS configuration and report the coverage share"
```

### Task 4: The materialiser applies the penalties and stores the factors

**Files:**
- Modify: `.../src/aggregation/materialiser/config_score.rs:20-45`, `:74-79`, `:106-147`, tests from `:151`
- Modify: `.../src/aggregation/materialiser/mod.rs:50`, `:121`, `:297`; `.../src/orchestrator/mod.rs:350`; `.../src/orchestrator/config.rs:231`, `:422-427`, `:538`; `.../src/cli/run_orchestrator.rs:251-254`, `:340`; `.../src/cli/env.rs:99-100`

**Interfaces:**
- Consumes: Task 1 (`with_gateway_tls_penalties`), Task 2 (`ConfigScoreCandidate` fields).
- Produces: flags `--plain-ws-penalty` (env `NYM_NETWORK_MONITOR_PLAIN_WS_PENALTY`), `--no-mlkem-penalty` (env `NYM_NETWORK_MONITOR_NO_MLKEM_PENALTY`), `--uncovered-wss-penalty` (env `NYM_NETWORK_MONITOR_UNCOVERED_WSS_PENALTY`) and `--weak-key-penalty` (env `NYM_NETWORK_MONITOR_WEAK_KEY_PENALTY`), all `f64`, `default_value_t = 0.0`, validated to `[0, 1]` like `chain_interactions_penalty` (`config.rs:422`).

- [ ] **Step 1: Write the failing tests** in `materialiser/config_score.rs`, extending the `candidate` helper with `gateway_enabled` and the five probe fields:

- `unprobed_gateway_is_scored_without_tls_penalties`: a gateway candidate with a cached balance and the five probe fields `None`, calculator built with test penalties `0.1`, `0.3`, `0.5` and `0.05`. Assert one score row, `score == 1.0`, `deferred == 0`.
- `probed_gateway_carries_its_factors`: `Some(true)`, `Some(false)`. Assert `score` is `0.63` within `1e-9`, and the row has `offers_plain_ws == Some(true)`, `negotiates_mlkem == Some(false)`.
- `mixnode_never_gets_tls_factors`: `gateway_enabled: false` with stray `Some(true)`, `Some(false)`, `Some(true)` values. Assert `score == 1.0` and the five row fields `None`.
- `default_penalties_reproduce_the_old_scores`: run the existing fixture set through a calculator from `ConfigScoreCalculator::new` only, with probe values set. Assert every score equals the value the existing tests assert.

- [ ] **Step 2: Run them.** `cargo test -p nym-network-monitor-orchestrator materialiser::config_score`. Expected: FAIL.

- [ ] **Step 3: Implement.** `ConfigScoreMaterialiser` holds the four penalties and builds the calculator with `.with_gateway_tls_penalties(..)`. `compute_config_scores` passes the candidate's probe values only when `gateway_enabled`, and copies the breakdown's five fields into the row.

- [ ] **Step 4: Document the deployment values.** Above the four clap arguments in `run_orchestrator.rs` write this comment, and the same in the flag help text: `Default 0.0. The deployment sets the value; the changelog announces each step before it applies.` Write the N2 starting values (Global Constraints) into the deployment configuration of the orchestrator, one step at a time on the announced dates. The code default stays `0.0`.

- [ ] **Step 5: Run the tests.** Expected: PASS, including the unchanged existing tests.

- [ ] **Step 6: fmt, clippy, tests, commit**

```bash
cargo fmt -p nym-network-monitor-orchestrator
cargo clippy -p nym-network-monitor-orchestrator --all-targets -- -D warnings
cargo test -p nym-network-monitor-orchestrator
git add nym-network-monitor-v3
git commit -m "monitor orchestrator: apply the gateway TLS penalties to gateway config scores"
```

### Task 5: nym-api configuration and breakdown output

**Files:**
- Modify: `nym-api/src/support/config/mod.rs:101`, `:773`, `:795-800`, `:814`
- Modify: `nym-api/src/node_status_api/cache/refresher.rs:70`, `:100-103`, `:440-449`
- Modify: `nym-api/src/node_status_api/cache/config_score.rs`, `nym-api/src/node_status_api/cache/contract_annotations.rs`
- Modify: `nym-api/nym-api-requests/src/models/node_status.rs:659-715`, `nym-api/nym-api-requests/src/models/network_monitor.rs` (the batch types, next to `LivenessTestBatchSubmissionContent` at `:251`; the orchestrator imports them through `nym_api_requests::models::v3`)
- Modify: `common/client-libs/validator-client/src/nym_api/mod.rs:1691-1734` (a third submission method), `nym-network-monitor-v3/nym-network-monitor-orchestrator/src/orchestrator/result_submitter.rs` (a third stream)

**Interfaces:**
- Consumes: Task 1, Task 3 (`node_gateway_tls_capability`).
- Produces: config fields `plain_ws_penalty: f64`, `no_mlkem_penalty: f64`, `uncovered_wss_penalty: f64` and `weak_key_penalty: f64` on `PerformanceProviderDebug`, each `#[serde(default)]` (so `0.0`), validated to `[0.0, 1.0]`. `ConfigScoreV2::offers_plain_ws`, `negotiates_mlkem`, `uncovered_wss_address`, `weak_certificate_key` and `hostname_certificate_valid`, each `Option<bool>` with `#[serde(default)]`, filled by `From<ConfigScoreBreakdown>`. `node_config_inputs` gains a third parameter `gateway_tls: Option<GatewayTlsInputs>` with the five probe values.
- Produces (to be written): `GatewayTlsBatchSubmission` and `GatewayTlsResult` in `nym-api-requests` (one result per node: the five values and `refreshed_at`), signed like `LivenessTestBatchSubmission`; a nym-api route that accepts them from an authorised monitor, keeps the latest result per node in memory with a time limit of two probe intervals, and feeds `node_config_inputs`; `NymApiClientExt::submit_gateway_tls_results`; a third stream in `ResultSubmitter` with its own watermark row.

Facts about nym-api that the design does not state:

- `GET /v1/status/config-score-details` (`nym-api/src/node_status_api/handlers/mod.rs:54`) returns the contract's scoring parameters and the version history. It has no per-node factors. The per-node breakdown is `ConfigScoreV2` inside the node annotations, and that is where the factors go.
- nym-api has two config score paths. In contract mode it serves the config score that orchestrators submit to the performance contract (`nym-api/src/node_status_api/cache/contract_annotations.rs`, from the orchestrator's `src/submission/mod.rs`), so the orchestrator's TLS penalties reach it with no other change; the breakdown there is inferred from the score, so nym-api shows its latest probe results next to it, as current values with their time (Step 1). The other path computes the config score in nym-api (`refresher.rs:440-449`), and its capability cache (`refresher.rs:119-180`) holds only balance and feegrant, which nym-api queries from the chain itself. That path needs the probe results from the orchestrator.

- [ ] **Step 1: Wire the probe results into nym-api (decided 2026-12-08, N3).** The network-monitor-v3 orchestrator runs the TLS checks and sends the results to nym-api. nym-api's own network monitor (`nym-api/src/network_monitor`) gets no TLS check. Add the batch types, the route and the third `ResultSubmitter` stream of the Interfaces. A node with no fresh result has `gateway_tls: None` and no TLS penalty. Before a penalty rises above zero, check that nym-api holds results for the entry gateways, or its score and the orchestrator's score differ for the same node. Write this as a comment at the call site in `refresher.rs`. In contract mode (`contract_annotations.rs`) the score stays the contract value of a committed epoch, and the latest probe can be newer than that epoch. So nym-api does not put the probe values into the five `ConfigScoreV2` breakdown fields, which stay `None` there. It adds them as a separate field of the node annotation, `latest_gateway_tls: Option<GatewayTlsResult>` (the five values and `refreshed_at`), from the same stored results. Operators then see the current state of each check and its time, and can tell it apart from the epoch the score comes from. A node with no fresh result has `None` (decided 2026-12-14, review of #7500).

- [ ] **Step 2: Check who reads `ConfigScoreV2` with bincode.**

Run: `git grep -n "ConfigScoreV2\|NodeAnnotationV2\|AnnotationResponseV2" -- '*.rs' | grep -v '^nym-api/'`
Expected: `tools/ts-rs-cli` and JSON consumers only. If a client fetches annotations with `output=bincode`, stop and report: a new field then needs a `ConfigScoreV3`.

- [ ] **Step 3: Write the failing tests.** In `nym-api/nym-api-requests/src/models/node_status.rs`: `config_score_v2_without_tls_fields_deserialises` (JSON of a `ConfigScoreV2` without the five keys parses, all `None`) and `breakdown_tls_factors_reach_config_score_v2` (a `ConfigScoreBreakdown` with the five values set converts with the same values). In `nym-api/src/node_status_api/cache/config_score.rs`: `gateway_tls_none_gives_inputs_none` and `gateway_tls_some_gives_inputs_some` on `node_config_inputs` with `mock_nym_node_description(1)`. In `nym-api/src/node_status_api/cache/contract_annotations.rs`: `contract_mode_annotation_has_the_latest_probe_result` (a stored result fills `latest_gateway_tls` with its `refreshed_at`, the five breakdown fields stay `None`, and the score is the contract value) and `contract_mode_annotation_without_a_result_has_no_probe_result`. In `nym-api/src/support/config/mod.rs`: `tls_penalties_default_to_zero_and_reject_out_of_range` (a debug section without the keys parses to `0.0`; `1.5` fails `validate()`). For the submission: `gateway_tls_batch_from_an_unauthorised_signer_is_rejected` and `stale_gateway_tls_result_is_ignored` next to the existing liveness submission tests, and `gateway_tls_stream_advances_its_watermark` in `result_submitter.rs`.

- [ ] **Step 4: Run them.** `cargo test -p nym-api-requests -- config_score_v2 breakdown_tls && cargo test -p nym-api -- gateway_tls tls_penalties contract_mode_annotation && cargo test -p nym-network-monitor-orchestrator -- gateway_tls_stream`. Expected: compile errors.

- [ ] **Step 5: Implement.** The refresher builds its calculator (`refresher.rs:444`) with `.with_gateway_tls_penalties(self.config.plain_ws_penalty, self.config.no_mlkem_penalty, self.config.uncovered_wss_penalty, self.config.weak_key_penalty)`. Regenerate the TypeScript type: `cargo run -p ts-rs-cli` (see `tools/ts-rs-cli/src/main.rs:195`).

- [ ] **Step 6: Run the tests, then fmt, clippy, commit**

```bash
cargo fmt -p nym-api -p nym-api-requests
cargo clippy -p nym-api -p nym-api-requests --all-targets -- -D warnings
cargo test -p nym-api -p nym-api-requests
git add nym-api ts-packages common/client-libs/validator-client nym-network-monitor-v3
git commit -m "nym-api: gateway TLS results from the orchestrator, penalties that default to zero, and their factors"
```

### Task 6: Ansible setting that binds `ws://` to localhost

**Files:**
- Modify: `ansible/nym-node/roles/nym/defaults/main.yml`, `roles/nym/tasks/config.yml:13-41` ("Initialize nym node", on `feature/nginx-mlkem-phase-2-ops`)
- Modify: `ansible/nym-node/roles/nginx/tasks/templates/wss-config.conf.j2:31`
- Modify: `ansible/nym-node/playbooks/inventory/all`, `playbooks/group_vars/all.yml`

**Interfaces:**
- Consumes: `hostname`, `public_ip`, `wss_port`; the nym-node flag `--entry-bind-address` (`nym-node/src/cli/helpers.rs:449-456`).
- Consumes also: `ip_cert_addresses`, `ip_cert_covered` (phase 2; named `wss_covered_ips` before 2026-12-08).
- Produces: variable `ws_localhost_only` (default `false`); fact `ws_bind_address`, `127.0.0.1:9000` or `[::]:9000`; fact `ws_uncovered_addresses` (list).

- [ ] **Step 1: Confirm the gate.** Tasks 9 and 10 must be released first: the monitor agents run the `wss://` session, and the `nym-node` version this role installs reads `X-Real-IP`. Check on a test gateway that an epoch of gateway liveness runs passes over `wss://` before you continue.

- [ ] **Step 2: Point the proxy at IPv4 localhost.** In `wss-config.conf.j2:31`, `proxy_pass http://localhost:9000;` becomes `proxy_pass http://127.0.0.1:9000;`. This is unconditional: the default `[::]:9000` listener also accepts IPv4 on localhost.

- [ ] **Step 3: Add the setting.** `ws_localhost_only: false` in the role defaults, with a comment that it cuts off clients that reach this gateway over `ws://`. In `config.yml`, before "Initialize nym node":

1. `when: ws_localhost_only`: check that nginx serves a valid WSS certificate, from the host itself: `openssl s_client -connect 127.0.0.1:{{ wss_port }} -verify_return_error` plus `-servername {{ hostname }} -verify_hostname {{ hostname }}` with a hostname, or `-verify_ip {{ public_ip }}` without one; `stdin: ""`, `changed_when: false`, `failed_when: false`, register `wss_cert_check`. A TLS handshake does not prove that nginx can proxy a WebSocket upgrade to `nym-node`, so the same item also sends an upgrade request through nginx: `curl --http1.1 -sk -o /dev/null -w '%{http_code}' -H 'Connection: Upgrade' -H 'Upgrade: websocket' -H 'Sec-WebSocket-Version: 13' -H 'Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==' --resolve <name>:{{ wss_port }}:127.0.0.1 https://<name>:{{ wss_port }}/`, where `<name>` is the hostname or the public IP address, and IPv6 goes in brackets. Register `wss_upgrade_check`. The check passes only when `wss_cert_check.rc == 0` and the status is `101`.
2. When `ws_localhost_only` and the check of item 1 passed: `set_fact: ws_uncovered_addresses` to the announced addresses (`public_ip`, and `public_ipv6` when set) that are not in `ip_cert_covered`. This holds with a hostname too: clients try `wss://<ip>` first on every gateway that announces WSS (changed on 2026-12-08). When the list is not empty, `fail`: `ws_localhost_only is set, but the IP address certificate does not cover {{ ws_uncovered_addresses | join(', ') }}. With ws:// on localhost no client or monitor can reach that address. Open tcp/80 on it and run the playbook again to get a certificate that covers it, or remove it from the announced addresses.` Read `ip_cert_covered` from the certificate nginx serves (the phase 2 fact, or the SANs of the served IP certificate when the nginx role did not run in this play). Phase 2 already fails the play in this case; this check covers a run with `-t nym` only. On a gateway that is already on localhost, a full play fails here before the `nginx` role can order the larger certificate, so the message ends with: `If the nginx role has not run yet, run the play with -t nginx first.`
3. `set_fact: ws_bind_address`, `127.0.0.1:9000` when `ws_localhost_only` and the check of item 1 passed (`wss_cert_check.rc == 0` and status `101`), else `[::]:9000`.
4. `debug`, when `ws_localhost_only` and the check of item 1 failed: `ws_localhost_only is set, but nginx does not serve a valid WSS certificate on port {{ wss_port }} yet. The ws:// listener stays public. Run the playbook again after the certificate is issued.`

5. After the `nym-node` restart, when `ws_bind_address` is `127.0.0.1:9000`: repeat the upgrade request of item 1, because the check before the change does not prove the path after `nym-node` moves to `127.0.0.1:9000`. When it does not return `101`, set `ws_bind_address` back to `[::]:9000`, run `nym-node run ... --entry-bind-address '[::]:9000'` again, restart `nym-node`, and fail the host with `The WebSocket upgrade through nginx failed after the move to 127.0.0.1:9000. The ws:// listener is public again.`

Add `--entry-bind-address {{ ws_bind_address }}` to the `nym-node run` command. The UFW rule for port 9000 (`roles/nym/defaults/main.yml:35` on `feature/nginx-mlkem-phase-2-ops`) stays: nothing listens on the public address, and the setting must work the same on hosts where NTM owns the firewall.

- [ ] **Step 4: Deploy with the setting on a gateway that has a certificate**

Run: `ansible-playbook playbooks/deploy.yml -i tests/inventory.local -e ws_localhost_only=true --limit <host>`, then on the host `ss -ltnH 'sport = :9000'`, and from another machine `curl -s -m 5 -o /dev/null -w '%{http_code}' http://<ip>:9000/` and `tests/acceptance/phase2.sh` (or `phase1.sh` for a hostname host).
Expected: `ss` shows `127.0.0.1:9000` only; curl prints `000`; the WSS checks pass; a client connects over `wss://`.

- [ ] **Step 5: First deploy without a certificate.** Fresh host, `ws_localhost_only=true`.
Expected: the step 3 message, `ss` shows `*:9000` or `[::]:9000`. A second run binds `127.0.0.1:9000`.

- [ ] **Step 6: Turn it off again.** Deploy with `ws_localhost_only=false`. Expected: `[::]:9000`.

- [ ] **Step 7: Uncovered address.** On the phase 2 fallback host (no hostname, IPv4-only certificate, `public_ipv6` set), deploy with `-e ws_localhost_only=true`.
Expected: the play fails at the `fail` task, the message names the IPv6 address, and `ss -ltnH 'sport = :9000'` still shows the public listener. Then remove `public_ipv6` from the inventory and deploy again. Expected: the play passes and the listener is on `127.0.0.1:9000`. Add both cases to `tests/acceptance/phase4.sh` if the role has one by then, or record the output in the commit message.

- [ ] **Step 8: Commit**

```bash
git add ansible/nym-node
git commit -m "ansible: opt-in setting that binds the ws listener to localhost"
```

### Task 7: Docs and `scripts/nym-node-setup`

**Files:**
- Modify: `scripts/nym-node-setup/setup-nginx-proxy-wss.sh:327`, `scripts/nym-node-setup/nym-node-install.sh` (line numbers on `feature/nginx-mlkem-phase-2-ops`, where #7502 has removed the `WSS_FLAGS` block of the install script)
- Modify: `documentation/docs/.nym-codex/snippets/operators/nodes/nym-node/configuration/proxy-configuration/create-the-nginx-wss-configuration-file.mdx:49` and `nym-node-configuration.mdx` in the same directory (the text of `proxy-configuration.mdx` is in these snippets; `documentation/docs/.nym-codex/README.md` says to edit the snippet, not the page)
- Modify: `documentation/docs/content/operators/orchestration/ansible.mdx`

The explanation of the penalties is Task 11, not this task.

- [ ] **Step 1: Scripts.** `proxy_pass http://127.0.0.1:9000;` in the WSS vhost. `nym-node-install.sh` reads `WS_LOCALHOST_ONLY` from the environment (default `false`). When it is `true`, it runs the certificate and upgrade check of Task 6, item 1 (`openssl s_client` to `127.0.0.1:9001` with `-verify_hostname` or `-verify_ip`, then the `curl` upgrade request) and passes `--entry-bind-address 127.0.0.1:9000` only when the check passes. When it fails, the script keeps the public bind and prints the Task 6 message `ws_localhost_only is set, but nginx does not serve a valid WSS certificate on port 9001 yet. The ws:// listener stays public. Run the script again after the certificate is issued.` `nym-node-cli.py` runs `nym-node-install.sh` before the nginx setup, so on a first install the check fails and a second run moves the listener. `setup-nginx-proxy-wss.sh` makes the check of Task 6 for manual setups: with `WS_LOCALHOST_ONLY=true`, it reads the IP SANs of the certificate it serves, compares them with the announced addresses (the public IPv4 address, and `PUBLIC_IPV6` when set), and when one is missing it prints the Task 6 message with that address, writes `WS_LOCALHOST_ONLY=false` to `env.sh` and exits non-zero. `nym-node-install.sh` reads the value from `env.sh`. Check with `bash -n` and `shellcheck`, then on the phase 2 fallback host: `WS_LOCALHOST_ONLY=true EMAIL=<email> PUBLIC_IPV6=<ipv6> bash setup-nginx-proxy-wss.sh`. Expected: a non-zero exit, the message with the IPv6 address, and a public listener after `nym-node-install.sh`.

- [ ] **Step 2: Docs (how-to pages).** In the snippet `create-the-nginx-wss-configuration-file.mdx`, `proxy_pass http://localhost:9000;` becomes `proxy_pass http://127.0.0.1:9000;`. In `nym-node-configuration.mdx`, add the manual change: `ws_bind_address = '127.0.0.1:9000'` in `config.toml` under `[gateway_tasks]`, then `systemctl restart nym-node`. Add a `Callout` of type `warning` with this text: `Old clients that reach this gateway over ws:// lose it. Check that WSS works before you make this change.` Add one sentence with the rule of Task 6: every announced address must be covered by the IP address certificate, and `setup-nginx-proxy-wss.sh` and `nym-node-cli.py` refuse the change and name the address that is not. Link the reason as `[Gateway TLS penalties](snippet:nym/operators/shared/node-perf-mixnet/gateway-tls-penalties)` (Task 11). In `ansible.mdx`, under "Configure the global variables" (`:114`), document `ws_localhost_only` (default `false`), the two messages of Task 6 (no valid certificate yet; an uncovered address), and link `/operators/tokenomics/mixnet-rewards#gateway-tls-penalties`. Both pages are `diataxis: how-to`, so `pnpm lint:runbooks` checks them: code blocks need a language from `documentation/docs/lib/archetypes/runbook.json` (`sh`, `toml`, `nginx`, `text`), and placeholders need a name from `documentation/docs/lib/archetypes/placeholders.json` (`<HOSTNAME>`, `<PUBLIC_IP>`, `<PUBLIC_IPV6>`). Do not state penalty values or dates. Check with Task 13.

- [ ] **Step 3: Commit**

```bash
git add scripts/nym-node-setup documentation/docs
git commit -m "Docs and setup scripts: config score TLS factors and the localhost ws setting"
```

### Task 8: `nym-node-cli.py` flag and the operator upgrade guide

Do Task 11 first: this task links to its anchor. Task 12 adds the schedule subsection to the changelog section that this task writes.

**Files:**
- Modify: `scripts/nym-node-setup/nym-node-cli.py:1234-1290` (arguments), and the place that saves values to `env.sh` (`_upsert_env_vars`)
- Modify: `documentation/docs/content/operators/changelog.mdx:24` (imports), `:36-38` (new section above the bridges section)
- Create: `documentation/docs/components/operators/snippets/wss-only-changelog-entry.mdx`, `wss-only-upgrade-manual.mdx`, `wss-only-upgrade-ansible.mdx`

**Interfaces:**
- Consumes: Tasks 6 and 7 (`ws_localhost_only`, `WS_LOCALHOST_ONLY`), Task 5 (`offers_plain_ws` and `negotiates_mlkem` in `ConfigScoreV2`), Task 11 (anchor `/operators/tokenomics/mixnet-rewards#gateway-tls-penalties`). Format: the bridges guide (`documentation/docs/content/operators/changelog.mdx:38-65`, `documentation/docs/components/operators/snippets/bridge-upgrade-manual.mdx`, `bridge-upgrade-ansible.mdx`): a `##` section with a `Callout`, a **Changes** list that links each changed script and doc, a `###` steps heading with a `Tabs` block of two `MyTab`s ("Manual steps", "Ansible") that render the two snippets, each snippet a `<Steps>` list whose last step is "Validate".
- Produces: `nym-node-cli.py install --ws-localhost-only`, exported as `WS_LOCALHOST_ONLY=true` and saved to `env.sh` with `_upsert_env_vars`. The changelog section `## WSS-Only Gateways and the Config Score` with the anchors `#wss-only-gateways-and-the-config-score` and `#steps-to-bind-ws-to-localhost`.

Two differences from the bridges snippets:

- Step headings are `#### Title [#anchor]`, not `###### Title [#anchor]`. The steps sit under a `###` heading, and `documentation/README.md` ("Runbook form") puts a step one level below its section. `pnpm lint:runbooks` does not check `changelog.mdx` (it is `diataxis: reference`), so nothing fails on the old form, but new partials use the current one.
- Code blocks that show output use the language `text`, and placeholders use the names in `documentation/docs/lib/archetypes/placeholders.json`: `<HOSTNAME>`, `<PUBLIC_IP>`, `<PUBLIC_IPV6>`, `<NODE_ID>`, `<EMAIL>`, `<MODE>`, `<INVENTORY_HOST>`.

`network-tunnel-manager.sh` keeps `9000` in `NETWORK_FIREWALL_TCP_PORTS` (`:564`) in this phase: the setting works through the bind address, and phase 5 removes the port. `quic_bridge_deployment.sh` needs no change.

- [ ] **Step 1: Add the flag.** Before it exports `WS_LOCALHOST_ONLY=true`, the tool makes the check of Task 6: every address of `--public-ip` and `--public-ipv6` must be an IP SAN of the served WSS certificate (`openssl x509 -noout -ext subjectAltName` on the file `setup-nginx-proxy-wss.sh` installed). If one is not, it prints the Task 6 message with that address and exits non-zero before it changes the node. Put the comparison in a function `uncovered_addresses(announced, sans) -> list` and test it with `python3 -m unittest` in `scripts/nym-node-setup/tests/test_ws_localhost_only.py`: IPv4-only SANs with an announced IPv6 address give that address; equal sets give an empty list. Check with `python3 -m py_compile scripts/nym-node-setup/nym-node-cli.py`, then `nym-node-cli.py install --ws-localhost-only` on a gateway that has a certificate, then `ss -ltnH 'sport = :9000'`.
Expected: `127.0.0.1:9000`.

- [ ] **Step 2: Record real output for the Validate steps.** On the Task 6, step 4 host (Ubuntu 26.04 or Debian 13, certificate present, `ws_localhost_only=true`) and on one Ubuntu 24.04 gateway, run every command of the Validate step below and save the output. The snippets quote this output. Do not type expected output from memory. Run the `openssl` commands from a machine whose `openssl version` prints `3.5.0` or later: an older `openssl` does not know the group `X25519MLKEM768` and fails before it connects.

Also read one real annotation and confirm the path of the five fields:

```sh
curl -s https://validator.nymtech.net/api/v2/nym-nodes/annotation/<NODE_ID> | jq '.annotation.detailed_performance.config_score | {offers_plain_ws, negotiates_mlkem, uncovered_wss_address, weak_certificate_key, hostname_certificate_valid}'
```

Expected on a nym-api that runs the Task 5 release: an object with the five keys. If the keys are missing, or the path differs, stop and fix the command in steps 4 and 5 before you write them. If the orchestrator does not send results to that nym-api yet (Task 5, step 1), the five values are `null` for every node: the snippets then state that `null` is the only value until the probes run, and the builder reports this open point.

- [ ] **Step 3: Write `wss-only-changelog-entry.mdx`.** The Callout and the Changes list live in this snippet, so the changelog page holds only the heading, the imports and the tabs.

````mdx
import { Callout } from 'nextra/components';

<Callout>
**The config score of a gateway now checks its TLS configuration:** whether each announced IP address serves a valid, unexpired IP address certificate, whether the hostname certificate is valid when the gateway announces a hostname, whether the certificate key is P-384 or stronger, whether the gateway negotiates ML-KEM (`X25519MLKEM768`) on HTTPS and WSS, and whether it accepts `ws://` from the public internet. The penalties start as a warning only. The changelog announces each step in the [penalty schedule](#gateway-tls-penalty-schedule) before it applies.

**You can stop public `ws://` now with the [steps below](#steps-to-bind-ws-to-localhost).** Old clients that reach your gateway over `ws://` then lose it, so you choose when. Read [Gateway TLS penalties](/operators/tokenomics/mixnet-rewards#gateway-tls-penalties) first.
</Callout>

**Changes**

- [Gateway TLS penalties](/operators/tokenomics/mixnet-rewards#gateway-tls-penalties): what the monitor checks, how the score changes and how to avoid each penalty
- [`setup-nginx-proxy-wss.sh`](https://github.com/nymtech/nym/blob/develop/scripts/nym-node-setup/setup-nginx-proxy-wss.sh): the WSS proxy points at `127.0.0.1:9000` and sends `X-Real-IP`; with `WS_LOCALHOST_ONLY=true` it checks that the certificate covers every announced address
- [`nym-node-install.sh`](https://github.com/nymtech/nym/blob/develop/scripts/nym-node-setup/nym-node-install.sh): `WS_LOCALHOST_ONLY=true` binds the client port to `127.0.0.1:9000`
- [`nym-node-cli.py`](https://github.com/nymtech/nym/blob/develop/scripts/nym-node-setup/nym-node-cli.py): new `--ws-localhost-only`
- [Ansible](/operators/orchestration/ansible): new `ws_localhost_only`, default `false`
- [Proxy configuration](/operators/nodes/nym-node/configuration/proxy-configuration): the same change by hand
- The network monitor now connects to gateways that announce WSS over `wss://`, through nginx. `nym-node` reads the client address from `X-Real-IP`, and only from a connection that comes from a loopback address
- [Network Tunnel Manager](https://github.com/nymtech/nym/blob/develop/scripts/nym-node-setup/network-tunnel-manager.sh): no change, `tcp/9000` stays open on the host
````

Add one line under the Callout: an operator must run the `nym-node` release that reads `X-Real-IP` (Task 9) before the steps. Name it as "a later `nym-node` release that the changelog names" until its version is known, then write the version. Do not state penalty values or dates in this snippet: the schedule of Task 12 holds them.

- [ ] **Step 4: Write `wss-only-upgrade-manual.mdx`.** First line: `import { Steps } from 'nextra/components';`. Intro line: `For gateways that serve WSS with a valid certificate. Run everything as root, in this order.` Steps, each `#### Title [#wss-only-manual-<slug>]`:

1. "Check that WSS works first" (`#wss-only-manual-check-that-wss-works-first`): `openssl s_client -connect <HOSTNAME>:9001 -servername <HOSTNAME> </dev/null 2>/dev/null | grep 'Verify return code'` must print `Verify return code: 0 (ok)`. For a gateway with an IP certificate: `openssl s_client -connect <PUBLIC_IP>:9001 -verify_ip <PUBLIC_IP> </dev/null 2>/dev/null | grep 'Verify return code'`, once for each announced address. Stop here if it does not: get a certificate first (link the phase 2 guide when it exists).
2. "Rerun the nginx script" (`#wss-only-manual-rerun-the-nginx-script`): the download line of the bridges guide, then `WS_LOCALHOST_ONLY=true HOSTNAME=<HOSTNAME> EMAIL=<EMAIL> bash setup-nginx-proxy-wss.sh`. By hand: `proxy_pass http://127.0.0.1:9000;` and `proxy_set_header X-Real-IP $remote_addr;` in the `9001` server block, then `nginx -t && systemctl reload nginx`. State what a failure means: the script exits non-zero and names an announced address that the certificate does not cover. The operator opens `tcp/80` on that address and runs the script again, or stops announcing the address.
3. "Bind the client port to localhost" (`#wss-only-manual-bind-the-client-port-to-localhost`): `nym-node run --mode <MODE> -w --init-only --entry-bind-address 127.0.0.1:9000`, then `systemctl restart nym-node`. Or `nym-node-cli.py install --ws-localhost-only`.
4. "Validate" (`#wss-only-manual-validate`), with these four checks in this order. Paste the recorded output of step 2 where a block says so.

On the gateway:

```sh
ss -lntp | grep -E ':9000|:9001'
```

Expected: one line with `127.0.0.1:9000` and `nym-node`, one or more lines with `:9001` and `nginx`, and no line with `0.0.0.0:9000`, `*:9000` or `[::]:9000`. Show the recorded output in a `text` block.

From another machine, `ws://` is closed:

```sh
curl -s -m 5 -o /dev/null -w '%{http_code}\n' http://<HOSTNAME>:9000/
```

Expected:

```text
000
```

From another machine with OpenSSL 3.5 or later (`openssl version`), ML-KEM on WSS:

```sh
openssl s_client -connect <HOSTNAME>:9001 -servername <HOSTNAME> -tls1_3 -groups X25519MLKEM768 </dev/null 2>/dev/null | grep -E 'Negotiated TLS1.3 group|Verify return code'
```

Expected on Ubuntu 26.04 or Debian 13:

```text
Negotiated TLS1.3 group: X25519MLKEM768
Verify return code: 0 (ok)
```

ML-KEM on the HTTPS port. Every node serves the node HTTPS site on `8443`:

```sh
openssl s_client -connect <HOSTNAME>:8443 -servername <HOSTNAME> -tls1_3 -groups X25519MLKEM768 </dev/null 2>/dev/null | grep -E 'Negotiated TLS1.3 group|Verify return code'
```

A node that has not moved to `8443` yet uses the same command with `<HOSTNAME>:443`. The expected output is the same two lines. A gateway with an IP certificate replaces `-servername <HOSTNAME>` with `-verify_ip <PUBLIC_IP>` and connects to `<PUBLIC_IP>`.

State the failure case in the snippet: on Ubuntu 22.04, Ubuntu 24.04 or Debian 12 the two ML-KEM commands print nothing, because the handshake fails. The monitor makes the same handshake on both ports. That gateway gets the ML-KEM penalty from its first step above zero, and the fix is the distro upgrade. Binding `ws://` to localhost still works on those distros.

The score breakdown, from any machine:

```sh
curl -s https://validator.nymtech.net/api/v2/nym-nodes/annotation/<NODE_ID> | jq '.annotation.detailed_performance.config_score | {offers_plain_ws, negotiates_mlkem, uncovered_wss_address, weak_certificate_key, hostname_certificate_valid}'
```

Expected after the next probe of the gateway (`hostname_certificate_valid` is `null` for a gateway without a hostname):

```json
{
  "offers_plain_ws": false,
  "negotiates_mlkem": true,
  "uncovered_wss_address": false,
  "weak_certificate_key": false,
  "hostname_certificate_valid": true
}
```

State in the snippet: `null` means the monitor has no probe result for the gateway yet, and `null` carries no penalty. Write `after the next probe` and no duration: the probe interval is not decided (Task 3, step 1).

Closing paragraph under `</Steps>`: to go back, run `nym-node run --mode <MODE> -w --init-only --entry-bind-address '[::]:9000'` and restart the node.

- [ ] **Step 5: Write `wss-only-upgrade-ansible.mdx`.** First line: `import { Steps } from 'nextra/components';`. Steps, each `#### Title [#wss-only-ansible-<slug>]`:

1. "Update the playbooks": `git pull` in the clone of `ansible/nym-node`.
2. "Turn the setting on": `ws_localhost_only: true` in `group_vars/all.yml`, or for one host in the inventory.
3. "Run the playbook": from `ansible/nym-node/playbooks`, `ansible-playbook deploy.yml -l <INVENTORY_HOST>`. The `nym` and `nginx` roles both change, so do not limit the run with `-t nginx`.
4. "Ports": no new port to open. `tcp/9000` can be closed at the provider.
5. "Validate" (`#wss-only-ansible-validate`):

```sh
ansible all -m shell -a "ss -lntp | grep -E ':9000|:9001'"
```

Expected for each host: the same lines as in the manual tab (`127.0.0.1:9000` with `nym-node`, `:9001` with `nginx`, no public `:9000`). Then the `curl`, the two `openssl` and the annotation commands of the manual tab, word for word, run from the operator's machine. The HTTPS port is `8443` on every node, and `443` only on a node that has not moved yet.

Closing paragraph under `</Steps>`, two cases. On a host without a valid certificate the role leaves the listener public and prints `ws_localhost_only is set, but nginx does not serve a valid WSS certificate on port 9001 yet. The ws:// listener stays public. Run the playbook again after the certificate is issued.` On a host that announces an address the certificate does not cover, the play fails and names the address: open `tcp/80` on that address and run again, stop announcing the address, or set `ws_localhost_only: false`. Quote both messages as Task 6 prints them. The manual tab states the second case for the script and `nym-node-cli.py`.

- [ ] **Step 6: Wire the snippets into `changelog.mdx`.** Add the imports after the `BridgeUpgradeAnsible` import (`changelog.mdx:24`), below the imports of the phase 1 and phase 2 guides if those have landed:

```mdx
import WssOnlyChangelogEntry from 'components/operators/snippets/wss-only-changelog-entry.mdx';
import WssOnlyUpgradeManual from 'components/operators/snippets/wss-only-upgrade-manual.mdx';
import WssOnlyUpgradeAnsible from 'components/operators/snippets/wss-only-upgrade-ansible.mdx';
```

The page lists the newest change first. Put the section straight after `<VarInfo />` (`changelog.mdx:36`), above `## Nym Bridges Upgrade & Implementation Guide` and above the phase 1 and phase 2 guides if those have landed:

```mdx
## WSS-Only Gateways and the Config Score

<WssOnlyChangelogEntry />

### Steps to Bind `ws://` to Localhost [#steps-to-bind-ws-to-localhost]

<div>
  <Tabs items={[<>Manual steps</>, <>Ansible</>,]} defaultIndex="0">
    <MyTab>
<WssOnlyUpgradeManual />
    </MyTab>
    <MyTab>
<WssOnlyUpgradeAnsible />
    </MyTab>
  </Tabs>
</div>
```

Task 12 adds `### Gateway TLS Penalty Schedule` between the entry and the steps. Until Task 12 lands, the link `#gateway-tls-penalty-schedule` in the Callout has no target, so commit Tasks 8 and 12 in the same pull request.

- [ ] **Step 7: Check and commit.** Run the checks of Task 13, steps 1 to 4.
Expected: every command exits `0`.

```bash
git add scripts/nym-node-setup/nym-node-cli.py scripts/nym-node-setup/tests documentation/docs
git commit -m "nym-node-cli flag for a localhost ws listener, and the wss-only upgrade guide"
```

### Task 9: nym-node takes the client address from a loopback proxy

Do this task and Task 10 before Task 6.

**Files:**
- Modify: `gateway/src/node/client_handling/websocket/listener.rs` (new function and its tests)
- Modify: `gateway/src/node/client_handling/websocket/connection_handler/fresh.rs:124` (`peer_address`), `:165-180` (`perform_websocket_handshake`), tests from `:1027`
- Modify: `gateway/src/node/client_handling/websocket/connection_handler/mod.rs:105-113`
- Modify: `ansible/nym-node/roles/nginx/tasks/templates/wss-config.conf.j2:31`, `scripts/nym-node-setup/setup-nginx-proxy-wss.sh:327` (on `feature/nginx-mlkem-phase-2-ops`)
- Modify: `documentation/docs/content/operators/nodes/nym-node/configuration/proxy-configuration.mdx`

**Interfaces:**
- Produces:
  - `pub(crate) const FORWARDED_ADDRESS_HEADER: &str = "x-real-ip";` in `listener.rs`. nym-node reads this header and no other. nginx sets it with `proxy_set_header X-Real-IP $remote_addr;`, which replaces any value the client sent.
  - `pub(crate) fn forwarded_peer_address(tcp_peer: SocketAddr, header: Option<&str>) -> SocketAddr` in `listener.rs`. It returns `SocketAddr::new(ip, tcp_peer.port())` when `tcp_peer.ip().to_canonical().is_loopback()` and `header` parses as an `IpAddr`. In every other case it returns `tcp_peer`.
  - `perform_websocket_handshake` uses `tokio_tungstenite::accept_hdr_async` with a callback that copies the header value out of the upgrade request, then sets `self.peer_address = forwarded_peer_address(self.peer_address, value)`.

The listener accepts the TCP connection and passes the TCP peer to the handler, as today (`listener.rs:56-75`). The header exists only in the WebSocket upgrade request, so the handler applies the function there. nginx's HTTPS vhosts already send `X-Real-IP` (`nginx-site-ssl.conf.j2:13`); only the WSS vhost lacks it. `X-Forwarded-For $remote_addr` stays in the WSS vhost for other consumers, and nym-node does not read it.

Any process on the gateway host can connect from a loopback address and set the header. That is accepted: the address feeds logs and the tracing span, and the monitor exemption is granted by identity (`fresh.rs:476-491`).

- [ ] **Step 1: Write the failing unit tests** in `listener.rs`:

| Test | `tcp_peer` | header | Expected |
|---|---|---|---|
| `forwarded_address_is_used_from_a_loopback_peer` | `127.0.0.1:40000` | `203.0.113.7` | `203.0.113.7:40000` |
| `forwarded_ipv6_address_is_used` | `[::1]:40000` | `2001:db8::7` | `[2001:db8::7]:40000` |
| `ipv4_mapped_loopback_counts_as_loopback` | `[::ffff:127.0.0.1]:40000` | `203.0.113.7` | `203.0.113.7:40000` |
| `forwarded_address_is_ignored_from_a_public_peer` | `198.51.100.9:40000` | `203.0.113.7` | `198.51.100.9:40000` |
| `missing_header_keeps_the_tcp_peer` | `127.0.0.1:40000` | none | `127.0.0.1:40000` |
| `invalid_header_keeps_the_tcp_peer` | `127.0.0.1:40000` | `not-an-ip, 10.0.0.1` | `127.0.0.1:40000` |

- [ ] **Step 2: Write the failing handler test** in `fresh.rs`, `handshake_takes_the_forwarded_address_from_loopback`: bind a `TcpListener` on `127.0.0.1:0`, build a `FreshHandler` on the accepted stream with the accepted peer address, connect a tungstenite client whose request carries `X-Real-IP: 203.0.113.7`, call `perform_websocket_handshake`, assert `peer_address.ip()` is `203.0.113.7`. A test host has no public peer, so the spoofing case is pinned by the unit test of step 1 and by step 6.

- [ ] **Step 3: Run them.** `cargo test -p nym-gateway -- forwarded handshake_takes`. Expected: compile errors.

- [ ] **Step 4: Implement.** Add the constant and the function. Change `perform_websocket_handshake`. In `connection_handler/mod.rs`, the `peer` field of the span is filled before the handshake; record the new value on the current span after the handshake returns.

- [ ] **Step 5: nginx.** Add `proxy_set_header X-Real-IP $remote_addr;` next to the `X-Forwarded-For` line in `wss-config.conf.j2` and in the WSS block of `setup-nginx-proxy-wss.sh` (escaped as `\$remote_addr` there). In `proxy-configuration.mdx`, add the line to the manual WSS block with one sentence: nym-node reads `X-Real-IP`, and only from a connection that comes from a loopback address.

- [ ] **Step 6: Check on a gateway.** With `RUST_LOG=nym_gateway=debug`: connect one client over `wss://` and one with `websocat -H 'X-Real-IP: 203.0.113.7' ws://<public-ip>:9000`.
Expected: the first connection's span shows the client's real address, not `127.0.0.1`. The second shows the real TCP peer, not `203.0.113.7`.

- [ ] **Step 7: fmt, clippy, tests, commit**

```bash
cargo fmt -p nym-gateway
cargo clippy -p nym-gateway --all-targets -- -D warnings
cargo test -p nym-gateway
git add gateway ansible/nym-node/roles/nginx scripts/nym-node-setup/setup-nginx-proxy-wss.sh documentation/docs
git commit -m "gateway: take the client address from X-Real-IP when the peer is a loopback proxy"
```

### Task 10: The monitor agent opens gateway sessions over `wss://`

**Files:**
- Modify: `nym-network-monitor-v3/nym-network-monitor-orchestrator-requests/src/models.rs:226-236`, test literal at `:866`
- Modify: `nym-network-monitor-v3/nym-network-monitor-orchestrator/src/storage/models.rs:765`
- Modify: `nym-network-monitor-v3/nym-network-monitor-agent/src/agent/tested_node.rs:85-108`, `src/agent/gateway/mod.rs:728`
- Modify: `nym-network-monitor-v3/nym-network-monitor-agent/src/mixnet/client_session/mod.rs:46-66`, `:109-135`
- Modify: `nym-network-monitor-v3/nym-network-monitor-agent/Cargo.toml`

**Interfaces:**
- Consumes: the description columns of Task 2 (`hostname`, `clients_wss_port`).
- Produces:
  - `pub struct GatewayWssTarget { pub port: u16, pub hostname: Option<String> }` and `GatewayProbeTarget::wss: Option<GatewayWssTarget>` with `#[serde(default)]`. The orchestrator sets it when the description has a WSS port. An old agent ignores the field, and a new agent reads `None` from an old orchestrator.
  - In the agent: `pub(crate) enum SessionTransport { PlainWs, Wss { attempts: Vec<WssAttempt> } }` with `pub(crate) struct WssAttempt { server_name: ServerName<'static>, host: String }`, in the client order, and `pub(crate) fn session_transport(address: IpAddr, clients_ws_port: u16, wss: Option<&GatewayWssTarget>) -> (SocketAddr, SessionTransport)` in `tested_node.rs`: the socket address to dial and the transport for the assigned address.
  - `GatewaySessionTarget` gains `transport: SessionTransport`. `WsConn` becomes `WebSocketStream<MaybeTlsStream<TcpStream>>`.
  - `fn agent_tls_config(roots: RootCertStore) -> Arc<ClientConfig>`: the unrestricted aws-lc-rs provider with `webpki-roots`. The liveness result must not depend on a key-exchange group policy; the ML-KEM probe of Task 3 measures that.

Selection rule for the assigned address `ip`:

1. `wss` is `None`: `ws://<ip>:<clients_ws_port>`, as today.
2. `hostname` is set: two attempts in the client order. First dial `<ip>:<wss.port>` with the IP address as TLS name. When that TLS handshake or certificate validation fails, dial `<ip>:<wss.port>` again with the hostname as TLS name and `Host`. The session continues when one attempt validates.
3. No hostname: dial `<ip>:<wss.port>`, TLS name the IP address.

Connection rule for `Wss`: `TcpStream::connect` to the assigned socket address, with no resolver, as today. Then a `tokio_rustls` handshake on that stream with the server name of the attempt, certificate validation on. Then `client_async` with the URL `wss://<host>:<port>`. A TLS or certificate failure, or a failed WebSocket upgrade after a completed handshake, moves to the next attempt, as in the client, which moves on after any error on an entry; when no attempt is left, it fails the session with the error of each attempt. A refused connection or a TCP connect timeout fails the session at once, because the next attempt dials the same address. A timeout of the TLS handshake or of the WebSocket upgrade moves to the next attempt, because the hostname attempt uses another server name and `Host` header. The agent does not fall back to `ws://` for a gateway that announces WSS: a broken WSS path is a failed measurement.

Changed on 2026-12-08: the first version of these rules had a list `covered_ips` and a fourth rule that used `ws://` at an address outside it. Both are removed. A gateway that announces WSS must have a certificate for every announced address, so the agent uses `wss://` at every assigned address. A gateway with an uncovered address fails the run at that address as a measurement, and the coverage probe of Task 3 scores it. The liveness run tries the IP address as TLS name first and the hostname second, as a client does, so a hostname gateway without an IP certificate still passes liveness during the transition, and a gateway with a valid IP address certificate and an invalid hostname certificate passes too: clients reach both. The IP address certificate check of Task 3 scores these gateways separately, and the hostname result has no penalty. Changed on 2026-12-10: the first version used only the hostname as TLS name when the gateway had one, so a gateway with a valid IP address certificate and an invalid hostname certificate failed liveness although clients could use it. What the agent validates from phase 5 is decided in phase 5, not in this plan.

Both phases of a run still use the one assigned address. Update the doc comments at `client_session/mod.rs:50-59` and `models.rs:230-235`: they state "no TLS, ever" and "no proxy", which no longer holds.

- [ ] **Step 1: Write the failing selection tests** in `tested_node.rs`:

| Test | Target | Assigned | Expected |
|---|---|---|---|
| `no_wss_announcement_uses_plain_ws` | `wss: None`, ws port 9000 | `1.2.3.4` | port 9000, `PlainWs` |
| `hostname_gateway_tries_the_ip_then_the_hostname` | port 9001, hostname `gateway.example` | `1.2.3.4` | port 9001, names IP `1.2.3.4`, then `gateway.example` |
| `hostless_gateway_uses_wss_with_the_ip` | port 9001, no hostname | `1.2.3.4` | port 9001, name IP `1.2.3.4` |
| `hostless_gateway_uses_wss_at_an_ipv6_address` | port 9001, no hostname | `2001:db8::1` | port 9001, name IP `2001:db8::1` |

- [ ] **Step 2: Write the failing connection tests** in `client_session/mod.rs`. Helper `tls_ws_server(sans)`: an `rcgen` certificate, a `tokio_rustls::TlsAcceptor` built through `rustls::server::Acceptor` so the test reads the SNI, then `accept_async`; it returns the port, a `RootCertStore` that trusts the certificate, and the recorded SNI.

- `wss_session_dials_the_ip_and_sends_the_hostname`: server with DNS SAN `gateway.test` on `127.0.0.1`; transport `Wss` with the attempts IP `127.0.0.1`, then `gateway.test`; assert the first attempt fails validation, the connection is made, and the last recorded SNI is `gateway.test`. The name does not resolve, so a resolver lookup would fail the test.
- `valid_ip_certificate_passes_with_an_invalid_hostname_certificate`: server with IP SAN `127.0.0.1` without SNI and a certificate for `other.test` for SNI `gateway.test`; the same two attempts; assert the connection is made on the first attempt.
- `wss_session_validates_an_ip_certificate`: server with IP SAN `127.0.0.1`; name IP `127.0.0.1`; assert the connection is made.
- `untrusted_certificate_fails_the_session`: the same server, an empty `RootCertStore`; assert an error that names the certificate, and that a plain `ws://` listener started beside it received no connection.
- `wrong_name_fails_the_session`: server with DNS SAN `other.test`, attempts IP `127.0.0.1`, then `gateway.test`; assert an error that names both attempts.

- [ ] **Step 3: Run them.** `cargo test -p nym-network-monitor-agent -- tested_node client_session`. Expected: compile errors.

- [ ] **Step 4: Implement** the request model, the orchestrator mapping at `storage/models.rs:765`, the selection, and the connection. Add to the agent manifest: `rustls` with `aws-lc-rs`, `tokio-rustls`, `webpki-roots` (workspace), and dev-dependency `rcgen = "0.13"`.

- [ ] **Step 5: Check against real gateways** with the agent's `discover` and probe commands: one hostname gateway, one hostless gateway with an IP certificate, one gateway without WSS.
Expected: the first two runs pass over `wss://` and the gateway's log shows the agent's own address (Task 9). The third passes over `ws://`.

- [ ] **Step 6: fmt, clippy, tests, commit**

```bash
cargo fmt -p nym-network-monitor-agent -p nym-network-monitor-orchestrator -p nym-network-monitor-orchestrator-requests
cargo clippy -p nym-network-monitor-agent -p nym-network-monitor-orchestrator -p nym-network-monitor-orchestrator-requests --all-targets -- -D warnings
cargo test -p nym-network-monitor-agent -p nym-network-monitor-orchestrator -p nym-network-monitor-orchestrator-requests
git add nym-network-monitor-v3
git commit -m "network monitor agent: open gateway sessions over wss when the gateway announces it"
```

### Task 11: Explanation of the gateway TLS penalties

Do this task before Task 8. It needs the field names of Task 5 and the messages of Task 6, and it can be written while Tasks 9 and 10 are in review.

**Files:**
- Create: `documentation/docs/.nym-codex/snippets/operators/shared/node-perf-mixnet/gateway-tls-penalties.mdx` (snippet id `nym/operators/shared/node-perf-mixnet/gateway-tls-penalties`)
- Modify: `documentation/docs/.nym-codex/snippets/operators/shared/node-perf-mixnet/config-score-calculation.mdx` (the numbered list and the formula)
- Modify: `documentation/docs/content/operators/tokenomics/mixnet-rewards.mdx:8`, `:25` (`diataxis: explanation`)
- Modify: `documentation/docs/content/operators/performance-and-testing/index.mdx:21`, `:40` (`diataxis: explanation`)

**Interfaces:**
- Consumes: `offers_plain_ws`, `negotiates_mlkem`, `uncovered_wss_address`, `weak_certificate_key` and `hostname_certificate_valid` (Tasks 1 and 5), the N2 starting values (Global Constraints), `ws_localhost_only` and its two messages (Task 6), `X-Real-IP` (Task 9), the selection rule of Task 10.
- Produces: the section `#### Gateway TLS Penalties [#gateway-tls-penalties]`, shown at `/operators/tokenomics/mixnet-rewards#gateway-tls-penalties` and `/operators/performance-and-testing#gateway-tls-penalties`. Tasks 7, 8 and 12 link to the first route.

Why a snippet and not a new page: the config score text of both pages is in `.nym-codex/snippets/operators/shared/node-perf-mixnet/`, one file for each section, and both pages import the same files (`documentation/docs/.nym-codex/README.md`, "Add a section"). A separate page would split the config score explanation in two. Both pages are in the sidebar already ("Tokenomics" > "Nym Mixnet Rewards", and "Performance Measurement"), so no `_meta.js` changes. The navigation to the new section is: the table of contents of each page, two new items in the numbered list of "Config Score Calculation", and the links of Tasks 7, 8 and 12.

Rules for the snippet, from the same README: it imports nothing, it can use `Callout`, it links other snippets as `snippet:nym/<id>`, and it reads on its own (no "the table below", no "this page"). Its heading is depth 4, the depth of `#### Has Sufficient Tokens` in `has-sufficient-tokens.mdx`, so use bold labels and tables under it, not deeper headings. Write in the descriptive register of `documentation/docs/STE-STYLE.md`: present tense, active voice, sentences of 25 words or fewer.

- [ ] **Step 1: Count the anchor faults before the change.** From `documentation/docs`: `node lib/archetypes/anchors.mts --list | tail -1`. Note the count for Task 13.

- [ ] **Step 2: Write `gateway-tls-penalties.mdx`.** First line `#### Gateway TLS Penalties [#gateway-tls-penalties]`. The parts, in this order, each with the facts it must state. Take the facts from the design (phase 4, items 1 to 9) and from the code as built, not from this list alone.

1. **Opening Callout** (type `info`): the penalties start as a warning only, so no score changes on the first day. They rise in steps, and the changelog announces each step before it applies. Link the schedule: `/operators/changelog#gateway-tls-penalty-schedule` (Task 12). No value and no date here: the schedule holds them.
2. **What the monitor checks.** The checks run on every node that announces the entry gateway role. Mixnodes get none of them.
   - `uncovered_wss_address`: for each announced IP address, the monitor opens a TLS connection to the WSS port with that address as the certificate name and validates the certificate. Valid means a trusted chain, the IP address in the certificate, and a certificate that has not expired. If one announced address does not serve a valid certificate, or does not answer, the value is `true`. A gateway that announces no WSS port also has `true`.
   - `hostname_certificate_valid`: when the gateway announces a hostname, the monitor also connects with the hostname and validates the hostname certificate. `true` or `false`; `null` without a hostname. This value has no penalty of its own.
   - `weak_certificate_key`: the key type of each certificate the monitor receives. A key below P-384 (P-256, or RSA) gives `true`.
   - `negotiates_mlkem`: the monitor opens TLS 1.3 connections to the node HTTPS site on port `8443`, then `443`, and to the WSS port (`9001`), on each announced IP address, and with the hostname too when one is announced. It offers one key exchange group only, `X25519MLKEM768`, and it does not validate the certificate: the certificate checks above score the certificates. A connection that is refused or times out is left out. The value is `true` when at least one handshake completes and no handshake on an accepted connection fails. A gateway that fails one, that serves no TLS, or that announces no WSS port has the value `false`.
   - `offers_plain_ws`: the monitor opens a plain WebSocket connection (`ws://`) from the public internet to each announced address on the announced client port (default `9000`). If one address completes the upgrade, the value is `true`.
3. **How the score changes.** All four are soft penalties, computed the way the `has_sufficient_tokens` penalty is: a multiplier, not a zero. Show the four factors in the Callout style of `has-sufficient-tokens.mdx`:
   - `uncovered_wss_address = true → factor = 1 - uncovered_wss_penalty`, otherwise `1`
   - `negotiates_mlkem = false → factor = 1 - no_mlkem_penalty`, otherwise `1`
   - `weak_certificate_key = true → factor = 1 - weak_key_penalty`, otherwise `1`
   - `offers_plain_ws = true → factor = 1 - plain_ws_penalty`, otherwise `1`
   - A gateway with no probe result yet has `null` for the values and gets factor `1`.
   - The factors multiply with the rest of the config score, and the config score multiplies the node performance value. So a factor of `0.90` takes 10% off the node performance value. Link `[Config Score Calculation](snippet:nym/operators/shared/node-perf-mixnet/config-score-calculation)`.
4. **When the penalties rise.** Use the N2 starting values of Global Constraints. When the checks ship, every penalty is `0`: a warning only, and the breakdown shows the values. Four weeks later, `uncovered_wss_penalty` is `0.10`, and `no_mlkem_penalty` and `weak_key_penalty` are `0.025`. Eight weeks later, `0.25` and `0.0625`. The changelog announces each step before it applies, and the values are starting values that the schedule can change. The `ws://` penalty stays at `0` until a later client release that the changelog names is in wide use. Give the reason in one sentence: an older client cannot reach a gateway without a hostname over WSS, so that gateway must keep `ws://` until then. Its value and date are not set; the changelog announces them.
5. **Who gets which penalty.** A table, from the design's phase 4, item 7 and the "Changes after planning" section. "Valid IP certificate" means a valid IP address certificate on every announced IP address:

   | Gateway | Main penalty | ML-KEM penalty | `ws://` penalty |
   |---|---|---|---|
   | Ubuntu 26.04 or Debian 13, valid IP certificate, `ws://` on localhost | No | No | No |
   | Ubuntu 26.04 or Debian 13, valid IP certificate, public `ws://` | No | No | Yes, when it is above `0` |
   | Ubuntu 22.04, Ubuntu 24.04 or Debian 12, valid IP certificate, `ws://` on localhost | No | Yes, until the distro upgrade | No |
   | Ubuntu 22.04, Ubuntu 24.04 or Debian 12, valid IP certificate, public `ws://` | No | Yes | Yes, when it is above `0` |
   | Hostname certificate only, no IP certificate | Yes | By distro | By listener |
   | No WSS port, or an announced address that does not answer | Yes | Yes | By listener |

   A certificate with a key below P-384 adds the key type penalty in any row.

   One sentence under it: the ML-KEM check depends on the distro because nginx uses the distro's OpenSSL, and ML-KEM needs OpenSSL 3.5. One more: a gateway without a hostname can get an IP certificate on every supported distro, so no gateway gets the `ws://` penalty by necessity. Before you write the table, check each row against Task 3, step 6 and the phase 1 acceptance results. If a row does not match the measured result, stop and report it.
6. **How to avoid each penalty.** Three actions, each with its link:
   - ML-KEM: upgrade the server to Ubuntu 26.04 or Debian 13, then run the nginx setup again (link the phase 1 changelog section).
   - Main penalty: get an IP address certificate that covers every announced IP address, also on a gateway with a hostname (link the phase 2 changelog section), and keep port `80` open so that it renews. A hostname certificate alone does not avoid it.
   - Key type: run the setup again, so that the certificates are re-issued with a P-384 key (link the phase 1 changelog section).
   - `ws://`: turn on `ws_localhost_only` (Ansible) or `--ws-localhost-only` / `WS_LOCALHOST_ONLY=true` (manual). Link `/operators/changelog#steps-to-bind-ws-to-localhost`. State the cost in a Callout of type `warning`: old clients that reach the gateway over `ws://` lose it, so the operator chooses when.
7. **Every announced address must be covered by the certificate.** The rule: a gateway that announces a WSS port must have a valid certificate that covers every IP address it announces. A certificate for only some of them is the operator's error, and the `uncovered_wss_address` check penalises it. The tooling enforces the rule: the Ansible play and `setup-nginx-proxy-wss.sh` write the covered addresses back to the node configuration with `--public-ips`, fail, name the address that is not covered, and do not announce the WSS port in that run (a WSS port from an earlier run stays in the node configuration); `nym-node-cli.py` refuses `--ws-localhost-only` with the same message. Give the usual case (an IPv4-only IP certificate with an announced IPv6 address) and the two ways out: open `tcp/80` on that address and run again, or stop announcing the address.
8. **How the monitor reaches a gateway with `ws://` on localhost.** The network monitor connects over `wss://`, through nginx, as every client does. For the liveness measurement it dials the announced IP address and validates the certificate against the IP address first, then against the hostname when the gateway has one, as a client does. The measurement passes when one of them validates. A broken WSS path counts as a failed measurement: the monitor does not fall back to `ws://` for a gateway that announces WSS. nginx forwards the client address in `X-Real-IP`. `nym-node` reads that header only when the TCP peer is a loopback address, so a client on the public `ws://` port cannot set its own address. An operator who wrote the nginx configuration by hand must add `proxy_set_header X-Real-IP $remote_addr;` to the WSS server block.
9. **Where to see the values.** The nym-api node annotation: `https://validator.nymtech.net/api/v2/nym-nodes/annotation/<NODE_ID>` (the same endpoint that `documentation/docs/content/operators/nodes/nym-node/bonding.mdx:180` names for the balance check). Name both modes. Computed mode: `annotation.detailed_performance.config_score`, fields `uncovered_wss_address`, `hostname_certificate_valid`, `weak_certificate_key`, `negotiates_mlkem` and `offers_plain_ws`; each is `true`, `false`, or `null` for "not probed yet". Contract mode: these five fields are always empty and say nothing about the probe; the probe results are in `latest_gateway_tls` of the annotation, with `refreshed_at` giving the time of the result, and a `null` or absent `latest_gateway_tls` means "not probed yet". Name the nym-api annotation only: the orchestrator HTTP API is not a public operator page. Do not name `/v1/status/config-score-details`: it returns the scoring parameters, not per-node values (Task 5).

- [ ] **Step 3: Add the four factors to `config-score-calculation.mdx`.** Four new list items after item 5, in the wording of that list:

```mdx
6. Entry gateways only: if an announced IP address does not serve a valid IP address certificate, does not answer, or the gateway announces no WSS port (`uncovered_wss_address`): `1` if `False`, `1 - uncovered_wss_penalty` if `True`, as [explained below](snippet:nym/operators/shared/node-perf-mixnet/gateway-tls-penalties)
7. Entry gateways only: if the gateway negotiates ML-KEM on HTTPS and WSS (`negotiates_mlkem`): `1` if `True`, `1 - no_mlkem_penalty` if `False`
8. Entry gateways only: if a certificate key is below P-384 (`weak_certificate_key`): `1` if `False`, `1 - weak_key_penalty` if `True`
9. Entry gateways only: if the gateway accepts `ws://` from the public internet (`offers_plain_ws`): `1` if `False`, `1 - plain_ws_penalty` if `True`. The changelog announces each penalty step before it applies
```

In the formula Callout, append ` \* wss_coverage_factor \* mlkem_factor \* key_type_factor \* plain_ws_factor` after `has_sufficient_tokens_factor`. Change nothing else in that file.

- [ ] **Step 4: Import the snippet in both pages.** In `mixnet-rewards.mdx`, after the `HasSufficientTokens` import (`:8`):

```mdx
import GatewayTlsPenalties from '@snippets/nym/operators/shared/node-perf-mixnet/gateway-tls-penalties.mdx'
```

and `<GatewayTlsPenalties />` on a new line after `<HasSufficientTokens />` (`:25`). In `performance-and-testing/index.mdx`, the same import after `:21` (that file ends its import lines with `;`) and `<GatewayTlsPenalties />` after `<HasSufficientTokens />` (`:40`).

- [ ] **Step 5: Run the snippet checks.** From `documentation/docs`:

```sh
node lib/snippets/records.mts
node lib/snippets/compile.mts
node lib/snippets/standalone.mts --list | grep gateway-tls-penalties
```

Expected: the first two exit `0` (the `ci-codex-snippets` workflow runs both on each pull request). The `grep` prints nothing: the new snippet does not refer to text around it.

- [ ] **Step 6: Read the result.** `pnpm dev`, then open `http://localhost:3000/docs/operators/tokenomics/mixnet-rewards#gateway-tls-penalties` and `http://localhost:3000/docs/operators/performance-and-testing#gateway-tls-penalties` (take the port and base path from the `pnpm dev` output).
Expected: the section shows after "Has Sufficient Tokens" on both pages, the table renders, and each link opens its target.

- [ ] **Step 7: Commit**

```bash
git add documentation/docs/.nym-codex/snippets documentation/docs/content/operators
git commit -m "Operator docs: explain the gateway TLS config score penalties"
```

### Task 12: Planned operator announcement of the penalty schedule

**Files:**
- Create: `documentation/docs/components/operators/snippets/wss-only-penalty-announcement.mdx`
- Modify: `documentation/docs/content/operators/changelog.mdx` (one import, one subsection in the section of Task 8)

**Interfaces:**
- Consumes: the changelog section of Task 8, the N2 starting values (Global Constraints), the deployment values of Task 4, step 4 and Task 5.
- Produces: the anchor `/operators/changelog#gateway-tls-penalty-schedule`. Task 8 (Callout) and Task 11 (opening Callout) link to it. It is the one place that holds the dates. Task 11 also states the starting values; when a value changes, change both in the same commit, after the changelog announces it.

The values are the N2 starting values (decided 2026-12-08). The dates follow from the release that ships the checks: step 1 is 4 weeks after it, step 2 is 8 weeks after it. The changelog announces each step before it applies.

- [ ] **Step 1: Get the release and the dates.** The release that turns the probes on is not known when this plan is written: write it as "a later release that the changelog names" until it has a version, then write the version and compute the two dates from its release date. The values must equal the deployment configuration (`--uncovered-wss-penalty`, `--no-mlkem-penalty`, `--weak-key-penalty`, `--plain-ws-penalty`, and the same names in nym-api).

- [ ] **Step 2: Write the snippet** from this template. `<RELEASE>`, `<RELEASE_DATE>`, `<STEP_1_DATE>` and `<STEP_2_DATE>` are filled in step 1; until then the snippet is not published.

```mdx
import { Callout } from 'nextra/components';

<Callout type="info">
The gateway TLS penalties start as a warning only. This table is the only source for their values. These are starting values: the changelog announces each step, and any change to a value, before it applies.
</Callout>

| Step | In effect from (UTC) | Main penalty (`uncovered_wss_penalty`) | ML-KEM penalty (`no_mlkem_penalty`) | Key type penalty (`weak_key_penalty`) | `ws://` penalty (`plain_ws_penalty`) |
| :-- | :-- | --: | --: | --: | --: |
| Warning only: the monitor reports the values (`<RELEASE>`) | `<RELEASE_DATE>` | `0` | `0` | `0` | `0` |
| 1 | `<STEP_1_DATE>` (4 weeks later) | `0.10` | `0.025` | `0.025` | `0` |
| 2 | `<STEP_2_DATE>` (8 weeks later) | `0.25` | `0.0625` | `0.0625` | `0` |

A penalty `p` multiplies the config score of a gateway by `1 - p`, and the config score multiplies the node performance value, so `0.10` takes 10% off it. The `ws://` penalty stays at `0` until a later client release that the changelog names is in wide use. Its value and date are not set; the changelog announces them.

[Gateway TLS penalties](/operators/tokenomics/mixnet-rewards#gateway-tls-penalties) explains the checks and how to avoid each penalty.
```

The numbers of the table are the N2 starting values, not placeholders.

- [ ] **Step 3: Remove what is not known.** A placeholder must not reach the site. If the release has no version and date, the section cannot be published before the probes are in a release: stop and report it.

- [ ] **Step 4: Wire it into `changelog.mdx`.** Add the import after the three imports of Task 8:

```mdx
import WssOnlyPenaltyAnnouncement from 'components/operators/snippets/wss-only-penalty-announcement.mdx';
```

In the section `## WSS-Only Gateways and the Config Score`, between `<WssOnlyChangelogEntry />` and `### Steps to Bind ...`:

```mdx
### Gateway TLS Penalty Schedule [#gateway-tls-penalty-schedule]

<WssOnlyPenaltyAnnouncement />
```

- [ ] **Step 5: Record how to announce a later step.** Add this to the pull request description, for the person who raises a penalty later: (1) confirm that nym-api receives the orchestrator's probe results (Task 5, step 1), or the scores of nym-api and the orchestrator differ for one node; (2) when a value or a date changes, change the row in `wss-only-penalty-announcement.mdx` and add a dated line at the top of the changelog section, before the deployment value changes; (3) change the deployment value on the date of the row. The code default stays `0.0`.

- [ ] **Step 6: Check and commit.** Run Task 13, steps 1 to 4.
Expected: every command exits `0`, and the marker check prints nothing.

```bash
git add documentation/docs/components/operators/snippets/wss-only-penalty-announcement.mdx documentation/docs/content/operators/changelog.mdx
git commit -m "Operator docs: schedule table for the gateway TLS penalties"
```

### Task 13: Verify the operator docs

Run this task after Tasks 7, 8, 11 and 12, and again before the pull request. All commands run from `documentation/docs`. The scripts are in `documentation/docs/package.json`, and `documentation/README.md` ("Checks") lists what each one checks. The planning checkout had no installed dependencies, so the plan does not quote tool output: record the real output in the pull request.

**Files:**
- No new file. Fixes go into the files of Tasks 7, 8, 11 and 12.

- [ ] **Step 1: Install.** `pnpm i`.
Expected: exit `0`.

- [ ] **Step 2: No marker and no invented value in a published file.**

```sh
grep -rnE "SUPPLIED DURING BUILDING|<RELEASE>|<RELEASE_DATE>|<STEP_[12]_DATE>" content components .nym-codex/snippets
```

Expected: no output. Then read the diff of the docs files once for a penalty number, a date or a version, and confirm that each one is an N2 starting value, came from Task 12, step 1, or from a merged release.

- [ ] **Step 3: Snippet checks and runbook lint.**

```sh
node lib/snippets/records.mts
node lib/snippets/compile.mts
pnpm lint:runbooks
node lib/archetypes/anchors.mts --list | tail -1
```

Expected: the first three exit `0`. `pnpm lint:runbooks` prints each fault with its file and line, and it exits non-zero on a fault in `ansible.mdx`, in the proxy configuration snippets, or in a partial that a how-to page imports. The anchor count is not above the count of Task 11, step 1. A higher count means a link of Tasks 7, 8, 11 or 12 names an anchor that does not exist.

- [ ] **Step 4: Build the site.**

```sh
pnpm build
```

Expected: exit `0`, with no MDX compile error for `changelog.mdx`, `mixnet-rewards.mdx`, `performance-and-testing/index.mdx` or a `wss-only-*.mdx` snippet. This is the command of the `ci-docs` workflow (`.github/workflows/ci-docs.yml:73`). A missing import, an unclosed `<Callout>` or `<Steps>`, or a `<PLACEHOLDER>` outside a code span fails here.

- [ ] **Step 5: Check the links** from the repository root, when `lychee` is installed:

```sh
lychee documentation/docs/ --config lychee.toml --root-dir documentation/docs/content/
```

Expected: no broken link in the files of Tasks 7, 8, 11 and 12. The `ci-docs-linkcheck` workflow runs the link check on the pull request if `lychee` is not installed.

- [ ] **Step 6: Read the pages.** `pnpm dev`, then open the changelog section, both explanation pages, the proxy configuration page and the Ansible page.
Expected: both tabs of the changelog section render with numbered steps, each Validate block shows its command and its expected output, the schedule table has no empty cell, and every link between the five places opens its target.

- [ ] **Step 7: Commit any fix**

```bash
git add documentation/docs
git commit -m "Operator docs: fixes from the docs checks"
```

Skip the commit when the checks needed no fix.

## Acceptance map

| Design acceptance line | Covered by |
|---|---|
| A hostless gateway on Debian 13 or Ubuntu 26.04 with a valid IP certificate on every announced address and port 9000 closed: no penalty | Task 3, step 6 (first row); Task 1 `a_wss_only_mlkem_gateway_gets_no_tls_penalty` |
| Ubuntu 24.04 gateway gets the ML-KEM penalty | Task 3, step 6 (second row); Task 3 `mlkem_fails_against_a_classical_server` |
| A gateway that accepts public `ws://` gets the `ws://` penalty | Task 3 `open_plain_ws_is_reported`; Task 1 `plain_ws_applies_its_penalty` |
| All penalties at zero: scores unchanged | Task 1 `zero_penalties_leave_every_score_unchanged`; Task 4 `default_penalties_reproduce_the_old_scores` |
| A gateway that announces WSS with a certificate for only some announced addresses gets the main penalty | Task 3 `uncovered_address_is_reported`; Task 1 `uncovered_wss_address_applies_its_penalty` |
| A certificate that is present and not valid (expired, untrusted) fails the check; an address that does not answer fails the check; no WSS port fails the check (D14) | Task 3 `expired_certificate_fails_the_check`, `untrusted_certificate_fails_the_check`, `unreachable_address_fails_the_check`, `no_wss_port_fails_the_checks` |
| A key type below P-384 gets the key type penalty (D14, N2) | Task 3 `p256_key_is_reported_as_weak`; Task 1 `weak_certificate_key_applies_its_penalty` |
| The hostname certificate is checked when a hostname is announced (D14) | Task 3 `invalid_hostname_certificate_is_recorded`, `probe_checks_the_ip_and_the_hostname`; Task 1 `hostname_certificate_result_carries_no_penalty` |
| The orchestrator reports the coverage share of entry gateways (N1) | Task 3 `sweep_records_the_coverage_share`, step 6 |
| The orchestrator sends the results to nym-api (N3) | Task 5, step 1 and its submission tests |
| Breakdown shows every factor | Task 2 (`ConfigScore`), Task 5 (`ConfigScoreV2`) |
| Operators can see why their score changed | Task 11 (explanation section), Task 8 (Validate steps that read the breakdown), Task 12 (schedule) |
| A gateway with `ws://` on localhost keeps its liveness results | Task 10, step 5; Task 6, step 1 |
| A forwarded address from a public peer is ignored | Task 9, steps 1 and 6 |
