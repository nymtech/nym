## RENAMED Requirements

- FROM: `### Requirement: The orchestrator runs seven long-lived tasks and rehydrates its agent set from the contract at startup`
- TO: `### Requirement: The orchestrator runs its long-lived tasks under one shutdown manager and rehydrates its agent set from the contract at startup`

## ADDED Requirements

### Requirement: Nym nodes mirror the revocation of an orchestrator onto the agents it authorised

A Nym node SHALL record, for every agent entry it holds, the orchestrator that authorised it: the entry's `authorised_by` whenever it loads the set from the contract, and the sender of the `AuthoriseNetworkMonitor` transaction on a live update. Its contract event subscription SHALL additionally dispatch `RevokeNetworkMonitorOrchestrator { address }`, on which the node MUST remove every agent entry recorded as authorised by `address`, exactly as if each had been revoked individually, and MUST leave every other entry in place.

The contract deletes an orchestrator's agents when the admin revokes it. A node that ignored that message kept the offboarded party's agents, with their replay bypass and unmetered gateway sessions, until its next restart, so offboarding needed a second step that nothing enforced. The sender of a successful authorisation is the entry's holder, because the contract refuses an authorisation naming an address another orchestrator holds, so the two sources of the record agree.

A node sees only messages sent to the contract directly. The admin's messages are seen because the admin is an account that sends them itself; were the admin ever a contract, its messages would reach the network-monitors contract nested inside another and no node would mirror them. A node that predates this requirement keeps the old behaviour.

#### Scenario: Revoking an orchestrator removes its agents from a running node
- **WHEN** the admin revokes an orchestrator and the node ingests the `RevokeNetworkMonitorOrchestrator` event
- **THEN** the node removes every agent entry that orchestrator authorised, so their handshakes fail, their replays are dropped and their client sessions are metered like any other

#### Scenario: Other orchestrators' agents are untouched
- **WHEN** a node holding the agents of two orchestrators ingests the revocation of one of them
- **THEN** the other orchestrator's agents keep every privilege

#### Scenario: An agent loaded at start-up is removed with its orchestrator
- **WHEN** a node loaded an agent entry from the contract at start-up and later ingests the revocation of the orchestrator named in that entry's `authorised_by`
- **THEN** the entry is removed

#### Scenario: An agent authorised while the node ran is removed with its orchestrator
- **WHEN** a node ingested an `AuthoriseNetworkMonitor` event sent by an orchestrator and later ingests that orchestrator's revocation
- **THEN** the entry is removed, the node having recorded the transaction's sender as its authoriser

### Requirement: Results are posted to nym-api exactly when enabled in the configuration

The orchestrator SHALL post results to nym-api exactly when its configuration enables nym-api submission, which is off by default and MUST be expressible as an explicit value. With it off, the orchestrator MUST NOT check at start-up that nym-api recognises it, MUST NOT spawn the result submitter, and posts nothing to nym-api. With it on, the start-up check and the requirement "Completed testruns are submitted to nym-api in signed, monotonic batches with at-least-once delivery" apply unchanged. The identity key reconciliation at start-up MUST run in both cases.

An orchestrator run by a party other than Nym is expected to submit only to the performance contract, so it posts nothing to nym-api unless its operator turns that on, and the check that nym-api recognises it matters only to an orchestrator that posts. nym-api recognises every orchestrator in the network-monitors contract that has announced its identity key, so one that is switched on is accepted and its results count in nym-api's scoring beside Nym's; that is allowed, not prevented. The identity key is still announced because it is the audience an audit token names. Each stream's watermark is left where it is while the switch is off, so an orchestrator switched on later resumes from it.

#### Scenario: An orchestrator not posting to nym-api starts without nym-api's recognition
- **WHEN** nym-api submission is off and nym-api does not list the orchestrator's identity key as a known monitor
- **THEN** start-up continues, no result submitter is spawned and nothing is posted to nym-api

#### Scenario: An orchestrator posting to nym-api is gated as before
- **WHEN** nym-api submission is on and nym-api does not list the orchestrator's identity key as a known monitor
- **THEN** start-up aborts

#### Scenario: The identity key is announced either way
- **WHEN** nym-api submission is off and the identity key announced on chain differs from the orchestrator's local key
- **THEN** the orchestrator submits `UpdateOrchestratorIdentityKey` before serving

### Requirement: The orchestrator announces the public URL of its API on chain

The orchestrator SHALL take the public URL of its HTTP API as a required launch argument and MUST refuse to start without one. It MUST NOT derive the URL from the address it binds to. At start-up it MUST compare that URL with the `api_url` its entry carries in the network-monitors contract and, when the entry has none or a different one, submit `UpdateOrchestratorApiUrl` with the configured URL. It MUST announce the URL as parsed, accepting any scheme: a URL without a path is announced with a trailing `/`, and a value that does not parse as a URL is refused at start-up.

