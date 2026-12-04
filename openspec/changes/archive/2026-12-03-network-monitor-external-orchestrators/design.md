## Context

Network monitor v3 is an orchestrator, a fleet of agents and two contracts. The network monitors contract says who may probe nodes: an admin authorises orchestrators, an orchestrator authorises agents, and every nym-node mirrors the agent set to decide whose probe traffic gets the replay bypass and unmetered gateway sessions. The performance contract takes each monitor's per-epoch figures and commits their median. Until now there has been one orchestrator, Nym's, which also posts every run to nym-api.

Parties other than Nym are about to run orchestrators and agents, submitting only to the performance contract. What shapes this change:

- The network monitors contract was written for one orchestrator. Any authorised orchestrator can overwrite another's agent entry (the save is an upsert keyed by socket address alone), revoke any agent, and revoke all of them.
- A nym-node applies a successful contract message by what it means and skips a failed transaction. It sees only messages sent to the contract directly. It ignores `RevokeNetworkMonitorOrchestrator`, although the contract deletes that orchestrator's agents on it.
- The mainnet admin of the contract is a native 5-signature multisig account, so its messages are sent directly and nodes see them.
- The orchestrator refuses to start unless nym-api lists its identity key, and always spawns the task that posts results to nym-api. nym-api lists every orchestrator in the network monitors contract that has announced its identity key, and its legacy scoring averages every submitter's results equally. #7398 removes nym-api submission and nym-api's intake of it altogether, and lands after this change.
- An agent is a one-shot process: announce, one assignment, exit. The image loops it from a shell script with a 5 second sleep. Under a container runtime the stop signal reaches the shell and never the agent, so a stop is always a kill.
- The orchestrator's HTTP API has two static tokens, one for agents and one for the operator's reads (results, aggregates, Prometheus). Both go through the bearer layer of `nym-http-api-common`, which nym-api, nym-node, nym-geolocator and nym-credential-proxy also use.
- The scheduling-telemetry task already computes, every 15 seconds, the per-kind figures that say whether a monitor keeps up. They are published to Prometheus only.
- Submitting one epoch is estimated at 11 to 18 million gas for about 1,000 nodes, in five transactions. With the fee charged on 1.5 times the simulated gas at 0.025 unym, that is 0.4 to 0.7 NYM an epoch, 10 to 16 NYM a day. The figure is derived from the contract's storage operations, not measured: the performance contract is not on mainnet yet.

The user's framing for the access rules, which decided most of them: the tokens exist so that nobody can overwhelm a monitor with requests, not to keep its state secret.

## Goals / Non-Goals

**Goals:**

- An orchestrator run by another party can start, announce agents and submit, with no dependence on nym-api and no ability to touch anyone else's agents.
- Offboarding an orchestrator is one admin message that reaches every running node.
- Agents run as ordinary long-lived processes, and the orchestrator knows how many are alive within seconds.
- An agent built against another version of the wire types is refused at its first message.
- Anyone can tell whether a monitor is running well, and audit key holders (Nym and trusted community members) can read any monitor's results and aggregates, without operators exchanging secrets.
- An operator is warned well before the account that pays for submission runs dry.

**Non-Goals:**

- Nym's collector, dashboards and tooling that mints audit tokens, operator documentation, and publishing binaries.
- Deciding whether Nym runs two orchestrators of its own before the first external one submits. With two monitors the committed value is their average, so this matters, and it is left to onboarding time.
- A limit on agents per orchestrator. The agent list with its `authorised_by` is public, so a count can be watched from outside.
- Fee grants. Operators pay their own gas; Nym can subsidise one by sending it tokens.
- Linking the two contracts' authorisations. Onboarding and offboarding stay one admin message per contract, carried in one multisig transaction by procedure.
- Coordination between orchestrators. Each schedules on its own, and overlapping stress runs on a node are accepted as rare samples under a median.
- A verdict check on individual agents, a split of per-agent figures by IP version, and agents reporting their test profile to the orchestrator.
- Rate limiting in the orchestrator. Flooding of the cheap public routes is left to the operator's proxy.
- Generating an audit key pair, and commands that add or remove an audit key on chain.

## Decisions

### 1. Orchestrators write only their own agents, and revoke-all is the admin's

`AuthoriseNetworkMonitor` is refused when the address has an entry held by another orchestrator. `RevokeNetworkMonitor` needs the admin or the entry's holder. `RevokeAllNetworkMonitors` needs the admin. All three are code-only: every agent entry already records its `authorised_by`.

The shape follows from how nodes consume the contract. A refused message is a failed transaction, which nodes skip, so narrowing who may send a message keeps every node in step. Changing what a successful message means does not: nodes already running execute `remove_all()` on a successful `RevokeAllNetworkMonitors`, so one that removed only the sender's agents would wipe every node's set anyway.

`AuthoriseNetworkMonitor` is also refused, with `AgentAddressNotCanonical`, when the address is not in canonical form, that is an ipv4 address written in its ipv4-mapped ipv6 form. The contract keys an entry by the address as sent and a node keys the agents it mirrors by canonical address, so the mapped form of an address another orchestrator holds would be a separate entry to the contract and the same agent to every node: a way around the first rule, found in review. Revocation takes an address in any form.

Costs: moving an agent between orchestrators, or reusing an address another orchestrator holds, needs that orchestrator or the admin to revoke first. An orchestrator dropping its fleet sends one revoke per address, in one transaction. The canonical-form check reports the address's shape before it looks at the sender, like the key shape checks beside it.

Alternatives considered: a `RevokeAllNetworkMonitors` scoped to the sender (diverges running nodes, above); a fixed or admin-set cap on agents per orchestrator (one privileged address is already enough for a replay flood, so a cap limits little and costs contract surface); canonicalising the contract's storage key in place of refusing the mapped form (an entry already stored in that form becomes unreachable by address); defending against the mapped form on the node alone (nodes then disagree with what the contract accepted, and only upgraded nodes are protected).

