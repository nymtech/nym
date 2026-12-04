## 1. Network monitors contract

- [x] 1.1 Common crate: append `api_url: Option<String>` to `AuthorisedNetworkMonitorOrchestrator`; add `ExecuteMsg::UpdateOrchestratorApiUrl { url }`, `ExecuteMsg::AddAuditKey { key }`, `ExecuteMsg::RemoveAuditKey { key }` and `QueryMsg::AuditKeys {}` with its response type (each key with when it was added); add the errors for an agent address held by another orchestrator, a URL that is empty or over 256 bytes, and a malformed audit key; the URL length limit as a constant
- [x] 1.2 Storage: the audit keys map under `audit-keys`, keyed by the base58 key and holding when it was added; `api_url: None` at both sites that build an orchestrator entry; `authorise_monitor` refuses an address held by another `authorised_by`; `remove_monitor_authorisation` needs the admin or the entry's holder and stays a no-op for a missing entry; `remove_all_monitors` needs the admin
- [x] 1.3 Handlers and queries: the API URL update (sender must be an orchestrator, length only), adding an audit key (admin only, base58 of 32 bytes, a no-op when already held), removing one (admin only, a no-op when absent), the `AuditKeys {}` query; `migrate` and `queued_migrations` stay as they are
- [x] 1.4 Tests for every scenario of the `network-monitors-contract` delta, including an orchestrator entry stored in the old shape reading back with no `api_url`
- [x] 1.5 validator-client: signing methods for the three new messages and a query method for the audit keys, with their arms in the two variant-coverage tests; regenerate the contract's schema

## 2. nym-node

- [x] 2.1 `AuthorisedAgent` carries the orchestrator that authorised it: from `authorised_by` in `parse_contract_entry`, and from the transaction's sender in `parse_announced`
- [x] 2.2 `AuthorisedAgentsView`: remove every entry authorised by a given orchestrator, through the same path as a single revocation so a shared host keeps its privileges until its last entry goes; every write to the view keeps the authoriser, including the whole-set replacement `replace_all` that #7446 adds if it merges first
- [x] 2.3 Watcher: pass the `MsgExecuteContract` sender on `AuthoriseNetworkMonitor`, handle `RevokeNetworkMonitorOrchestrator`, and add the two new variants to the ignored arm
- [x] 2.4 Tests in the view's module for the four scenarios of "Nym nodes mirror the revocation of an orchestrator onto the agents it authorised"

## 3. `nym-jwt` and the bearer layer

- [x] 3.1 New workspace crate `common/jwt` (`nym-jwt`): issue a token for an audience and a lifetime, verify one against a key and an expected audience; EdDSA only, audience required, the key always the caller's
- [x] 3.2 Tests for the five scenarios of "An audit token is an Ed25519 JWT naming its audience and its expiry", with keys from `nym_test_utils`
- [x] 3.3 `nym-http-api-common`: a `jwt` feature; the layer holds a list of accepted tokens checked in order, each a static token or a JWT entry naming the verification keys handle (cloneable, one writer, holding a set) and the audience; `AuthLayer::new` takes one accepted token, `AuthLayer::builder` starts from one and `.or(...)` adds each further one (replaced `AuthLayer::accepting` during 7.4); a JWT is checked against each held key, no key held refuses; an empty bearer value is always refused
- [x] 3.4 Remove the two debug log lines in `bearer_auth.rs` that print the header value and the parsed token
- [x] 3.5 Tests for the scenarios of "The shared bearer layer accepts an audit token beside its static token when configured to" that need no log capture

## 4. Orchestrator: results carry their agent

- [x] 4.1 Migration `08_testrun_agent.sql`, the only one of this change: a nullable agent column on `testrun_in_progress` and on each of the four per-kind result tables
- [x] 4.2 Hand-out and submission: `assign_work` receives the requesting agent's announced ipv4 mixnet address and writes it on the one-hop in-progress rows it creates; storing a result carries it onto the completed row
- [x] 4.3 Requests crate and results routes: the agent on completed and in-progress testrun data, optional, with its OpenAPI schema
- [x] 4.4 The per-agent read for the summary: for each agent, the results of the last hour across the four result tables and how many received nothing on every interface, as plain per-table queries
- [x] 4.5 Tests: a result is stored under the agent its target was handed to; the per-agent counts over a mix of kinds, with rows without an agent counted for nobody