Every orchestrator, Nym's own included, therefore says where it can be reached, and anyone can read its public routes or present an audit token to it from the contract alone. The URL is the operator's to state because the orchestrator cannot know it: it serves plain HTTP on a bind address behind whatever the operator puts in front of it. The scheme is not checked for the same reason. A URL that is not `https` is the concern of whoever would send a token to it.

#### Scenario: Start-up fails without a public URL
- **WHEN** the orchestrator is launched without its public API URL
- **THEN** start-up aborts before any transaction is sent

#### Scenario: An unchanged URL sends no transaction
- **WHEN** the orchestrator's entry in the contract already carries the configured URL
- **THEN** start-up continues without sending `UpdateOrchestratorApiUrl`

#### Scenario: A changed URL is announced before serving
- **WHEN** the orchestrator's entry carries no `api_url`, or one that differs from the configured URL
- **THEN** the orchestrator submits `UpdateOrchestratorApiUrl` with the configured URL, and only then continues start-up

### Requirement: The agent is a persistent process that announces once and asks for work in a loop

The `run-agent` path SHALL be a long-lived process: it builds an orchestrator client with a bearer token, loads its x25519 noise key, announces itself once, and then requests assignments until it is told to stop. When an assignment is returned it MUST execute it and request the next one as soon as it ends. When the assignment is empty it MUST wait 5 seconds and ask again; that wait is a constant of the build. An assignment is ONE stress target, a WAVE of liveness targets executed concurrently, or a ROUTE RUN; in the wave case each target's result MUST be submitted as soon as that target finishes rather than at the end of the wave, and a route run's sessions are submitted together when the run ends, as `network-monitor-five-hop-liveness` specifies. There MUST be no one-shot variant of `run-agent` beside the loop. The agent's container entrypoint MUST replace itself with the agent process, so that a stop signal sent to the container reaches the agent.

The agent MUST be able to execute every test kind, and the route run, that the orchestrator may assign, since the orchestrator is the party that chooses. The agent binary MUST also provide `build-info`, a `keygen` subcommand that generates ONLY an x25519 noise key (no ed25519 key), and a `test-node` subcommand that runs a single manual test against an explicitly-specified node bypassing the orchestrator (with no `node_id`).

An agent that keeps asking is what lets the orchestrator know its fleet: every agent is either holding a lease or polling, so one that has done neither for a short while has gone. It also needs no container runtime to keep it going, only something to restart it if it dies. One mode rather than two keeps that true for every agent in a fleet.

#### Scenario: An assignment is followed by the next request
- **WHEN** the agent has executed every target of an assignment and submitted each result
- **THEN** it requests another assignment at once, without announcing itself again and without exiting

#### Scenario: An idle agent polls every five seconds
- **WHEN** the agent receives an empty assignment
- **THEN** it waits 5 seconds and requests an assignment again

#### Scenario: A wave's results are submitted as they complete
- **WHEN** one target of a liveness wave finishes while others are still running
- **THEN** its result is submitted immediately rather than being held until the wave ends

#### Scenario: A route run is executed and submitted once
- **WHEN** the agent receives a route run
- **THEN** it runs one client session per gateway of the run concurrently, submits them in one submission when the run ends, and requests another assignment

### Requirement: The agent exits on a misconfiguration and retries everything else

The agent SHALL exit with a non-zero status when the orchestrator answers the announcement or a request for work with a client error (4xx): among them 401 for a wrong token, 426 for a different protocol version, 400 to the announcement for a malformed address pair, and 400 to a request for work for an agent it does not know or has not announced. A 404 counts as a client error although the client reports it without a status. The agent SHALL also exit with a non-zero status when it cannot execute an assignment it was handed: an invalid assignment, a probe that cannot be built or a listener that cannot bind. When the orchestrator refuses a result with any client error, the agent MUST drop that result, log the refusal and carry on; a 409 there means the result's lease ended before it arrived. When the announcement or a request for work fails to connect, or is answered with a server error or a body that cannot be read, the agent MUST wait 5 seconds and make the same call again. When a result submission fails in the same way, the agent MUST wait 5 seconds and submit it again, at most 3 times, and then drop it.

A wrong token, a different protocol version, a malformed address pair or a wrong URL cannot fix itself, and an agent that kept retrying would sit idle and silent. Exiting turns it into a restart loop its supervisor shows. An agent whose authorisation went while it kept running, removed from the contract before an orchestrator restart or revoked by the stale-agent sweep after a day out of reach, finds out from the refused work request; it exits too, and the announcement its restart makes authorises it again, so one rule covers every client error. A 401 on a submission is not where any of that is decided: the token was accepted at the request for work just before, so the orchestrator has been restarted with another one, and the next request for work meets the same 401 and exits. Everything else is the orchestrator being away for a while. A result is retried only 3 times, enough to ride out a blip, because a wave held until the orchestrator returns would keep the agent from new work for results whose leases run out meanwhile. An assignment the agent cannot execute is left to the supervisor too, whose backoff limits how often a persistent fault leases a wave nobody tests.