### 2. nym-nodes mirror the revocation of an orchestrator

The contract keeps its cascade. A node records which orchestrator authorised each agent entry, from `authorised_by` whenever it loads the set from the contract and from the transaction's sender on a live `AuthoriseNetworkMonitor`, and on `RevokeNetworkMonitorOrchestrator` removes that orchestrator's entries. After Decision 1 a successful authorisation always comes from the entry's holder, so the sender is the stored `authorised_by`.

Constraint: nodes mirror only messages sent to the contract directly. That holds while the admin is an account. If the admin ever becomes a contract (a cw3 multisig, governance), every admin message is nested and no node sees it: revoke-all, admin revokes and this cascade alike.

Alternatives considered: dropping the cascade and offboarding by explicit per-agent revocation (works on every node version, but is a procedure that can be forgotten); a contract guard refusing to revoke an orchestrator that still has agents (a hostile orchestrator could stall its own offboarding by announcing more).

### 3. The orchestrator announces its API URL on chain

`api_url: Option<String>` on the orchestrator's entry, set by a new orchestrator-sent `UpdateOrchestratorApiUrl { url }`, validated as non-empty and at most 256 bytes. No new query: `NetworkMonitorOrchestrators {}` returns the entry. The orchestrator takes the URL from a required launch argument and announces it at start-up only when the stored one differs, like the identity key.

Required, so that every orchestrator can be found, Nym's included. Never derived from the bind address, which is not what the outside reaches. The contract does not parse the URL (a URL parser has no place in the wasm) and nobody checks its scheme: the orchestrator serves plain HTTP behind whatever the operator runs, and whoever sends an audit token decides whether a URL deserves one.

Cost: a node that predates the variant logs one parse error per URL change and skips that message. It loses nothing, since it acts only on agent messages.

Alternatives considered: keeping URLs in Nym's own records (no storage cost, but nothing public says where a monitor is); a URL field on `UpdateOrchestratorIdentityKey` (an un-upgraded orchestrator would either never clear the URL or wipe it on every key rotation); a start-up check that the URL is `https` with a loopback exception (the rule belongs to the token's sender).

### 4. Audit keys live in the contract, as a set the admin adds to and removes from

The admin adds a key with `AddAuditKey { key }` and removes one with `RemoveAuditKey { key }`. The set is one storage map (`audit-keys`) keyed by the base58 key, recording when each was added, and is read whole by `AuditKeys {}`. Adding a key already present and removing one that is absent are no-ops. Orchestrators read the set at start-up and every 10 minutes and accept a token signed by any key in it. One admin transaction grants or withdraws a holder's access everywhere, and no operator can add a key of their own. A key is rotated by adding the new one and removing the old one in one transaction; an empty set shuts audit access off.

A set rather than one key lets trusted community members query monitors with keys of their own: Nym never hands out its key or mints tokens on anyone's behalf, and one holder is cut off without touching the others. Nothing on chain names a key's holder, since the chain is public; who holds which key is the admin's own record.

"Audit key" names the purpose: checking that monitors are running and pulling their data to aggregate across monitors. It is deliberately not named after the routes it opens, which may grow, and "admin" keeps meaning only the contract admin, who manages the keys.

Costs: for up to one refresh interval after a change, orchestrators disagree about the set, so some requests signed by an added key fail and some signed by a removed one pass; every key added or removed is a multisig transaction; every holder can make the database reads the tokens exist to protect, on servers other operators run; a token that fails costs one signature check per key held; two messages and a list query, and a map in place of an item.

Alternatives considered: a launch argument defaulting to Nym's key (every rotation needs every operator to redeploy, and a leaked key stays valid wherever they have not); one replace-only key, with Nym minting expiring tokens per orchestrator for anyone else it lets in (no further contract surface, but Nym re-mints for as long as access lasts, and one holder can be cut off only by expiry or by rotating the key for everyone); a current and a previous slot for overlap (a leaked previous key stays valid until a second admin message); a label beside each key naming its holder (names community members publicly and for good).

### 5. The credential is an Ed25519 JWT presented as a bearer token

`aud` is the target orchestrator's identity key, the one it announces on chain, and `exp` bounds it. It travels in `Authorization: Bearer`, where JWT access tokens normally go (RFC 6750, RFC 9068). The orchestrator puts no limit on lifetime: each audit key's holder issues its own tokens, and removing the key revokes everything issued with it.

Verification uses only the keys read from the contract. The existing in-repository use of Ed25519 JWTs (`common/upgrade-mode-check`) verifies against the key embedded in the token, which is right for its purpose and must not be copied here.

Expiry is checked with no tolerance and is the only time bound. A token's issue time and not-before time are not checked: a holder and an orchestrator do not share a clock, and a holder whose clock ran ahead was otherwise refused until the orchestrator's caught up, found in review.

Costs: a token captured in transit is replayable at the orchestrator it names until it expires. Lifetimes are the issuer's to keep short. A token dated to start later is accepted early.

Alternatives considered: signing every request (a replay window of seconds, but standard clients cannot produce it); handing the operator token to Nym (a shared secret per operator, exchanged out of band, that cannot be rotated from one place); a small tolerance on every time check in place of dropping the issue-time one (it lets an expired token through for as long).

### 6. A new `nym-jwt` crate issues and verifies the token

`common/jwt`, two functions over `nym_crypto` keys and `jwt-simple`: issue a token for an audience and a lifetime, and verify one against a key and an expected audience. It owns the rules: EdDSA only, audience required, never a key from the token. The bearer layer calls verify; Nym's collector, outside this change, calls issue without depending on an HTTP crate.

A holder who wants to query a monitor by hand issues a token with `nym-cli network-monitors issue-audit-token`, which prints the token alone. It takes the audit key's private key from exactly one of a PEM file (`--private-key-file`), a base58 value (`--private-key`) or the `NYM_AUDIT_PRIVATE_KEY` environment variable, where a flag wins over the variable, together with the orchestrator's identity key and a lifetime that defaults to 10 minutes. The command lives in `nym-cli` and not in the orchestrator, because operators never hold an audit key. It touches no chain: the caller reads the orchestrator's identity key from the contract themselves.

