## Why

Network monitor v3 has only ever been run by Nym: one orchestrator, its agents, results posted to nym-api. Parties other than Nym are about to run orchestrators and agents of their own, submitting only to the performance contract, and that setup has gaps nothing covers today:

- The network monitors contract lets any authorised orchestrator overwrite, revoke or wipe every other orchestrator's agents.
- Revoking an orchestrator removes its agents from the contract, but nym-nodes ignore that message, so the offboarded party's agents keep their privileges on every running node.
- An orchestrator always posts its results to nym-api and does not start until nym-api recognises it, but other operators are expected to submit only to the performance contract. nym-api recognises every orchestrator in the network monitors contract that has announced its identity key, so one that posts anyway is accepted, which is allowed but not expected.
- Agents are one-shot processes kept alive by a shell loop in a container, and the orchestrator guesses its fleet size from a 15 minute window.
- Nym has no way to tell whether another operator's monitor is running well, short of being handed its operator token.
- The start-up balance check passes at 1 NYM, which is about two epochs of submission fees, and the balance is never looked at again.

## What Changes

**Network monitors contract**

- **BREAKING**: `AuthoriseNetworkMonitor` is rejected when the address is held by another orchestrator, `RevokeNetworkMonitor` needs the admin or the orchestrator that authorised the agent, and `RevokeAllNetworkMonitors` is admin-only.
- **BREAKING**: `AuthoriseNetworkMonitor` is rejected when the address is not in canonical form, that is an ipv4 address in its ipv4-mapped ipv6 form, which every node would take for the plain ipv4 entry another orchestrator may hold.
- An orchestrator announces the public URL of its API with a new `UpdateOrchestratorApiUrl { url }`, stored as an optional field on its entry.
- The admin adds and removes audit keys one at a time with new `AddAuditKey { key }` and `RemoveAuditKey { key }`, read back with a new `AuditKeys {}` query, so Nym and trusted community members each hold a key of their own.
- No data migration.

**nym-node**

- A node records which orchestrator authorised each agent and, on `RevokeNetworkMonitorOrchestrator`, removes that orchestrator's agents, as the contract does.

**Orchestrator: operating without nym-api**

- Posting results to nym-api, and the start-up check that nym-api recognises the orchestrator, sit behind a new `--nym-api-submission-enabled` switch, off by default. **BREAKING** for Nym's deployment, which has to turn it on. The switch is temporary: #7398 removes nym-api submission altogether.
- **BREAKING**: a new required `--public-api-url`, announced on chain at start-up when it differs from the stored one.
- **BREAKING**: the orchestrator needs the migrated contract and refuses to start against the old one.

**Orchestrator: fleet**

- It records when each agent's lease ends. An agent counts as alive until 30 seconds after the later of its last request for work and the end of its lease. `--agent-liveness-window` is removed (**BREAKING**).
- Once a day it revokes its own on-chain agents that have not been alive for a day.
- Each one-hop result is stamped with the agent that produced it, in storage and on the results routes.

**Orchestrator: balance**

- **BREAKING**: start-up refuses below 100 NYM, up from 1.
- A background task reads the balance, publishes it as an operator gauge, warns below 100 NYM and logs an error below 20 NYM. Both levels are constants of the build; how often the balance is read is a launch argument.

**Agent**

- **BREAKING**: `run-agent` becomes a persistent process. It announces once, asks for work again as soon as an assignment ends, polls every 5 seconds when idle, exits on a misconfiguration, retries everything else (a result only 3 times before dropping it), and on a shutdown signal cancels its assignment and exits zero. The image's entrypoint `exec`s the binary and `SLEEP_TIME` goes away.
- **BREAKING**: the agent sends a protocol version with its announcement and with every request for work. The orchestrator refuses any other version, or none, with 426, and the agent exits. An agent from before this change is therefore refused.

**Checking a monitor from outside**