#### Scenario: A wrong token stops the agent
- **WHEN** the orchestrator answers the agent's announcement with 401
- **THEN** the agent exits with a non-zero status

#### Scenario: A malformed address pair stops the agent
- **WHEN** the orchestrator answers the agent's announcement with 400
- **THEN** the agent exits with a non-zero status

#### Scenario: A different protocol version stops the agent
- **WHEN** the orchestrator answers the agent's announcement or a request for work with 426
- **THEN** the agent exits with a non-zero status

#### Scenario: An agent the orchestrator no longer knows is announced again by its restart
- **WHEN** the orchestrator answers a request for work with 400
- **THEN** the agent exits with a non-zero status, and once restarted it announces itself again before requesting work

#### Scenario: A result that missed its lease is dropped
- **WHEN** the orchestrator answers a result submission with 409
- **THEN** the agent drops that result and requests another assignment when the rest of its assignment has ended

#### Scenario: An orchestrator that is away is waited for
- **WHEN** a request for work fails to connect
- **THEN** the agent waits 5 seconds and requests work again, for as long as it takes

### Requirement: An agent and its orchestrator speak the same protocol version or do not speak

The crate that defines the requests and responses exchanged by the agent and the orchestrator SHALL define one protocol version, a number that MUST be raised whenever a request, an assignment or a result changes in a way a build of the other side from before the change cannot read. The agent MUST send the version it was built with on its announcement and on every request for work. The orchestrator MUST refuse an announcement or a request for work that carries a different version with 426 and a body naming both versions, before touching any state: nothing is cached, no transaction is sent, no assignment is handed out, and the agent is not recorded as having asked for work. The version is a required field, so a request without one cannot be read and is refused with 422, as any malformed request is. The version is not sent with a result, and MUST NOT be served on any route.

Two builds that disagree about the shape of an assignment or a result otherwise find out one refused result at a time, with the agent busy measuring what the orchestrator then throws away. Checked at the first message, the disagreement stops the agent at once, and its supervisor shows it. The check is on every request for work and not only on the announcement because a persistent agent announces once: an orchestrator replaced underneath a running fleet would otherwise never look again. Results need no check, since an agent that failed it holds no assignment. The versions have to be equal, not merely compatible, because an orchestrator and its agents are deployed together, and one rule is easier to keep true than a range. The version the agent's client already sends in its `User-Agent` is the workspace's, which moves with releases and not with these types, so it is not what is compared.

An orchestrator from before this requirement ignores the field, so a newer agent talking to one is not checked.

#### Scenario: An agent built with another version is refused at its announcement
- **WHEN** an agent announces itself with a protocol version that differs from the orchestrator's
- **THEN** the orchestrator answers 426 naming both versions, and nothing is cached or written on-chain

#### Scenario: A running agent is cut off when its orchestrator moves on
- **WHEN** an announced agent requests work from an orchestrator whose protocol version now differs from the agent's
- **THEN** the orchestrator answers 426, hands out no assignment and does not record the request

#### Scenario: An agent that sends no version is refused
- **WHEN** an agent built before the version existed announces itself or requests work
- **THEN** its request cannot be read and is refused with 422, and nothing is cached, written on-chain or recorded

#### Scenario: Matching versions go unnoticed
- **WHEN** an agent announces itself and requests work with the orchestrator's own protocol version
- **THEN** both calls are handled as they would be without the check

### Requirement: On a stop signal the agent cancels its assignment and exits

On a stop signal the agent SHALL cancel the assignment it is executing and SHALL exit with status zero, since a requested stop is a normal end that a supervisor should neither mark as failed nor restart. The targets it held stay leased until their leases end, as for an agent that crashed, and are then assigned again. No check for the signal is made where results are submitted: submissions end when the process does.

Cancelling a probe makes it end early with its remaining packets unsent or unreceived, and what it measured up to then looks exactly like a node that lost them. A probe that ends in the moment between the signal and the process stopping is still submitted and scores a working node down for that run, which is accepted. Finishing the assignment before exiting was rejected because a stop would then take up to the longest lease.

#### Scenario: A stop mid-wave cancels the wave
- **WHEN** a stop signal arrives while some targets of a liveness wave are still being probed
- **THEN** the probes of those targets are cancelled, and the agent exits with status zero

#### Scenario: A result submitted before the signal stands
- **WHEN** a target's result was submitted before the stop signal arrived
- **THEN** it is stored as any other result