Costs: a published workspace crate for very little code, and two JWT code paths until `nym-upgrade-mode-check` moves onto it, which this change does not do; `nym-cli` depends on `nym-jwt`; the command still resolves `nym-cli`'s network details before it runs, like every `nym-cli` command, although it needs none.

Alternatives considered: the functions in `nym-http-api-common` (issuing tokens from an HTTP middleware crate); in `nym-crypto` (audience and expiry rules in the low-level crate); moving upgrade-mode onto the new crate now (needs a generic API and touches the credential path); no command for issuing a token, leaving a holder to the function or to any EdDSA JWT library (the first decision, which left nobody able to query a monitor with `curl`); the command in the orchestrator binary (it sits with operators, who hold no audit key); the environment variable through clap's `env` (clap counts a value from the environment as given, so an exported variable together with `--private-key-file` was refused as a conflict).

### 7. The shared bearer layer gains an optional JWT mode

The layer holds a list of accepted tokens and lets a request through when its bearer value matches any of them, checked in order. An accepted token is either a static token, compared in constant time, or, compiled only under a new `jwt` feature, a JWT for an expected audience verified against a handle to the verification keys, where a handle holding no key refuses. `AuthLayer::new` takes one accepted token and a static token converts into one, so the four other users compile unchanged; `AuthLayer::builder` starts from one accepted token, `.or(...)` adds each further one and `.build()` makes the layer, which the orchestrator uses for its operator token followed by the JWT entry. Starting from a token means no layer is built that refuses everything, and the builder's list is moved into the layer, not copied. The handle is a cloneable wrapper over a lock, with one writer, the orchestrator's refresh task.

It has to be one layer. Stacked tower layers each have to pass, and the requirement is that either credential suffices.

The layer refuses an empty bearer value, whatever it was built with. It used to accept one when its static token was empty too, which left the routes behind an empty token open to anyone. The orchestrator and nym-geolocator refuse an empty token at start-up; nym-credential-proxy, nym-api and nym-node do not.

The same file logs the raw header and the parsed token at debug level today. Both lines go.

Costs: optional crypto dependencies in a published crate, the first `nym-*` dependency of `nym-http-api-common`, and a larger test matrix; an operator running nym-credential-proxy, nym-api or nym-node with an empty token gets 401 on the routes behind it after upgrading.

Alternatives considered: a builder call adding the JWT mode to a static-token layer (no layer could accept a JWT alone, and the optional setting was duplicated in the layer and its service; the builder now used only collects accepted tokens, so neither applies); a constructor taking the whole list (`AuthLayer::accepting`, the first shape: verbose at the call site, and an empty list built a layer refusing everything); `Arc::make_mut` to add to a built layer (copies the list whenever the layer was cloned, which is easy to miss); `arc-swap` for the handle (reads without a lock, but one more dependency in a published crate for a set written every 10 minutes).

### 8. Public when served from memory, a token when it reads the database

| Routes | Access |
|---|---|
| Build information, health, summary | None |
| `/v1/results/*`, `/v1/aggregates/*` | Operator token or audit token |
| `/v1/metrics/prometheus` | Operator token |
| `/v1/agent/*` | Agents token |

Everything on the public routes is either on chain already or says nothing that identifies a node's tests. The health route carries status, uptime and the running-behind flag, and is 200 whenever the process serves, so a supervisor never restarts an orchestrator for being late. The balance is on no route but Prometheus (Decision 17).

Consequence: checking that a monitor runs well needs no key at all. The audit keys are left gating the bulk reads that Nym wants for dashboards across monitors and that trusted community members may make.

Costs: anyone sees an operator's standing, fleet size and each agent's recent failure count; public fields are hard to take back; nothing in the orchestrator limits request rates.

Alternatives considered: the summary behind the operator or audit token (the first decision, reversed once the token's purpose was stated); public per-node lookups (cheap one by one, but enumerable, and a node's last test time gives away its next).

### 9. The summary is a snapshot the telemetry pass builds

The scheduling-telemetry pass already reads every per-kind figure. It now also assembles the summary and the verdict, stores them in one shared handle in the HTTP state, and sets the verdict gauge. Routes return the stored snapshot. The first pass runs as the task starts, and until it completes there is no summary: the summary route answers 200 with `summary` null, and the health route reports the monitor as running behind, which a process that has just started is until its first materialisation pass anyway. A 503 was the obvious answer for the summary, but it is what a proxy in front of the orchestrator answers when the orchestrator is down.

Where each part comes from:

- Per-kind figures and agents alive: what the pass already computes.
- Per-agent figures: one grouped read per pass over the four result tables for the last hour, by the agent column of Decision 16. About 3,000 to 4,000 rows at mainnet size, on the existing test-time index.
- Materialisation, submission and five-hop state: the materialiser, the status's only writer, records what its pass did in a shared in-memory status: the epoch and epoch length of the last pass that materialised and when it completed, recorded after that pass's submission attempt; the newest fully sent epoch with the coverage it was sent under, which the submitter returns; the sessions kept and discarded at the last scoring, which the five-hop step returns. The omitted kinds therefore describe the newest fully sent epoch, where the gauge reports every attempt.
- Settings: copied from the configuration at start-up.

The existing rule that configuration is not republished as telemetry stands. It is about Prometheus, whose reader has the configuration. The summary's reader does not.