- Public, unauthenticated routes: build information, a health route (status, uptime, whether the monitor is running behind) and a summary.
- The summary carries a verdict computed by the orchestrator from five checks, each reported with whether it passed, the per-kind scheduling figures, the agents alive and each agent's recent results, submission health, the five-hop sessions kept and discarded in the epoch scored last, and the settings that decide what the monitor measures and submits.
- Results and aggregates, the routes that read the database, accept the operator token or an audit token: an Ed25519 JWT signed by an audit key, naming the orchestrator as its audience. Prometheus stays behind the operator token alone.
- A new `nym-jwt` crate issues and verifies such tokens, and the shared bearer layer of `nym-http-api-common` gains an optional mode that accepts one beside its static token. The same file stops logging the presented secret at debug level. A token is bounded by its expiry alone: its issue time is not checked, so a holder's clock running ahead of an orchestrator's does not lock the holder out.
- A new `nym-cli network-monitors issue-audit-token` command issues an audit token for one orchestrator from an audit key given as a PEM file, a flag or an environment variable.
- **BREAKING** for nym-credential-proxy, nym-api and nym-node run with an empty token: the shared bearer layer refuses an empty bearer value, which it used to accept when its static token was empty too.
- The verdict is also an operator gauge.

## Capabilities

### New Capabilities

- `network-monitor-summary`: the orchestrator's public health and summary routes, the verdict and its checks, the figures and settings the summary carries, and the rule that nothing public moves in step with a single five-hop run.
- `network-monitor-audit-access`: the audit keys' path from the contract to each orchestrator, the audit token and the rules for issuing and verifying it, the shared bearer layer accepting it, and which orchestrator routes it opens.

### Modified Capabilities

- `network-monitors-contract`: who may authorise and revoke an agent; revoke-all becomes admin-only; the orchestrator's announced API URL; the audit keys, their messages and their query; the stores and queries the contract holds.
- `nym-network-monitor`: the start-up gates; the HTTP surfaces; nym-api submission behind a switch; the persistent agent; the protocol version an agent and its orchestrator must share; how the fleet is counted; the stale-agent sweep; balance monitoring; results stamped with their agent; nym-nodes mirroring an orchestrator's revocation; the configuration surface and the task set.
- `network-monitor-five-hop-liveness`: the session export also accepts an audit token.

## Impact

- Contracts: `contracts/network-monitors` and its common crate; a migration by the admin multisig with no data change. The performance contract is untouched.
- `nym-node`: the agent watcher and the authorised-agents view.
- `nym-network-monitor-v3`: the orchestrator (start-up, HTTP API, agent registry, storage and one migration, three new background tasks, telemetry), the orchestrator requests crate (new response types, the agent on testrun data, the protocol version and its field on two requests), the agent (run loop, shutdown) and its image.
- New crate `common/jwt` (`nym-jwt`); `common/http-api-common` gains a `jwt` feature, off for its four other users (nym-api, nym-node, nym-geolocator, nym-credential-proxy), and refuses an empty bearer value for all of them, and its public constructor `RequireAuth::new` is removed; validator-client gains the contract's new messages and query.
- `nym-cli` and `nym-cli-commands`: a new `network-monitors` command group, and a dependency on `nym-jwt`.
- nym-api: no code change. It stops receiving results from any orchestrator whose deployment does not set `--nym-api-submission-enabled true`, and its legacy scoring reads those results, so forgetting the switch on Nym's orchestrator is reward-affecting.
- Scoring: nothing in how a node is measured, aggregated or submitted changes.
- Cost for operators: submission fees are estimated at 10 to 16 NYM a day at about 1,000 nodes, paid by each operator.
- Deployment order: the contract migration, then orchestrators and agents together, then nym-nodes.
- Outside this change: Nym's collector and dashboards, operator documentation, publishing binaries, and whether Nym runs two orchestrators of its own before the first external one submits.