#### Scenario: The interrupted targets are tested again
- **WHEN** an agent exits on a stop signal while holding leases
- **THEN** each lease ends at its deadline and its node becomes eligible for assignment again

### Requirement: The orchestrator revokes its own agents that have gone, on a slow sweep

Every `stale_agent_sweep_interval` (default 24 hours) the orchestrator SHALL read from the network-monitors contract the agent entries whose `authorised_by` is its own address, and revoke every such entry whose address does not belong to an agent that was alive within the last `stale_agent_age` (default 24 hours), sending one `RevokeNetworkMonitor` per address in a single transaction. An agent the orchestrator has not seen since it started counts as last alive when the orchestrator started. A revoked agent MUST be dropped from the in-memory registry. A sweep that finds nothing to revoke MUST send no transaction, and a sweep that fails is tried again at the next interval.

Without it, an address an agent no longer uses stays authorised for good, and every node keeps granting it the replay bypass, which whoever next holds that address inherits. The sweep reads the contract rather than the registry because two kinds of leftover never enter the registry: the ipv6 address an agent announced before it changed, and entries that formed no pair when the registry was rebuilt at start-up. It runs rarely because each revocation is a transaction and a wrongly revoked agent costs another: an agent revoked while it was away announces again when it returns. The alive record is in memory, so an orchestrator restarted more often than `stale_agent_age` never revokes anything.

#### Scenario: An agent that has gone is revoked
- **WHEN** a sweep runs and one of the orchestrator's agents has not been alive for longer than `stale_agent_age`
- **THEN** both of that agent's addresses are revoked in one transaction and the agent is dropped from the registry

#### Scenario: An agent that is working is kept
- **WHEN** a sweep runs while an agent holds a lease
- **THEN** neither of its addresses is revoked

#### Scenario: Nothing is revoked on the strength of a restart
- **WHEN** the orchestrator restarted less than `stale_agent_age` ago and a sweep runs
- **THEN** no entry is revoked, whether or not its agent has been seen since the restart

#### Scenario: A leftover entry outside the registry is revoked
- **WHEN** the contract holds an entry this orchestrator authorised that belongs to no agent in its registry, and the orchestrator has been running for longer than `stale_agent_age`
- **THEN** the sweep revokes it

#### Scenario: Another orchestrator's agents are not touched
- **WHEN** a sweep runs while the contract also holds entries another orchestrator authorised
- **THEN** none of them is named in the transaction

### Requirement: The orchestrator watches its own balance and says so before it runs out

Every `balance_check_interval` (default 10 minutes) the orchestrator SHALL read the balance of its signing account, publish it as a gauge in its Prometheus exposition, log a warning while it is below its warning level of 100 NYM and log an error while it is below its error level of 20 NYM. Both levels are constants of the build. It MUST keep running at any balance. A read that fails MUST be logged and leaves the gauge as it was. The balance MUST NOT be served on any route other than the Prometheus one, and MUST NOT be a check of the verdict that `network-monitor-summary` specifies.

Submitting an epoch to the performance contract is estimated to cost between 0.4 and 0.7 NYM at about a thousand nodes, so the warning level is roughly a week of fees and the error level a day or two. The start-up gate uses the warning level, so an orchestrator never refuses to start in a state it was not already warning about. The balance stays off every other route because anyone who needs it can read the account on chain, the orchestrator's address being in the network-monitors contract.

#### Scenario: A low balance is warned about
- **WHEN** a balance read finds less than the warning level and no less than the error level
- **THEN** the orchestrator logs a warning naming the balance and keeps running

#### Scenario: A very low balance is an error and not a stop
- **WHEN** a balance read finds less than the error level
- **THEN** the orchestrator logs an error naming the balance and keeps running

#### Scenario: A topped-up account clears within one interval
- **WHEN** the account is funded above the warning level
- **THEN** from the next balance read on, the gauge shows the new balance and nothing is logged about it

#### Scenario: The balance is on no public or audit route
- **WHEN** the summary, the health route, the results or the aggregates are read
- **THEN** none of them carries the orchestrator's balance

### Requirement: Every one-hop result records the agent that produced it

When the orchestrator hands out a one-hop assignment it SHALL record, on each in-progress row it creates, the agent the assignment went to, named by the ipv4 mixnet address that agent announced, and MUST carry it onto the completed testrun stored when the result arrives. The results routes MUST serve it with every in-progress and completed testrun. A testrun stored before the column existed carries no agent. No request or response between the agent and the orchestrator changes for this.

The orchestrator already resolves the requesting agent before it hands out work, and a result is accepted only while the lease it was handed under is live, so the agent on the in-progress row is the one that produced the result. Until now nothing stored which agent ran a test, so an agent failing every node it tested could not be told apart from the nodes failing.