## 5. Orchestrator: configuration and start-up

- [x] 5.1 Launch arguments and `Config`: add `--public-api-url` (required), `--nym-api-submission-enabled` (explicit value, default false), `--audit-key-refresh-interval`, `--stale-agent-sweep-interval`, `--stale-agent-age`, `--balance-check-interval`, each with its environment variable; remove `--agent-liveness-window`; make `--nym-api-endpoint` optional with the network default
- [x] 5.2 Start-up gates in order: the balance against the warning level, a 100 NYM constant; the API URL reconciled after the identity key; the audit keys read, failing start-up when the contract does not know the query; nym-api's recognition checked only while nym-api submission is on
- [x] 5.3 Spawn the result submitter only while nym-api submission is on
- [x] 5.4 Dropped: the balance levels are constants, so no validation is left to test

## 6. Orchestrator: fleet

- [x] 6.1 `KnownAgents`: record the lease end when work is handed out (the kind's lease budget, or the five-hop run timeout); the alive count (within 30 seconds of the later of the last request and the lease end) in place of `seen_within`; when each agent was last alive, for the sweep; removal of revoked agents; drop `agent_liveness_window` from `TelemetryConfig`
- [x] 6.2 The stale-agent sweep task, in the shape of the existing tasks: read this orchestrator's entries from the contract, pick those not belonging to an agent alive within `stale_agent_age` (counting from orchestrator start for agents not yet seen), revoke them in one transaction, drop them from the registry
- [x] 6.3 Tests: the scenarios of "Agent fleet size is reported from recent activity, not from the announcement cache"; the sweep's selection for the five scenarios of "The orchestrator revokes its own agents that have gone, on a slow sweep"

## 7. Orchestrator: audit keys, balance and routes

- [x] 7.1 The audit-key refresher task: read `AuditKeys {}` on its interval into the bearer layer's key handle, keeping the held set when a read fails
- [x] 7.2 The balance monitor task: read the balance on its interval, set a new balance gauge, warn or log an error against the two levels (constants: warning 100 NYM, shared with 5.2, and error 20 NYM)
- [x] 7.3 Requests crate: route constants and response types for build information, health and the summary, in the shapes the design gives under "Public response shapes", with their OpenAPI schemas; the checks type documents each field with what its check verifies, what a failure means and when the field is absent, and carries the reader's notes on the type, all taken from design Decision 10
- [x] 7.4 Router: build information outside every layer (health and summary join it in 8.4, with their handlers); results and aggregates behind the operator token or an audit token whose audience is the orchestrator's identity key; Prometheus behind the operator token alone; the agent routes unchanged
- [x] 7.5 Tests over the built router: no token reaches build information and not the results; an audit token reaches results and aggregates and neither Prometheus nor the agent routes
- [x] 7.6 Protocol version: the constant in the requests crate, starting at 1, with a doc comment saying when to raise it; a required `protocol_version` field on the announce and work requests (a request without one fails to deserialise, 422); the announce and work handlers answer 426, naming both versions, to any other value, before caching, sending a transaction, recording the request or handing out work
- [x] 7.7 Tests for the four scenarios of "An agent and its orchestrator speak the same protocol version or do not speak"

## 8. Orchestrator: summary and verdict

- [x] 8.1 The shared in-memory status, written only by the materialiser: each pass that materialised (its epoch, the epoch length it read, when it completed), recorded after that pass's submission attempt whatever its result; the five-hop sessions kept and discarded at each scoring, as the five-hop step returns them; the newest fully sent epoch with the coverage it was sent under, as the submitter returns it
- [x] 8.2 The verdict as a function of one telemetry pass's figures, the status and the configuration: the five checks of design Decision 10, each left out when it does not apply
- [x] 8.3 The telemetry pass builds the summary (each test's settings and figures, agents alive, per-agent figures, what the materialiser recorded, the submission and config-score settings), computes the verdict as the summary's status, sets a new running-behind gauge and stores the snapshot
- [x] 8.4 Handlers: health (status, uptime from the process start, running behind or `true` before the first pass, always 200) and summary (the stored snapshot in its wrapper, absent before the first pass), routed beside build information outside every layer
- [x] 8.5 Tests: health and summary answer a request without a token; every scenario of "The verdict says whether the monitor is running behind, and reports every check it made"; a switched-off kind in the summary; five-hop counts absent until an epoch is scored; submission health absent while submission is off

## 9. Agent

- [x] 9.1 `run-agent` as the loop: announce once, then request and execute until stopped, waiting 5 seconds after an empty assignment, sending the protocol version on the announcement and on every work request; no one-shot path remains
- [x] 9.2 The answers of design Decision 13's table: exit non-zero on any client error (4xx, a 404 included) to the announcement or a work request, a 400 to a work request included (the restart announces again), and on an assignment the agent cannot execute; drop a result the orchestrator refuses with any client error; when the orchestrator is away (no answer, a 5xx, an unreadable body) wait 5 seconds and retry, for good for the announcement and a work request, 3 times for a result before dropping it
- [x] 9.3 Stop signal: cancel the assignment and exit zero, with no check for the signal where results are submitted
- [x] 9.4 Image: `entrypoint.sh` replaces itself with the agent; `SLEEP_TIME` removed from the script and the Dockerfile
- [x] 9.5 Dropped: each answer is one match arm over a two-line classification, and the agent's scenarios would need a fake orchestrator for little gain

## 10. Verification and close-out

- [x] 10.1 `cargo fmt`; `cargo check --all-targets` and the tests of the contract and its common crate, validator-client, the touched nym-node modules, `nym-jwt`, `nym-http-api-common` with and without `jwt`, the requests crate (also with `--features openapi`), the orchestrator and the agent; a build of nym-api, nym-geolocator and nym-credential-proxy, the bearer layer's other users
- [x] 10.2 Build the contract's optimised wasm and validate it (`make contracts`)
- [x] 10.3 Read the diff against every scenario of the five delta specs, and record in the design which scenarios are left untested and why
- [x] 10.4 Dropped from the change: the migrated contract exists only in QA, so the manual run moves to a QA checklist in the pull request description (10.5)
- [x] 10.5 Pull request description: every route added or whose access changes; the three contract rules that narrow; the launch arguments added and removed as a table; the warning that Nym's orchestrator must set `--nym-api-submission-enabled true`; the 100 NYM start-up minimum; the agent's new process model and what a deployment changes for it; the deployment order; the fee estimate with the note that it is not measured; a QA checklist against the migrated contract: an orchestrator and one agent, the three public routes without a token, results with the operator token and with a token issued by `nym-jwt`, a stop signal sent to the agent mid-wave, after which the agent exits zero and its nodes are tested again once their leases end, and the revocation of a test orchestrator, after which a running node drops its agents
- [x] 10.6 Sync the main specs by hand (the delta removes and renames requirements), edit the `## Purpose` text of `nym-network-monitor`, which still says agents are one-shot, check `git diff openspec/specs` line by line, and archive the change in the pull request with `--skip-specs`

## 11. Review follow-ups

- [x] 11.1 Contract: refuse an `AuthoriseNetworkMonitor` whose address is not in canonical form (`AgentAddressNotCanonical`), with its test; one loader shared by the two orchestrator update methods; drop the two revoke-all tests the admin-only rule made redundant; a harness method that authorises an agent as a given orchestrator; rebuild and validate the optimised wasm
- [x] 11.2 `nym-jwt` and the bearer layer: `verify_token` accepts a token whose issue time lies ahead of the verifier's clock, with its test, and names its key parameter `verification_key`; `RequireAuth::new` removed; `AuthLayerBuilder` placed after the `Layer` impl
- [x] 11.3 nym-node: the one-line `canonical()` helper inlined
- [x] 11.4 Agent and orchestrator: the waves' `report` closure returns nothing, now that a submission's failures are handled where it is sent; the router-builds test removed, covered by the router tests
- [x] 11.5 `nym-cli network-monitors issue-audit-token`, taking the audit key from a PEM file, a flag or `NYM_AUDIT_PRIVATE_KEY`
- [x] 11.6 Sync the contract and audit-access specs (main and archived), the design, the proposal and the pull request description