Alternatives considered: a first pass completing before the HTTP server serves, so a summary always exists (`run()` would have to build the HTTP state after the telemetry task, for a window of under a second in which nothing meaningful exists anyway); a 503 before the first pass (indistinguishable from a proxy's answer for an orchestrator that is down); a bare `null` body (unusual, and says nothing by itself).

### 10. The verdict: five checks, each reported with its result

The verdict lists every check that applies with a boolean saying whether it passed, under `checks_passed`, and `running_behind` is true when any of them is false. A check that does not apply is absent. The summary serves the verdict as its `status`. A list of failed names only was the first shape: it carries the same information, but an empty list does not say which checks were made, and it was the one part of the summary that existed only when something was wrong.

| Name | Passes when | A failure means | Applies |
|---|---|---|---|
| `agents` | at least one agent is alive: within 30 seconds of its last request for work or of the end of its lease | the fleet is gone, so nothing is being tested | always |
| `cadence` | for every switched-on test kind, the most overdue node is no more than one test interval late | tests are not keeping pace with the population, usually too few or too slow agents | always |
| `materialisation` | the materialiser completed a pass, filing the epoch's aggregates and config scores, within the last two epoch lengths | per-epoch figures have stopped being produced: passes failing, or the chain unreadable | always |
| `submission` | the newest epoch fully sent to the performance contract is the last materialised one or the one before | two epochs in a row went unsent: out of funds, authorisation revoked, or transactions failing | submission on |
| `five_hop_sessions` | the epoch scored last kept at least one five-hop session | five-hop runs are not happening or are all discarded, for instance no gateway reaches the bar | five-hop liveness on |

What a reader of the response has to know beside the table: `cadence` looks only at nodes tested at least once, and the never-tested ones are a count of their own; `five_hop_sessions` passes after a restart until the next epoch is scored; `materialisation` and `submission` lag by up to an epoch; no check looks at an individual agent or at the balance.

The response type carries this summary as doc comments: a line on each check's field saying what it verifies, what a failure means and when the field is absent, and the notes above on the type. Doc comments are what the OpenAPI schema shows, so the same text reaches anyone reading the API.

The agreed wording for the third and fourth was "aggregates exist for the last completed epoch" and "the last completed epoch was submitted". The telemetry task does not know which epoch is in progress, and the materialiser's own rule is that epoch identity comes only from a fresh reading of the contract, never from arithmetic on an old one. So both are expressed through what the materialiser did:

- A pass that completes has filed the epoch then in progress. Passes complete once an epoch normally, and every minute while an epoch is overdue or a pass has failed. "A pass completed within two epoch lengths" is therefore "the last completed epoch has aggregates" in normal running, catches a failing pass, an unreadable chain and a dead task alike, and does not trip while a transition is stalled on chain, when passes keep completing and nothing new can be filed.
- The submitter sends the epoch in progress in the pass that materialised it and keeps retrying within that epoch. The check compares the newest fully sent epoch with the last materialised one, with one epoch of slack. That is looser than "the last completed epoch was submitted": it fails when two epochs in a row are unsent, the last completed one and so far the one in progress, and a single lost epoch followed by a good one is not reported. A general idea of whether the monitor is submitting is what is wanted, a lost epoch can no longer be sent anyway, and the stricter form cannot survive a restart, because the contract's cursor says only which epoch was sent last.

The materialiser records a pass after that pass's submission attempt, whatever its result. Recorded before it, the newly materialised epoch would be compared with a submission that has not been tried yet, and the check would flicker at the start of every epoch that follows a lost one.

Both lag by up to an epoch by design. A process that has just started fails `materialisation` until its first pass completes, which is seconds. `five_hop_sessions` passes until an epoch has been scored since start, since the counts live in memory and a restart inside an already materialised epoch scores nothing; the alternative was every restart reading as behind for up to an hour.

The limits are constants. Costs: operators on different versions judge themselves by different rules, and tuning a limit means everyone upgrades.

The verdict acts on nothing. No work is withheld and no result dropped because of it.

Alternatives considered: figures without a verdict (every reader re-derives the rule); a check on never-tested nodes (needs a first-testable timestamp that is not stored); deriving the epoch in progress from the clock (reads a stalled chain as a late monitor, and contradicts the materialiser's rule); a balance check (Decision 17); a check on each agent (Decision 16).

### 11. Five-hop figures are per epoch only

A five-hop run is useful because a node cannot tell when it is measured. The run interval is public in the summary's settings, so anything that moved when a run was drawn or landed would give away the schedule. The summary therefore carries only the sessions kept and discarded at the last scoring, which change once an epoch, and the check built on them.

Costs: a stall is reported up to an epoch late, and an epoch that kept three sessions out of twenty-four passes the check while the count shows it.

Alternatives considered and rejected for the leak: the time since the last submitted run with a check at three run intervals; a rolling count of runs; publishing the fit-gateway count, which is recomputed at every draw.

### 12. Posting to nym-api sits behind a switch, off by default

`--nym-api-submission-enabled`, an explicit value like the performance submission switch. Off, the orchestrator skips the start-up check that nym-api recognises it and does not spawn the result submitter. The identity key is reconciled either way, because the audit token's audience is that key. `--nym-api-endpoint` becomes optional and falls back to the network default.

The switch is temporary: #7398 deletes nym-api submission and the switch with it.

Cost: Nym's deployment has to set it. Forgetting is silent on the orchestrator's side and reward-affecting, because nym-api's legacy scoring reads those results.

Cost: the switch keeps another operator off nym-api by default, not by rule. nym-api accepts results from every orchestrator in the network monitors contract that has announced its identity key, and its legacy scoring averages every submitter's results equally, so another operator that turns the switch on feeds those reward-affecting scores until #7398 removes nym-api's intake. Other operators are not expected to post to nym-api, and it is accepted if they do.

### 13. `run-agent` becomes the loop

One mode: announce once, then request, execute, request. Idle, it waits 5 seconds, a constant matching today's shell loop, so pick-up delay and request rate do not change. The loop itself changes nothing on the wire; the only wire change in the agent's part is the protocol version of Decision 19. The image's entrypoint `exec`s the binary and `SLEEP_TIME` goes.

Failures are told apart by route and by whether the status is a client error, with no matching on message text and no change to the statuses the API already returns. A client error (4xx) is the agent's fault; anything else, a 5xx, no answer or a body that cannot be read, means the orchestrator is away:

| Call | Answer | Agent |
|---|---|---|
| announce, request work | client error (4xx) | exits non-zero |
| announce, request work | orchestrator away | waits 5 seconds, retries |
| submit | client error (4xx) | drops that result, continues |
| submit | orchestrator away | waits 5 seconds and retries 3 times, then drops that result |

A 401 (wrong token), a 426 (another protocol version) and a 400 to the announcement (a malformed address pair) cannot fix themselves. A 400 to a request for work means the orchestrator does not know the agent or has not announced it, which an agent meets only when its authorisation went while it kept running: removed from the contract before an orchestrator restart rebuilt the registry, or revoked by the stale-agent sweep after a day out of reach. It exits too, and its restart announces it again. A 404 counts as a client error although the client reports it without a status; on these routes it means a wrong URL. An assignment that fails on the agent's side (an invalid wave, a probe that cannot be built, a listener that cannot bind) also exits non-zero, as the one-shot agent did, and the supervisor's backoff limits how often a persistent fault leases a wave nobody tests.

A refused result is dropped whatever the reason. With the version check in front, a result refused for its shape is no longer how mismatched builds show up, so what is left is rare. A 401 on a submission means the orchestrator was restarted with another token since the agent's last request for work; the next request for work meets the same 401 and exits. A submission the orchestrator is away for is retried only 3 times, to ride out a blip: a wave held until the orchestrator returns would keep the agent from new work for results whose leases run out meanwhile. An announcement that keeps failing is retried for good, as the shell loop does today. This change adds one cause: an address held by another orchestrator, which the contract refuses. The refusal fails the fee simulation and nothing is broadcast, so the retries cost no fee, and only the logs say why the agent never starts working.

On a stop signal the agent cancels its assignment and exits zero, since a requested stop is a normal end and a supervisor should neither mark it failed nor restart it; leases expire as they do for a crashed agent.

Accepted hazard: the agent's root token is cancelled the moment the signal arrives, and that cancellation reaches the wave's listener and every session. A probe then ends early with losses, and a result built from it looks like a node that lost them. Nothing checks for the signal where results are submitted: what stops such a result is the process stopping, since `execute` drops the agent's future once `run_until_shutdown()` returns, within a few polls of the signal because the agent tracks no tasks. A probe that ends inside that window submits its losses, and a retry wait the signal cuts short makes its next attempt at once. With persistent agents every deploy opens that window.

Costs: a long-lived process accumulates whatever a one-shot process shed on exit, and still needs a supervisor for panics; the classification has to be kept up as the API grows; results measured while the orchestrator is away for longer than the retries are lost; an agent whose token changed under it exits only at its next request for work, after the rest of its assignment, with a 401 logged for each remaining result; a stop signal from anything other than the supervisor also exits zero, so a restart-on-failure policy does not bring the agent back; an agent the orchestrator no longer knows comes back through a restart rather than in-process, and its supervisor records a failure for it; a passing 429 or 408 from a proxy in front of the orchestrator stops the agent; a 2xx whose body cannot be read is retried as if the orchestrator were away; on a deploy, a probe the stop signal cuts short in the few polls before the process stops submits its losses, scoring a working node down for that run.

Alternatives considered: the orchestrator telling an idle agent how long to wait (a wire change for little); keeping the one-shot mode beside the loop (two modes, and fleet counting would still face agents of unknown cadence); finishing the assignment before exiting (a stop takes up to the longest lease, five minutes); a lease-release route (new wire surface, and a crash falls back to expiry anyway); retrying a submission until it gets through (a wave held for as long as the orchestrator is away); carrying a 401 on a submission out of the wave (a path through both waves for a case the next request for work catches); exiting non-zero on a stop signal (every deploy reads as a failure to the supervisor); telling each status apart per call, with a 400 to a request for work announcing again in-process (five kinds of answer and more code, for a case a restart covers); retrying a 404 like a connection failure (a wrong URL path would be retried for good); logging a failed assignment and carrying on (a persistent fault would lease a wave every 5 seconds); a check where results are submitted, refusing every result once the signal has arrived (the first form of this change, taken out during implementation); keeping the agent's future polled for a bounded time after the signal so a submission already under way is answered (not taken).

### 14. Alive means within 30 seconds of a request for work or of a lease's end

When the orchestrator hands out work it records, in the in-memory agent registry, when that agent's lease ends, from the kind's lease budget or the five-hop run timeout. An agent is alive until 30 seconds after the later of its last request for work and the end of that lease. The 30 seconds tolerate five missed polls, and leave an agent that worked up to the end of its lease time to submit and ask again, so it is not counted as gone in between. `--agent-liveness-window`, a 15 minute guess, is removed.

A dead idle agent leaves the count within 30 seconds, a dead working one 30 seconds after its lease end. Nothing much sooner is possible without a heartbeat from a working agent.

The existing gauge keeps its series name and now counts alive agents.

Costs: the 5 and the 30 are constants in two binaries that must agree across versions; after an orchestrator restart a working agent is uncounted until it next asks; a dead working agent is counted 30 seconds past its lease end.

Alternatives considered: a window derived from the longest lease (a dead idle agent counted for five minutes); a heartbeat (new wire surface); alive exactly until the lease ends (the first shape: an agent finishing close to its lease end reads as gone until its next request, so the count dips without any loss).

### 15. A daily sweep revokes the orchestrator's own stale agents

Every 24 hours: the contract's entries with `authorised_by` equal to the orchestrator, minus the addresses of agents alive within the last 24 hours, are revoked in one transaction and dropped from the registry. Both periods are settings. The clock starts no earlier than orchestrator start.

It reads the contract because two kinds of leftover never enter the registry: an ipv6 address an agent announced before it changed, and entries that formed no pair at rehydration. It is self-healing: a revoked agent that returns is refused work, exits, and announces again when it is restarted (Decision 13), at the cost of one transaction.

Costs: gas for each sweep that finds something; a stale entry lives up to about 48 hours; an orchestrator restarted more often than daily never sweeps.

### 16. Results carry their agent, in storage only

The orchestrator already resolves the requesting agent before handing out work. It writes that agent's announced ipv4 mixnet address on each in-progress row and carries it onto the completed row. That is a nullable column on five tables (`testrun_in_progress` and the four per-kind result tables) in this change's one migration. The results routes serve it. Nothing between agent and orchestrator changes.

The summary shows, per agent, the one-hop results of the last hour and how many received nothing. There is no verdict check on agents and no split by IP version: an agent whose ipv6 path is broken fails about half of its tests of dual-stack nodes, which stands out against the other agents in the plain figures, and the results route gives the tested address of every run.

Costs: nothing flags a broken agent by itself, and with one agent, or a fleet sharing one fault, there is nothing inside that monitor to compare against. Another monitor's public figures still show the difference.

Alternatives considered: an agent field on the submit request (a wire change the orchestrator does not need); a check failing when an agent has ten results on one IP version in fifteen minutes and none received a packet. The check was worked through and left out. If it returns: it only reports, a one-hour window trips up to an hour late, a new agent's first wave may race nodes learning of it, and a network with few ipv6 nodes leaves that half blind.

### 17. Balance: warn at 100 NYM, error at 20, refuse to start below 100

A background task reads the balance every `--balance-check-interval` (10 minutes by default), sets an operator gauge, warns below 100 NYM and logs an error below 20 NYM. Both levels are constants of the build, not launch arguments. It never stops the process. The start-up gate uses the warning level, replacing the hard-coded 1 NYM, so an orchestrator never refuses to start in a state it was not already warning about.

At the estimated fees, 100 NYM is six to ten days and 20 NYM one to two. The old 1 NYM was about two epochs.

The balance is on no public or audit route and is not a verdict check. Anyone who needs it reads the account on chain. A public "below minimum" flag was judged useless.

Costs: a restart while the balance is between 20 and 100 NYM does not start, although days of fees remain; moving either level takes a new build.

Alternatives considered: 1,000 NYM at start-up (a restart anywhere under it fails with weeks of fees left and no warning beforehand, and an orchestrator not submitting would need it too); the error level at start-up; warning on runway against the last epoch's cost (needs the submitter to track fees and does nothing while submission is off); both levels as launch arguments with a check that the error level is below the warning level (the first shape, replaced by constants during implementation).

### 18. The orchestrator needs the migrated contract

It reads the audit keys at start-up and fails if the query is unknown. An orchestrator from before this change keeps working against the migrated contract.

Alternative considered: tolerating an old contract (matching on error strings, fallback code to delete later, and an orchestrator that runs unannounced and closed to audit without saying so).

### 19. Agent and orchestrator check a protocol version

One number, a constant in the requests crate both binaries build against, starting at 1 and raised by hand whenever a request, an assignment or a result changes incompatibly. The agent sends it as a `protocol_version` field on its announcement and on every work request. The orchestrator answers 426 to any other value, before touching state, with a body naming both versions, and the agent exits.

Both first messages carry it because a persistent agent announces once: an orchestrator replaced under a running fleet has to catch the agents at their next request for work. Every assignment starts with such a request, so an agent that failed the check never produces a result, and results carry no version. Equality rather than a supported range, since the two are deployed together. The field is required: a request from an agent built before it carries none, cannot be read, and is refused with 422 before the handler runs. Orchestrators and agents are redeployed together, so such an agent exists only for the minutes of a redeploy, and the type does not carry a case that never happens after it.

Costs: a wire change, so agents from before this change are refused, with 422 rather than 426 and without a log line on the orchestrator; the constant is raised by hand, and forgetting to leaves the check passing, which is today's behaviour; no mixed fleet during a rolling upgrade, since agents on the old version exit and restart until upgraded; a newer agent against an orchestrator from before this change is not checked.

Alternatives considered: comparing the `User-Agent` the agent's client already sends, which carries the workspace version (no wire change, but that version moves with releases and not with the wire types, so it refuses agents needlessly and misses a change within one release); no check, leaving a mismatch to show as refused results; exiting on a result refused for its shape (one odd result in a wave would abandon the rest of it).

### Public response shapes

The specs fix what each route carries. These are the shapes the response types take. Durations are humantime strings, as elsewhere in the requests crate.

`GET /v1/build-information` returns the existing `BinaryBuildInformationOwned`, unchanged.

`GET /v1/health`, always 200, with `running_behind` true until the first telemetry pass completes:

```jsonc
{
  "status": "up",
  "uptime": 96471,          // seconds
  "running_behind": true
}
```

`GET /v1/summary` returns `{ "summary": ... }` holding the object below, with `summary` null until the first telemetry pass completes:

```jsonc
{
  "snapshot_at": "2026-12-01T12:00:15Z",   // when the telemetry pass built it
  "started_at": "2026-11-30T09:12:24Z",

  "status": {                      // the verdict
    "running_behind": true,
    "checks_passed": {             // one entry per check that applies
      "agents": true,
      "cadence": false,
      "materialisation": true,
      "submission": true,          // absent while submission is off
      "five_hop_sessions": true    // absent while five-hop liveness is off
    }
  },

  "tests": {
    "mixnode_liveness": {
      "enabled": true, "test_interval": "15m", "aggregation_window": "6h",
      "population": 243, "never_tested": 0,
      "pending": 12, "in_flight": 100, "head_lateness": "0s",   // absent while the kind is off
      "omitted_from_submission": false                          // absent while submission is off, or until an epoch is fully sent since start
    },
    "gateway_liveness": {
      "enabled": true, "test_interval": "15m", "aggregation_window": "6h",
      "population": 538, "never_tested": 1,
      "pending": 30, "in_flight": 50, "head_lateness": "0s",
      "omitted_from_submission": false
    },
    "mixnode_stress": {
      "enabled": true, "test_interval": "2h", "aggregation_window": "24h",
      "population": 243, "never_tested": 0,
      "pending": 4, "in_flight": 1, "head_lateness": "0s",
      "omitted_from_submission": false
    },
    "gateway_stress": {
      "enabled": true, "test_interval": "2h", "aggregation_window": "24h",
      "population": 538, "never_tested": 3,
      "pending": 41, "in_flight": 2, "head_lateness": "2h 14m",
      "omitted_from_submission": true
    },
    "five_hop_liveness": {
      "enabled": true,
      "run_interval": "5m",
      "gateways_per_run": 2,
      "min_gateway_score": 1.0,
      "min_gateway_share": 0.4,
      "fallback_min_gateway_score": 0.98,
      "session_loss_margin": 0.05,
      "decay_per_epoch": 0.1,
      "kept_sessions": 22,         // these two absent while off, or until an epoch is scored since start
      "discarded_sessions": 2
    }
  },

  "agents": {
    "alive": 3,
    "recent_results": [            // one-hop results in the last hour
      { "agent": "203.0.113.10:19000", "results": 412, "received_nothing": 9 },
      { "agent": "203.0.113.11:19000", "results": 405, "received_nothing": 187 }
    ]
  },

  "latest_materialised_epoch": 28114,   // absent until a materialisation pass completes

  "performance_submission": {
    "enabled": true,
    "coverage_threshold": 0.5,
    "last_complete_epoch": 28114   // absent while submission is off, or until an epoch is fully sent since start
  },

  "config_score": { "minimum_node_balance": "1000000unym", "chain_interactions_penalty": 0.2 }
}
```

Every setting sits beside what it governs: a test's switch, interval and aggregation window in that test's entry, the submission settings under `performance_submission`. The two liveness kinds share one aggregation window, and so do the two stress kinds, so each window appears twice. `performance_submission` is submission to the performance contract. Nothing about nym-api is on a public route.

### Names

| Thing | Name |
|---|---|
| Public routes | `GET /v1/build-information`, `GET /v1/health`, `GET /v1/summary` |
| Launch arguments | `--public-api-url`, `--nym-api-submission-enabled`, `--audit-key-refresh-interval`, `--stale-agent-sweep-interval`, `--stale-agent-age`, `--balance-check-interval` |
| Environment variables | each argument's name in upper case under the existing `NYM_NETWORK_MONITOR_` prefix |
| Removed | `--agent-liveness-window`; the agent image's `SLEEP_TIME` |
| Health field | `running_behind` |
| Version check | field `protocol_version`, refusal `426 Upgrade Required` |
| Contract | `UpdateOrchestratorApiUrl { url }`, `AddAuditKey { key }`, `RemoveAuditKey { key }`, `AuditKeys {}`, storage key `audit-keys` |
| Crate | `common/jwt`, package `nym-jwt` |
| `nym-cli` | `network-monitors issue-audit-token` with `--private-key-file`, `--private-key`, `--orchestrator-identity-key`, `--lifetime`; environment variable `NYM_AUDIT_PRIVATE_KEY` |

## Risks / Trade-offs

- A one-change, one-pull-request delivery means the contract cannot be reviewed and migrated ahead of the rest, and the review is large. → The contract and node groups stand alone, so each can be reviewed on its own.
- Nym's orchestrator silently stops feeding nym-api if `--nym-api-submission-enabled true` is not set, which affects rewards. → Called out in the proposal and the pull request description; the deploy checklist sets it together with `--public-api-url`.
- The fee figures behind the balance levels are estimates. → Measure the first real epoch and adjust the two constants.
- A stop now reaches the agent, and a cancelled probe looks like a failing node. → Accepted: the process stops within a few polls of the signal, so only a probe ending in that window submits its losses (Decision 13).
- The protocol version is raised by hand, and a forgotten bump makes the check pass. → A doc comment on the constant says when to raise it; a miss falls back to refused results, which is no worse than before the check.
- An admin that becomes a contract stops reaching nodes. → Recorded as a constraint in the node requirement; nothing to build.
- Public fields are hard to remove once others read them. → The summary carries only what was decided, and operational settings are excluded by rule.
- A captured audit token is replayable at one orchestrator until it expires. → Audience binding limits it to that orchestrator; lifetimes are short by the issuer's choice; removing the key that signed it revokes it.
- Nodes are upgraded last, and until then a node logs a parse error for each new contract message and does not mirror the revocation of an orchestrator. → The log lines are harmless; an orchestrator revoked before a node is upgraded keeps its agents' privileges on that node until it restarts, as today.
- With two monitors, each moves every committed score by half its deviation from the other. → Not addressed here; see Open Questions.

## Migration Plan

1. The contract, migrated by the admin multisig. No data changes. The admin then adds Nym's audit key, and later any community member's.
2. Orchestrators and agents together. For each orchestrator: fund the account to at least 100 NYM, set `--public-api-url`, set `--nym-api-submission-enabled true` where it must keep posting to nym-api (Nym's), drop `--agent-liveness-window`. Run agents under a supervisor that restarts them, and drop `SLEEP_TIME`.
3. nym-nodes. They gain the cascade mirror and parse the new messages.

An orchestrator of this change does not start against the old contract, so step 1 precedes step 2. It refuses agents from before this change, which send no protocol version, so within step 2 an orchestrator's agents are upgraded with it. The orchestrator's database migration only adds nullable columns. Nodes come last: until a node is upgraded it logs a parse error for each new contract message, and an orchestrator revoked in the meantime keeps its agents' privileges on that node until it restarts, which is today's behaviour.

Rollback: orchestrators and agents can return to the previous build against the migrated contract; the added columns are ignored. The contract's narrowed rules cannot be rolled back without another migration, and nothing in the previous orchestrator relied on what they forbid.

## Scenarios left untested

Every scenario this change adds or changes was read against the code. Those below have no test, or only a partial one, each by choice and for the reason given. Most of the rest of the orchestrator's untested ones would need a fake of the chain or of nym-api, which the orchestrator has no harness for; the agent has no tests of this change at all, since every scenario beyond a two-line classification would need a fake orchestrator over HTTP, a test-agent builder and paused time.

**network-monitors-contract**

- "Audit keys are no tier of their own": structural, since no handler reads the audit-key set to decide who may do what.
- "A new variant no node acts on costs an un-upgraded node a log line": the node's contract watcher has no test harness.
- "Membership is derived by paging": structural, since there is no membership query.
- "Instantiation seeds the admin and the first orchestrator" (partly): the seeded entry's `api_url` is checked, its identity key and authorisation time are not.
- "Re-authorising the same agent renews the entry" (partly): every renewal in the tests resends the same noise key and version, so their overwrite is not asserted.
- "An orchestrator entry predating the API URL remains readable" (partly): `AuditKeys {}` returning no key is checked on a fresh contract only, which equals a migrated one for that new map.

**nym-network-monitor**

- "Revoking an orchestrator removes its agents from a running node" (partly) and "An agent authorised while the node ran is removed with its orchestrator" (partly): the registry side is tested; the watcher's handling of the event and the sender it passes are not, since the watcher has no test harness. The QA checklist revokes a test orchestrator.
- "An orchestrator not posting to nym-api starts without nym-api's recognition", "An orchestrator posting to nym-api is gated as before", "The identity key is announced either way": they need the orchestrator's start-up against a scripted chain and nym-api.
- "Start-up fails without a public URL": clap's required argument, dependency behaviour. "An unchanged URL sends no transaction" and "A changed URL is announced before serving": they need a chain.
- "Insufficient balance aborts startup" and "A restart at a low balance does not start": one comparison behind a chain read.
- "The full task set is spawned after gating" and "No result submitter runs while nym-api submission is off": `run()` needs a chain to rehydrate its agents and gives no handle on the tasks it spawns.
- "Defaults match the documented values": a test would pin each default to its literal.
- "An agent that has gone is revoked" (partly), "Nothing is revoked on the strength of a restart", "A leftover entry outside the registry is revoked" (the restart half), "Another orchestrator's agents are not touched": the selection is tested; the single transaction, the restart guard and the `authorised_by` filter need a signing client or a chain read.
- "A low balance is warned about", "A very low balance is an error and not a stop", "A topped-up account clears within one interval": two comparisons whose only output is a log line. "The balance is on no public or audit route": structural, the public and audit types carry no balance.
- "A testrun in progress names its agent" (partly): the stored row is checked, the route's conversion of it is not. "An older testrun has no agent": only sqlx decoding a NULL.
- "An agent that sends no version is refused": axum's `Json` extractor answers 422, dependency behaviour. "Matching versions go unnoticed" (the announcement half): a matching announcement goes on to a contract transaction, which needs a chain.
- "Losing part of the fleet is visible before it hurts", "An agent that stops asking for work leaves the count", "A restarted agent on a new address is not double counted": one test covers the three. No test checks that a hand-out records its kind's lease; the lease is set directly.
- The agent: "An assignment is followed by the next request", "An idle agent polls every five seconds", "A route run is executed and submitted once" (the loop's shape); "A wrong token stops the agent", "A malformed address pair stops the agent", "A different protocol version stops the agent", "An agent the orchestrator no longer knows is announced again by its restart" (one match arm each over the two-line client-error classification; the re-announcement is the supervisor's); "A result that missed its lease is dropped" (a submission returns nothing); "An orchestrator that is away is waited for" and the three submission retries (a loop and a bound); "A stop mid-wave cancels the wave" (the existing child-token wiring); "A result submitted before the signal stands" and "The interrupted targets are tested again" (the orchestrator's existing behaviour); the image replacing itself with the agent (no shell-test harness; checked by hand).

**network-monitor-audit-access**

- "An added key takes effect within one refresh interval" (partly) and "A removed key stops working within one refresh interval": the layer accepting a key stored into its handle is tested; the refresher storing what it read, the interval, and a shrinking set are not. The refresher needs a fake chain.
- "A failed refresh keeps the keys already held": a two-arm `match`; the layer's side is tested.
- "A contract without the query stops start-up": it needs the orchestrator's start-up against a fake chain.
- "A presented secret is not logged": it needs log capture.
- "An audit token does not open the agent routes" (partly): checked on the work request, not on the announcement, which sits behind the same layer.

**network-monitor-summary**

- "A monitor running behind is still healthy to a supervisor" (partly): checked before the first pass only; the health handler has no status branch.
- "A flood of summary requests reads no database": structural, the handlers take only the summary handle.
- "A summary says when it was built": the timing is the tokio interval's, and `run()` is unchanged.
- "An agent failing its tests stands out": the per-agent counts are tested in storage; the pass copies them.
- "A stalled epoch transition is not the monitor's fault": the check has no input from the epoch's due time.
- "Two monitors' settings can be compared", "Operational settings are not published", "The fit-gateway count is not public": structural, the summary type's fields.
- "The gauge follows the verdict": one line, and the process-wide registry makes a gauge assertion race with parallel passes.
- Also untested: a materialiser pass whose submission fails still being recorded (it needs a mixnet fake answering the contract's state and version history), and a submission being recorded only once fully sent (the record follows the submission's `?`; the submitter's tests check that a failed chunk returns an error).

Scenarios carried over unchanged keep the coverage they had. Gaps among them predate this change and are left as found: in the contract, a malformed noise key's invalid-base58 and 33-byte cases, one agent's two addresses revoked independently, the migration scenarios (no test calls `migrate`), and the un-upgraded-node scenarios; in `nym-network-monitor`, the authorisation and identity gates at start-up, the separation of the two tokens, a zero packet delay, the agent's own pair validation and one stress profile's retuning; in five-hop liveness, the discarded sessions' messages in the export and "The export is what was scored", which holds by construction.

## Open Questions

- Whether Nym runs two orchestrators of its own before the first external one submits. Left to onboarding time.
- The measured cost of submitting an epoch, once the performance contract is deployed where it can be measured.