#### Scenario: A result is stored with the agent its target was handed to
- **WHEN** an agent is handed a wave and submits the result of one of its targets
- **THEN** the completed testrun carries that agent's announced ipv4 mixnet address

#### Scenario: A testrun in progress names its agent
- **WHEN** the in-progress testruns are read while an agent holds a lease
- **THEN** each of that agent's rows carries its announced ipv4 mixnet address

#### Scenario: An older testrun has no agent
- **WHEN** a testrun stored before agents were recorded is read
- **THEN** it is served with no agent rather than a guessed one

## MODIFIED Requirements

### Requirement: The orchestrator gates startup on chain balance, contract authorisation, identity-key reconciliation, and nym-api recognition

Each network-monitor orchestrator SHALL be an independent daemon holding an ed25519 identity keypair and a Nyx (bip39) account. On startup it MUST complete the following gates in order before serving, aborting startup on any failure: initialise its SQLite database; build a direct-signing nyxd client from its mnemonic; verify its signing account holds at least the balance warning level of 100 NYM, to cover its on-chain transaction fees; verify its bech32 address is present in the network-monitors contract's authorised-orchestrator set, retrying up to `chain_authorisation_check_max_attempts` (default 10) spaced by `chain_authorisation_check_retry_delay` (default 1 minute); only when its configuration enables performance submission, verify its account is an authorised network monitor in the performance contract, with the same retry budget, as `network-monitor-contract-submission` specifies; reconcile its announced identity key, submitting an `UpdateOrchestratorIdentityKey` transaction and sleeping 30 seconds when the on-chain key differs from (or is missing versus) its local key; reconcile its announced API URL, submitting an `UpdateOrchestratorApiUrl` transaction when the on-chain URL differs from (or is missing versus) its configured public URL; read the audit keys from the contract, as `network-monitor-audit-access` specifies; and, only when its configuration enables nym-api submission, verify nym-api recognises it as authorised via the `known-monitors` self-check endpoint.

A fleet MAY run more than one orchestrator, and more than one party MAY run one; each orchestrator manages only the agents it authorised (`authorised_by == self`), a boundary the contract enforces, as `network-monitors-contract` specifies.

The orchestrator needs a network-monitors contract that knows the audit keys query and the API URL message. Against one that does not, the audit keys read fails and startup aborts, so an orchestrator never runs unannounced or closed to audit without saying so.

#### Scenario: An unauthorised orchestrator does not start serving
- **WHEN** an orchestrator's bech32 address is not in the contract's authorised set after the configured retries
- **THEN** startup aborts and no HTTP server or background task begins

#### Scenario: A stale on-chain identity key is reconciled before serving
- **WHEN** the identity key announced on-chain differs from the orchestrator's local key
- **THEN** the orchestrator submits `UpdateOrchestratorIdentityKey`, waits for it to take effect, and only then continues startup

#### Scenario: Insufficient balance aborts startup
- **WHEN** the signing account holds less than the balance warning level
- **THEN** startup aborts before any agent can be authorised on-chain

#### Scenario: A restart at a low balance does not start
- **WHEN** an orchestrator that was running with a balance between its error and warning levels is restarted
- **THEN** startup aborts until the account is funded above the warning level

### Requirement: The orchestrator exposes agent and operator HTTP surfaces on separate bearer tokens

The orchestrator SHALL protect its HTTP API with static shared-secret bearer tokens, using two distinct tokens: `agents_token` for the agent surface (`POST /v1/agent/announce`, `POST /v1/agent/request-work-assignment`, and `POST /v1/agent/submit-work-result`, which takes a result of every kind of work: one one-hop target's result, or a route run's sessions) and `metrics_and_results_token` for the operator surface (the read-only `GET /v1/results/*` and `GET /v1/aggregates/*` endpoints and `GET /v1/metrics/prometheus`). The root path MUST redirect to Swagger. These bearer tokens authenticate the caller as "a trusted agent" or "a trusted operator"; they are NOT per-agent identities or signatures, and the on-chain allow-set is what actually authorises an agent to probe nodes (enforced at announce-time contract writes and at nym-api ingestion, not at this HTTP layer).

The endpoints under `/v1/results` and `/v1/aggregates` MUST additionally accept an audit token in place of the `metrics_and_results_token`, as `network-monitor-audit-access` specifies; `GET /v1/metrics/prometheus` and the agent surface MUST NOT. The build information, health and summary routes that `network-monitor-summary` specifies MUST require no token.

#### Scenario: The agent and operator surfaces require different tokens
- **WHEN** a caller presents the `agents_token` to a `/v1/results/*` endpoint
- **THEN** the request is rejected, because that surface requires the `metrics_and_results_token`

#### Scenario: Bearer auth is not an on-chain authorisation
- **WHEN** an agent presents a valid `agents_token`
- **THEN** it may call the agent endpoints, but whether nodes accept its probes still depends on its on-chain authorisation, not on the token

#### Scenario: The public routes sit outside both tokens
- **WHEN** a caller presents no token to the health route and to a `/v1/results/*` endpoint
- **THEN** the health route answers and the results endpoint rejects the request

### Requirement: The subsystem's behaviour is governed by orchestrator and agent configuration surfaces with defined defaults

The orchestrator SHALL be configured with the following defaults: `test_interval` 2 hours, `test_timeout` 5 minutes, `node_refresh_rate` 2 hours, `node_info_query_timeout` 10 seconds, `testrun_eviction_age` 7 days, `result_submission_interval` 15 minutes, `result_submission_batch_size` 50, `number_of_concurrent_node_queries` 32, `chain_authorisation_check_max_attempts` 10, `chain_authorisation_check_retry_delay` 1 minute, `metrics_refresh_interval` 15 seconds, `lease_release_interval` 30 seconds, `retention_sweep_interval` 1 hour, `audit_key_refresh_interval` 10 minutes, `stale_agent_sweep_interval` 24 hours, `stale_agent_age` 24 hours, `balance_check_interval` 10 minutes, and an HTTP bind of `0.0.0.0:8080`; plus required secrets (`agents_token`, `metrics_and_results_token`, the bip39 `mnemonic`, and the base58 ed25519 `private_key`) and required endpoints (`public_api_url` and `database_path`). `rpc_url`, the mixnet and network-monitors contract addresses and `nym_api_endpoint` are optional and fall back to the network's defaults. `metrics_refresh_interval` MUST NOT exceed the deployment's Prometheus scrape interval, or sampled series go stale between scrapes. `lease_release_interval` MUST NOT exceed the shortest configured lease budget, since every lease held past its deadline is a node excluded from assignment; configuration SHALL fail rather than accept a value that cannot satisfy this. The balance warning and error levels are constants of the build, as the balance monitoring requirement states, not configuration.

The orchestrator MUST additionally carry an enable flag for posting results to nym-api, defaulting to OFF and expressible as an explicit value. There is no `agent_liveness_window`: how long an agent may stay silent after its last request for work or the end of its lease before it stops counting as alive is 30 seconds, a constant of the build, as is the 5 seconds an idle agent waits between requests for work. The two have to agree across a fleet and nothing about a deployment changes the right value, so neither is a knob.

Where a knob governs a per-kind behaviour it MUST be expressible per kind, except that the two liveness kinds share one staleness interval, one lease budget and one enable flag, and that the two stress kinds share one staleness interval and one lease budget. The orchestrator MUST additionally carry, for the liveness kinds: a staleness interval (defaulting well below the stress `test_interval`, so that liveness tracks v1's cadence) of 15 minutes, a lease budget used as the in-progress `expires_at` (which MUST bound one concurrent wave, not the sum over its targets, and MUST therefore cover the slower of the two probes) of 1 minute, a wave size PER KIND - 100 for `mixnode_liveness` and 50 for `gateway_liveness`, since a wave is one concurrent batch and a gateway target costs the agent a live client session where a mixnode target costs a Noise connection - and an enable flag allowing both liveness kinds to be switched off without a code change, i.e. by configuration and a restart rather than by a build, defaulting to ON and therefore expressible as an explicit value rather than as a bare presence flag, since a flag that can only be switched on cannot be switched off by a deployment. `test_interval` and `test_timeout` are the staleness interval and lease budget of both stress kinds, so the lease MUST cover the slower of the two runs, which is the gateway one. The orchestrator MUST also carry an enable flag for each stress kind, one for `mixnode_stress` and one for `gateway_stress`, each defaulting to ON and expressible as an explicit value for the same reason.

The agent SHALL be configured with the following defaults: `mixnode_stress_sending_duration` 30 seconds, `mixnode_stress_waiting_duration` 5 seconds, `packet_delay` 50 milliseconds (which MUST be non-zero), `mixnode_stress_target_rate` 1000 packets/second, `reuse_header` true, `egress_connection_timeout` 5 seconds, `noise_handshake_timeout` 3 seconds, `mixnode_stress_sending_batch_size` 50, and a listener bind of `[::]:9000`; plus the required orchestrator URL, orchestrator bearer token, announced ipv4 host address, announced ipv6 host address, shared announced port, and noise-key path. Of these, the four `mixnode_stress_*` knobs are the MIXNODE stress profile, named for it so that none can be read as a gateway stress knob. The agent MUST additionally carry a liveness profile: a per-target packet count, a PER-TARGET send rate (never an aggregate budget divided across the wave), a straggler wait, and a per-target timeout; and a gateway stress profile of its own: a target rate, a sending duration, a batch size, a straggler wait and a per-target timeout, each a knob separate from the mixnode stress one of the same meaning. All knobs MUST be overridable by CLI flag or environment variable.

The liveness profile's initial values are PROVISIONAL, chosen for score granularity rather than measured against agent hardware: a per-target packet count of 50 (giving 2% granularity against v1's three packets per route), a per-target rate of 50 packets/second, a straggler wait of 5 seconds, a per-target timeout of 30 seconds, and wave sizes of 100 mixnode targets and 50 gateway targets. The rate is well below the stress profile's 1000 packets/second, so no target is under load, and it puts a target's send window at about one second, which is as long as a probe asking whether a node forwards at all has any reason to hold one open. A full mixnode wave therefore emits 5000 packets/second for roughly that second, about 15 Mbps at the probe's `AckPacket` sizing, while totalling 5000 packets against a stress run's 30000. The packet count is sized for the interpretability of a SINGLE run on the operator read surface, not for statistical power, which comes from the cadence: at a 15-minute interval a node contributes on the order of a hundred runs to each daily aggregation window. Because they are provisional, every one of them MUST be tunable in a deployment without a code change, and no behaviour may depend on a specific value: an agent host that cannot sustain a full wave MUST be correctable by configuration alone.

The gateway stress profile's initial values are PROVISIONAL too, and deliberately lenient: a target rate of 200 packets/second held for 30 seconds, so 6000 packets per phase, in batches of 10 so that a dispatch goes out every 50 milliseconds as in the mixnode stress profile, a straggler wait of 5 seconds, and a per-target timeout of 3 minutes. Gateways have never been tested under load, so the rate starts at a fifth of the mixnode profile's and is meant to be raised progressively as runs against real gateways show what they sustain. Every one of these values MUST be tunable in a deployment without a code change, and no behaviour may depend on a specific value. The per-target timeout has to sit inside the stress lease; as with the other per-target timeouts, nothing validates it against the profile or the lease.

The announced pair MUST be validated at configuration time, applying the same rule the orchestrator enforces on announce, so a misconfigured deployment fails immediately rather than on its first announcement. The listener bind default MUST remain dual-stack (`[::]`), since an ipv4-only bind cannot receive the return traffic for a run whose return hop is the agent's ipv6 address, and since one shared listener serves every target of a concurrent wave.

#### Scenario: Defaults match the documented values
- **WHEN** an orchestrator or agent is configured without overriding a given knob
- **THEN** the effective value is the default listed above

#### Scenario: A zero packet delay is rejected
- **WHEN** the agent is configured with a `packet_delay` of zero
- **THEN** configuration construction fails

#### Scenario: A malformed announced address pair is rejected at startup
- **WHEN** the agent is configured with two announced addresses of the same family, or with an ipv4-mapped ipv6 address
- **THEN** configuration construction fails before the agent announces itself

#### Scenario: Liveness can be disabled without a new build
- **WHEN** the orchestrator's liveness enable flag is unset
- **THEN** neither liveness kind is assigned and stress testing continues unaffected

#### Scenario: Mixnode stress can be disabled without a new build
- **WHEN** the orchestrator's mixnode stress enable flag is set to off
- **THEN** no mixnode stress assignment is handed out, and gateway stress and both liveness kinds continue unaffected

#### Scenario: Retuning one stress profile leaves the other untouched
- **WHEN** the agent's gateway stress target rate is overridden
- **THEN** gateway stress runs at the overridden rate and mixnode stress keeps its own configured rate

### Requirement: The orchestrator runs its long-lived tasks under one shutdown manager and rehydrates its agent set from the contract at startup

On a successful startup the orchestrator SHALL rebuild its in-memory agent registry from the contract (all agents whose `authorised_by` equals its own address) and then spawn its long-lived tasks under a shutdown manager: an HTTP server (serves continuously); a node refresher on `node_refresh_rate` (default 2 hours, first tick immediate); only while nym-api submission is enabled, a result submitter on `result_submission_interval` (default 15 minutes, first tick offset by one interval); a stale-data eviction task driving two independent timers, `lease_release_interval` (default 30 seconds) and `retention_sweep_interval` (default 1 hour); a chain-capability refresher, waking every 5 minutes (first tick immediate) to re-query the nodes whose cached on-chain standing is missing or due; a materialiser, whose first pass runs immediately and each later pass when the epoch in progress is due to end, or after a one-minute floor when the previous pass failed, the interval could not be read, or the epoch is overdue; a scheduling-telemetry task on `metrics_refresh_interval` (default 15 seconds, first tick immediate); an audit-key refresher on `audit_key_refresh_interval` (default 10 minutes, first tick offset by one interval, the keys having been read at startup); a balance monitor on `balance_check_interval` (default 10 minutes, first tick immediate); and a stale-agent sweep on `stale_agent_sweep_interval` (default 24 hours, first tick offset by one interval). Submission to the performance contract, when on, runs as the last step of the materialiser's pass rather than as a task of its own. The eviction task MUST additionally run one blocking sweep before serving, to release in-progress rows left behind by a prior crash.

#### Scenario: The full task set is spawned after gating
- **WHEN** an authorised orchestrator with nym-api submission enabled finishes its startup gates
- **THEN** it rehydrates its agent set from the contract and spawns the HTTP server, node refresher, result submitter, stale-data eviction, chain-capability refresher, materialiser, scheduling-telemetry, audit-key refresher, balance monitor, and stale-agent sweep tasks

#### Scenario: A prior crash's in-flight rows are released on boot
- **WHEN** the orchestrator restarts with `testrun_in_progress` rows left over from a previous run
- **THEN** one blocking eviction sweep runs before serving to clear timed-out in-progress dispatches

#### Scenario: Telemetry does not depend on the eviction cadence
- **WHEN** the scheduling-telemetry task and the stale-data eviction task are both running
- **THEN** the telemetry task refreshes its series on its own interval, which is shorter than the shortest lease budget, rather than being driven by the eviction sweep

#### Scenario: No result submitter runs while nym-api submission is off
- **WHEN** an authorised orchestrator with nym-api submission off finishes its startup gates
- **THEN** every task above is spawned except the result submitter

### Requirement: Agent fleet size is reported from recent activity, not from the announcement cache

The orchestrator SHALL record, against each agent it knows, when that agent last requested work, stamping it where the request handler already resolves the caller, and, whenever it hands that agent an assignment, when the lease of that assignment ends: the lease budget of the kind handed out, or the run timeout for a route run. An agent is ALIVE until 30 seconds after the later of its last request for work and the end of the lease it was last handed. The orchestrator SHALL publish the number of agents alive. The previously published counts of known and announced agents SHALL be removed, because the agent cache is seeded from every agent ever authorised, is keyed on an announced address that changes when an agent restarts, and is never pruned, so it counts addresses ever seen rather than agents currently working.

An agent asks for work every 5 seconds while it has none and does not ask while it works, so an agent is always either inside a lease or freshly heard from. Thirty seconds tolerates five missed requests, and leaves an agent that worked up to the end of its lease time to submit and ask again without being counted as gone. An idle agent that dies therefore leaves the count within 30 seconds, and a working one 30 seconds after the end of its lease, which is close to the soonest anything can be known about an agent that sends nothing while it works. Both records are in memory, so after an orchestrator restart an agent that was working is not counted until it next asks for work.

This count exists to reveal partial fleet loss, not to size the fleet. Sizing follows from required throughput against the observed request rate and uses no count. What it uniquely shows is a loss that no throughput signal reveals, because work is pulled rather than pushed.

#### Scenario: Losing part of the fleet is visible before it hurts

- **WHEN** some agents stop requesting work while the remainder continue, and the remainder still has capacity to absorb the whole population within its cadence
- **THEN** the alive count falls, even though throughput, pending counts and head lateness are all unchanged, because the surviving agents simply take more work per request

#### Scenario: An agent that stops asking for work leaves the count

- **WHEN** an agent whose lease ended more than 30 seconds ago, or that was never handed one, has made no work request for longer than 30 seconds
- **THEN** it is no longer counted among alive agents, even though it remains in the cache and remains authorised in the contract

#### Scenario: A restarted agent on a new address is not double counted

- **WHEN** an agent restarts and announces a different address, creating a second cache entry
- **THEN** only the entry that is alive is counted, so the fleet size does not grow with restarts

#### Scenario: A working agent is alive although it is not asking

- **WHEN** an agent was handed a stress assignment two minutes ago and has made no request since
- **THEN** it is counted as alive, because the lease it was handed has not ended

#### Scenario: A working agent that died leaves the count 30 seconds after its lease ends

- **WHEN** an agent dies while holding a lease
- **THEN** it is counted as alive until 30 seconds after that lease ends and not after

## REMOVED Requirements

### Requirement: The agent is a one-shot job that announces, requests one assignment, tests, submits, and exits

**Reason**: A one-shot agent needs something outside it to run it again, which in practice was a shell loop in a container, and an orchestrator handing work to agents of unknown cadence can only guess how many it has. The requirement's normative content is replaced by "The agent is a persistent process that announces once and asks for work in a loop", which restates unchanged what an assignment is, how a wave's and a route run's results are submitted, and the subcommands the binary provides.

**Migration**: Run `run-agent` as a long-lived process under a supervisor that restarts it on exit, and drop whatever invoked it repeatedly. The image's entrypoint now replaces itself with the agent, and its `SLEEP_TIME` variable is gone. Orchestrators and agents are deployed together: an agent from before this change sends no protocol version, so an orchestrator of this change refuses it at its first message.
