# nym-network-monitor Specification

## Purpose
The v3 mixnode stress-testing subsystem: chain-authorised, persistent agents drive high-rate looped-back sphinx traffic through individual mixnodes, an orchestrator, which parties other than Nym may run too, assigns work and, where switched on, submits signed result batches to nym-api, nym-nodes gate probe acceptance (and the replay/bloomfilter bypass) on the on-chain authorisation, and nym-api folds the results into node-performance scoring and rewarding. This capability covers the orchestrator and agent lifecycles, the on-chain agent authorisation and its node-side propagation, the probe mechanics and scoring, signed submission and nym-api ingest, the downstream consumer surface, and the configuration surface. It is distinct from the nym-api-internal v1 monitor (`network-monitor`) and the unused legacy v2 crate.
## Requirements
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

### Requirement: The node refresher builds the testable-node registry from the mixnet contract and each node's self-description

The node refresher SHALL source the node list from the MIXNET contract (all `NymNodeBond`s), NOT from nym-api. For each bonded node it MUST query that node's self-described HTTP endpoint directly (with host-info verification) to learn EVERY ip address the node announces, its announced mix port, its versioned x25519 noise key, its sphinx key and key-rotation id, and whether it reports the mixnode and the entry-gateway role. For a node that announces an entry-gateway interface it MUST additionally learn that interface's plain client websocket port and whether the gateway enforces zk-nyms, which the route test reads so as not to draw a gateway that would refuse a client without a ticket. It MUST NOT record whether the node also announces a wss entry: NOTHING reads that fact. The probe ignores wss entries by construction, the submission carries no such field, and the divergence surface deliberately does not bucket on it, so storing it here would be a copy with no consumer at all. Per-node queries MUST be bounded by `node_info_query_timeout` (default 10 seconds) and run with concurrency `number_of_concurrent_node_queries` (default 32).

A node MUST be described COMPLETELY or not at all: every self-described field comes from one reading of the node's endpoint, and a failure of any part of that reading - including the client websocket interface or the zk-nym enforcement of a gateway-capable node - MUST discard the whole reading rather than storing the fields that did answer. The refresher MUST record the bond of ALL bonded nodes, including unreachable ones, and MUST write a node's description only from a complete reading, replacing the previous description whole. A node that could not be described keeps its previous description untouched: deleting it would drop a merely slow node out of EVERY kind until a later cycle answered, which at the liveness cadence costs several test slots per incident. A missing description therefore means "never completely described" or "no longer bonded", never "did not answer this time". `identity_key` is never updated, since a `node_id` maps to exactly one identity and is never reassigned.

After every SUCCESSFUL read of the contract's bonds, the refresher MUST delete the description of every node absent from that read and keep its bond, so that an unbonded node stops being assigned while remaining visible on the read surface with its last-seen time. A failed contract read MUST write nothing, so it can never delete a description. Without this an unbonded node keeps its last reading forever and is tested indefinitely, since nothing else removes it.

The consequence, accepted deliberately, is that a node which stops answering keeps its last reading indefinitely while it remains bonded, and continues to be assigned against it. That is the intended behaviour: a probe against stale data fails, and for a liveness measurement an unreachable node failing its probe is the measurement, whereas silently not testing it is not.

The announced address set MUST be canonicalised (`IpAddr::to_canonical()`), deduplicated and sorted before being stored, because test runs rotate through it by position: a node is free to report its addresses in a different order on every refresh (a resolved hostname typically will), and a duplicate entry would stall the rotation on a subset of the set. The description MUST store the announced mix port rather than a socket address: the address a run targets comes from the rotation over the announced set, so an address stored beside the port would only ever be read for its port.

#### Scenario: A reachable node's keys are recorded
- **WHEN** the refresher queries a bonded node that answers its self-description
- **THEN** its description is stored with the node's announced address set, mix port, noise key, sphinx key, key-rotation id, and reported roles

#### Scenario: A gateway's client websocket port is recorded
- **WHEN** the refresher queries a node that announces an entry-gateway interface
- **THEN** the node's plain client websocket port is stored, and its wss announcement is not, no consumer anywhere in the subsystem reading it

#### Scenario: A gateway's zk-nym enforcement is recorded
- **WHEN** the refresher queries a node that announces an entry-gateway interface
- **THEN** whether that gateway enforces zk-nyms is stored with its description

#### Scenario: The announced address set is stored in a stable order
- **WHEN** a node reports its announced addresses in a different order on a later refresh
- **THEN** the stored set is unchanged, because it is canonicalised, deduplicated and sorted before storage, keeping the per-address test rotation stable

#### Scenario: An unreachable node is retained with prior data
- **WHEN** a bonded node does not answer within `node_info_query_timeout`
- **THEN** only its bond is recorded, and its previous description survives untouched, so it stays eligible for testing

#### Scenario: A node seen for the first time without answering has a bond and no description
- **WHEN** a node the orchestrator has never described does not answer
- **THEN** its bond is recorded and no description is written, which is what marks it as never described rather than as unreachable this cycle

#### Scenario: A partial reading is discarded
- **WHEN** a gateway-capable node answers for its keys and roles but not for its client websocket interface
- **THEN** the whole reading is discarded and the node keeps its previous description, rather than being stored as described everywhere except that interface

#### Scenario: An unbonded node loses its description
- **WHEN** a node with a description is absent from a successful read of the contract's bonds
- **THEN** its description is deleted and its bond is kept, so it is no longer assigned but is still listed

#### Scenario: A failed contract read deletes nothing
- **WHEN** the contract's bonds cannot be read
- **THEN** the refresh writes nothing and every description is left in place

### Requirement: Testruns are assigned lazily from a staleness-ordered node table guarded by an in-flight lock set

There SHALL be no in-memory work queue. Work is identified by `(node_id, test_kind)`, and staleness, the address rotation and the eligibility gates are all evaluated PER KIND, so that kinds running at different cadences do not disturb one another.

A route run is not a test kind and is not work in this sense: it targets no single node, takes no in-flight row and has no staleness per node. `network-monitor-five-hop-liveness` specifies it. When one is due, the orchestrator MUST hand it to the requesting agent before choosing a kind, and the rest of this requirement applies only when no route run is handed out.

When an agent requests work, the orchestrator MUST choose the kind, then select targets inside a `BEGIN IMMEDIATE` write transaction that: excludes any node with a `testrun_in_progress` row, REGARDLESS of which kind that row belongs to; requires the node to have a description reporting the role that kind probes; treats a node as eligible only if that kind has never tested it or last tested it before `now - staleness_age` for that kind; orders by that kind's test timestamp ascending with never-tested first; takes up to that kind's wave size, which is one for `mixnode_stress`; rotates each selected node onto the next address in its announced set FOR THAT KIND; records that address as that kind's rotation pointer; and atomically inserts a `testrun_in_progress` row for each, stamped with `started_at`, the kind, and an `expires_at` of `now` plus that kind's lease budget. The response MUST carry a route run, or the chosen kind and its per-target payload, or an empty assignment when there is neither a route run to hand out nor an eligible node.

The kind MUST be the one whose next assignable node is MOST OVERDUE across every enabled kind. A node is due at its last test by that kind plus that kind's staleness interval, and a node the kind has never tested outranks every measured one. Due times MUST be compared rather than raw last-tested timestamps, since kinds run at different cadences and a two-hour kind would otherwise always look older than a fifteen-minute one. Equally overdue kinds MUST resolve in the kinds' declaration order, which MUST place both liveness kinds ahead of `mixnode_stress`, so that a full cold start, where every kind is equally never-tested, begins with liveness. A disabled kind MUST NOT be considered, and when the chosen kind's assignment comes back empty because a concurrent request took its eligible nodes, the request MUST fall through to the next most overdue kind rather than being answered with no work.

The policy is deliberately not fair, and no kind is owed a share of requests: under sustained overload every kind falls behind by a similar absolute margin, and a backlog of never-tested nodes, from a cold start or from a newly added kind, is drained before any other kind's re-tests. No kind can be starved indefinitely, because a kind left unserved only grows more overdue until it is chosen.

Excluding any node that has an open in-progress row of ANY kind is required, not incidental: a node being stress-tested at high rate while a liveness probe measures it would bias both results. That lock is also the ONLY exclusion between kinds: a node is eligible again the moment its row clears, with no cooldown afterwards, because a stress test's 30000 packets at 1000 packets/second is around 3.1 Mbps at the probe's `AckPacket` sizing and so leaves nothing draining for a later probe to charge to the node.

The rotation MUST take the address following the previously handed-out one for that kind, wrapping around at the end of the set and restarting from the first address when the pointer is unset or no longer announced. It MUST advance when the assignment is handed out rather than when a result arrives, so a run that is abandoned still moves the node onto its next address.

The staleness gate is per NODE AND KIND while the rotation is per ADDRESS, so a node announcing N addresses has each individual address tested by a given kind roughly every N × that kind's `staleness_age` rather than every `staleness_age`.

#### Scenario: The oldest-tested eligible node is assigned
- **WHEN** an authorised, announced agent requests a testrun and eligible nodes exist
- **THEN** the orchestrator picks a kind and returns the never-tested-or-oldest node for that kind, inserting a `testrun_in_progress` row for it in the same transaction

#### Scenario: A due route run is handed out before any kind
- **WHEN** an agent requests work while a route run is due and a liveness kind is overdue
- **THEN** the agent is given the route run, and the overdue kind is assigned on a later request

#### Scenario: Overdue is judged by due time, not by age
- **WHEN** the `mixnode_stress` head was last tested 2 hours 5 minutes ago against a 2-hour interval, and the `mixnode_liveness` head 30 minutes ago against a 15-minute interval
- **THEN** the request is assigned `mixnode_liveness`, which is 15 minutes overdue against stress's 5, although the stress node was tested longer ago

#### Scenario: A cold start begins with liveness
- **WHEN** no kind has yet tested any node
- **THEN** requests are assigned the liveness kinds until neither has a never-tested node left to hand out, and only then `mixnode_stress`

#### Scenario: A kind with nothing to assign is skipped
- **WHEN** the most overdue kind is disabled, has no eligible node, or has its eligible nodes taken by a concurrent request first
- **THEN** the request is assigned the next most overdue kind rather than being answered with no work

#### Scenario: A node already in progress is not reassigned
- **WHEN** a node has an open `testrun_in_progress` row
- **THEN** it is excluded from assignment by every kind until that row is cleared

#### Scenario: A node under one kind of test is not assigned another
- **WHEN** a node has an open `testrun_in_progress` row from a `mixnode_stress` test
- **THEN** it is excluded from both liveness kinds until that row is cleared, and vice versa

#### Scenario: Consecutive runs against one node rotate through its addresses
- **WHEN** a node announcing both an ipv4 and an ipv6 address is assigned by the same kind on two successive occasions
- **THEN** the second assignment targets the other address, so both are exercised in turn rather than whichever one a refresh happened to store

#### Scenario: An abandoned run still advances the rotation
- **WHEN** an assignment is handed out and no result is ever submitted for it
- **THEN** that kind's rotation pointer for the node has already advanced, so its next assignment of the node targets its next address rather than repeating the same one

#### Scenario: Kinds do not disturb each other's rotation
- **WHEN** a liveness test and a stress test are both assigned for one node over time
- **THEN** each kind advances its own rotation pointer, so neither skips addresses because of the other

#### Scenario: A node freed by one kind is immediately available to another
- **WHEN** a node's stress test finishes and its in-flight row clears
- **THEN** it is eligible for a liveness assignment straight away, the per-node lock being the whole of the mutual exclusion between kinds

#### Scenario: A liveness assignment carries a wave
- **WHEN** an agent is assigned liveness work and many nodes are eligible
- **THEN** up to that kind's wave size of targets are returned in one assignment, each with its own in-flight row and lease

#### Scenario: No eligible node yields an empty assignment
- **WHEN** no route run is to be handed out and no enabled kind has an eligible node, every node each kind may assign being either in progress or tested by that kind more recently than its `staleness_age`
- **THEN** the agent receives an empty assignment and exits without testing

### Requirement: The orchestrator authorises both of an announcing agent's addresses on-chain in one transaction

An agent SHALL announce a PAIR of mixnet socket addresses, one ipv4 and one ipv6, because a tested node sees whichever family it was reached over as the source of the probe traffic and gates on that source ip; authorising only one family would leave probes over the other rejected. An agent SHALL additionally announce the base58 ed25519 CLIENT IDENTITY public key it will present when opening a gateway client session, derived from its noise key rather than provisioned, so that the gateway session exemption can be keyed on a verified identity instead of a source address.

On `POST /v1/agent/announce` the orchestrator SHALL reject with a 400, before touching any state, an announcement whose addresses are not one plain ipv4 address and one ipv6 address that is not ipv4-mapped. Such a pair MUST NOT be normalised into shape, because an ipv4-mapped ipv6 address collapses onto the ipv4 one when a node canonicalises the authorised set, leaving the agent with a single authorised ingress while both the contract and the orchestrator believe it has two, and because rewriting an address would authorise something the agent never announced and will not use in its sphinx return hop. An announced identity key that is not valid base58 decoding to 32 bytes MUST likewise be rejected before any state is touched, but NOT by a check at that same point: the announce request MUST carry the identity as a typed ed25519 public key rather than an unvalidated string, so the malformed case is rejected during request deserialisation and is unrepresentable by the time the handler runs. The address pair cannot be handled that way because its rule is a relation between two individually well-formed addresses. The consequence is that a malformed identity answers with the deserialisation rejection's status rather than this 400, which is accepted: the property the requirement exists to protect is that nothing is cached and nothing is written on-chain, and that holds more strongly when the handler is never entered at all.

It MUST then upsert the agent into its in-memory `KnownAgents` cache, keyed by the agent's ipv4 mixnet socket address with the ipv6 address and the identity key held inside the entry, and, if the agent was not already announced, MUST authorise BOTH addresses in the network-monitors contract by submitting ONE transaction carrying an `AuthoriseNetworkMonitor` message per address, each with the agent's base58 x25519 noise key, noise version, and identity key, then mark the agent announced. Both authorisations MUST travel in a single transaction so that an agent is never left with only one of its addresses authorised. A contract transaction failure MUST surface as a 500 and leave the agent un-announced; re-announcing is safe because the contract's agent save is an upsert. An agent whose announced noise key, ipv6 address, OR identity key differs from the cached one MUST have its announced flag reset so it is re-authorised, and that divergence SHOULD be surfaced (log plus counter) because a superseded ipv6 address stays authorised in the contract. One counter covering all three is sufficient, and the identity MUST NOT get a series of its own: it is derived from the noise key, so it cannot diverge unless the noise key does, and a dedicated series would read flat zero outside a change to the derivation itself. The log MUST still name which of them diverged, since that is where the distinction is actually needed. This on-chain write is what ultimately causes network nodes to accept the agent's probe connections and to recognise its client sessions.

Because the identity is carried on an OPTIONAL contract field and the save is an upsert keyed by socket address, agents authorised before the field existed acquire it on their next announcement with no backfill step and with no revocation of the old entry: the announcement rewrites both of the agent's entries in place. A cached entry therefore ALWAYS carries an identity, because the rehydration drop rule above leaves an identity-less on-chain entry out of the cache rather than admitting one that no consumer could use.

#### Scenario: A first announcement authorises both addresses on-chain
- **WHEN** a not-yet-announced agent calls `announce`
- **THEN** the orchestrator writes a single transaction carrying one `AuthoriseNetworkMonitor` message for each of the agent's two addresses, both with its noise key and its identity key, and marks it announced

#### Scenario: A contract failure is not silently swallowed
- **WHEN** the authorisation transaction fails
- **THEN** the announce call returns a 500 and the agent remains un-announced, with neither address authorised

#### Scenario: A malformed address pair is rejected outright
- **WHEN** an agent announces two addresses of the same family, the same address twice, or an ipv4-mapped ipv6 address
- **THEN** the call is rejected with a 400 and nothing is cached or written on-chain

#### Scenario: A malformed identity key is rejected outright
- **WHEN** an agent announces an identity key that is not valid base58 decoding to 32 bytes
- **THEN** the request is rejected while being deserialised, so the handler never runs and nothing is cached or written on-chain

#### Scenario: A changed identity key triggers re-authorisation
- **WHEN** an already-announced agent announces an identity key that differs from the cached one
- **THEN** its announced flag is reset, both addresses are authorised again carrying the new identity, and the divergence is logged and counted

### Requirement: Network nodes learn the authorised-agent set from the contract and gate connection, routing, and replay-bypass on it

A Nym node SHALL derive which network-monitor agents may probe it directly from the network-monitors contract, not from any orchestrator or nym-api. A node MUST load the full authorised-agent set once at startup (via `get_all_network_monitor_agents`; a failed load aborts node startup) and MUST thereafter keep it current in REAL TIME through a nyxd websocket event subscription that dispatches `AuthoriseNetworkMonitor`, `RevokeNetworkMonitor`, and `RevokeAllNetworkMonitors` contract events. This is an event subscription, NOT a periodic contract poll; the node's periodic topology refresher explicitly preserves (does not reload) the agent set.

The node MUST fold the set into THREE shared, lock-free structures: a canonical-IP-keyed routing set (`RoutableNetworkMonitors`), a canonical-IP-keyed noise-key map (`NoiseNetworkView`, in which one IP may host several agents disambiguated by port), and a set of announced monitor ed25519 CLIENT IDENTITIES keyed by that identity rather than by any address. The two IP-keyed structures MUST key on `IpAddr::to_canonical()` at insert AND lookup so that a v4-mapped-IPv6 form matches its canonical IPv4 form. The identity set MUST tolerate the same identity arriving from several agent entries, since an agent authorises one entry per address family and both carry its identity, and MUST tolerate entries carrying no identity at all, which is a validly authorised agent that simply cannot be recognised on the client-session path. There is no separate "extra initiator IPs" allowlist; inbound acceptance is a facet of the noise map. The authorised set MUST gate five behaviours: (1) the Noise responder handshake - an inbound connection from an IP not in the noise map falls back to raw TCP and the agent's handshake fails; (2) packet routing through `NetworkRoutingFilter`, in which a packet originating from an authorised monitor may ONLY be routed to another authorised monitor; (3) most importantly, the sphinx REPLAY / bloomfilter BYPASS - a packet detected as replayed MUST be dropped as a replay UNLESS it originates from an authorised network-monitor agent IP, which is the mechanism that lets the agent's deliberately-replayed probe header (see the `reuse_header` requirement) be processed rather than filtered; (4) FINAL-HOP DELIVERY - a final-hop packet originating from an authorised monitor MUST be processed and delivered to a live client session, and MUST NOT be written to the recipient's on-disk store if no session is live, so that a packet which did not arrive on the socket was definitively not delivered and monitor traffic cannot accrue undeliverable stored messages on every gateway; and (5) CLIENT SESSION METERING - a client websocket session whose registration handshake authenticates an ed25519 identity in the announced-identity set MUST be treated as an ephemeral monitor session: it MUST NOT be metered for bandwidth, MUST NOT require any bandwidth credential, and MUST NOT persist a shared-key, bandwidth, or stored-message entry.

Gates (4) and (5) are what make gateway liveness testing possible; before them a monitor's final-hop packets were dropped outright as unsupported, and a monitor could not open a client session without presenting bandwidth credentials.

Gates (1) through (4) are keyed by SOURCE IP only (not public key); the port is effectively ignored on the agent-as-initiator probe path (it is consulted only when the node dials an agent). Gate (5) is the ONE exception and MUST be keyed on the handshake-verified client identity, with the source IP playing no part, because the client websocket port performs no Noise handshake and so can never be covered by the follow-up that moves the mixnet gates onto the Noise-authenticated static key, and because the exemption it guards is not confined by gate (2): a packet handed to a gateway over a client session is forwarded without the monitor flag and may therefore be routed to any known node, so an IP-keyed exemption inherited by a co-tenant behind a shared host port or a recycled address pool would grant unconfined unmetered transit.

The consequences are: an agent cannot successfully probe a node until it is authorised on-chain AND that authorisation event has been ingested by the node (propagation is bounded by block inclusion plus websocket delivery, on the order of seconds, NOT by any refresh interval); for gates (1) through (4) the IP the agent actually connects from MUST equal one of the `mixnet_address` IPs recorded on-chain for it (an egress IP that is neither, whether through NAT or a third interface, still breaks all four); an authorised agent with an announced identity obtains unmetered gateway transit for sessions presenting that identity, bounded by the orchestrator's ability to revoke the authorisation; and because there is no periodic reconciliation against the contract, a node that misses a revoke event (for example during websocket downtime) only re-syncs on its next restart's one-time load, which for gate (5) means a revoked monitor keeps its unmetered sessions until then.

Because an agent authorises one ipv4 and one ipv6 address, it occupies TWO entries in each node's structures - one per address, both carrying the same noise key - so a probe arriving over either family passes every gate. The node treats those entries independently: it neither knows nor needs to know that they belong to one agent, and revoking one leaves the other authorised.

Intended follow-ups (recorded here as planned changes, NOT current behaviour): (1) add a periodic reconciliation of each node's authorised-agent set against the contract, so a missed revoke event no longer lingers until the next node restart - this is a prerequisite for liveness scores ever carrying weight, because a node that missed its agents' authorisation events fails every gate and is indistinguishable from a dead node; and (2) gate the replay bypass and the final-hop delivery on the agent's Noise-authenticated x25519 static key rather than its source IP. The current `Noise_XKpsk3` handshake already receives and possession-authenticates that key (the message-3 `se` step proves the agent holds the corresponding private key), so this hardening needs no packet-format change and would remove the source-IP spoofing and NAT-fragility of the present gates. Follow-up (2) covers the MIXNET gates only; the client-session exemption is out of its reach and is why gate (5) is identity-keyed from the outset.

#### Scenario: A newly authorised agent is accepted in near real time
- **WHEN** an orchestrator authorises an agent on-chain and the transaction is included in a block
- **THEN** each node's websocket watcher ingests the `AuthoriseNetworkMonitor` event and adds the agent's IP and noise key to its routing set and noise map without waiting for any refresh interval

#### Scenario: An unauthorised agent cannot complete a handshake or have replays accepted
- **WHEN** an agent that the node has not ingested opens a connection and sends replayed packets
- **THEN** the Noise handshake falls back to raw TCP and fails, and any replayed packet is dropped as a replay because it does not come from an authorised agent IP

#### Scenario: Replayed probe traffic from an authorised agent bypasses the bloomfilter
- **WHEN** an authorised agent sends its deliberately-replayed probe header
- **THEN** the node still runs its replay-detection bloomfilter but bypasses the drop because the packet's source IP is in the authorised network-monitor set, and processes the packet

#### Scenario: A monitor's final-hop packet is delivered to its live session
- **WHEN** an authorised agent sends a final-hop packet to a gateway addressed to a client session it currently holds open
- **THEN** the gateway unwraps it and pushes it into that session

#### Scenario: A monitor's final-hop packet is dropped rather than stored
- **WHEN** an authorised agent sends a final-hop packet whose recipient has no live session
- **THEN** the packet is dropped and nothing is written to the on-disk store

#### Scenario: A monitor's client session needs no bandwidth
- **WHEN** an authorised agent opens a client websocket session presenting its announced ed25519 identity and forwards packets
- **THEN** the session is not metered, no credential is required, and no shared-key, bandwidth, or stored-message entry is persisted for it

#### Scenario: An authorised IP alone does not earn the session exemption
- **WHEN** a client opens a websocket session from an authorised agent's IP but presents an identity that is not in the announced-identity set
- **THEN** the session is metered and requires credentials like any other client's

#### Scenario: Revocation stops acceptance after the event is ingested, with no periodic re-sync
- **WHEN** an agent is revoked on-chain and the node ingests the `RevokeNetworkMonitor` event
- **THEN** the node removes it from the routing set and noise map so new handshakes fail, replays are dropped again, and its client sessions are metered like any other
- **AND** if the node misses that event it will only re-sync the agent set on its next restart, because there is no periodic reconciliation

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

### Requirement: Completed testruns are submitted to nym-api in signed, monotonic batches with at-least-once delivery

The result submitter SHALL forward completed testruns to nym-api, in a SEPARATE STREAM PER TEST KIND. Each stream MUST read its own kind's results table and advance its own persisted watermark, because a testrun id is unique only within its kind and one watermark cannot describe two tables: advancing a shared watermark for one stream would skip unsubmitted rows of another. The results of both stress kinds MUST be submitted to `POST /v3/nym-nodes/stress-testing/batch-submit` and those of both liveness kinds to the liveness endpoint, each family as two streams sharing one destination.

For each stream the submitter MUST read that stream's persisted watermark, fetch completed testruns of that kind after it in ascending id order, and send them in chunks of `result_submission_batch_size` (default 50). Each run of a stress kind MUST be converted to a `StressTestResult` whose `test_performance` is the average of `packets_received / packets_sent` over that kind's fixed measurement set (each `0.0` when `packets_sent` is zero or duplicates were seen), whose `is_mixnode` is true for `mixnode_stress` and false for `gateway_stress`, and whose `was_reachable` is `error.is_none()`. Each run of a liveness kind MUST be converted to a result whose performance is the average over that kind's fixed measurement set, with an interface that produced no measurement counted as zero, and MUST NOT carry the per-interface breakdown it averaged over. That performance MUST then be multiplied by the node's five-hop liveness filed under the newest epoch the orchestrator has materialised, as `network-monitor-five-hop-liveness` defines it, so that nym-api's own liveness figure includes it for as long as this stream exists. A node with none filed there, which includes every node the route test has never measured and, from the epoch after five-hop liveness is disabled, every node, is posted unchanged. Stress results are not scaled. The averaging MUST therefore happen here rather than at nym-api: the denominator is the set the run's role is expected to produce, and neither that role nor the interfaces reach the wire, so the receiver could not reconstruct it. An interface that saw duplicates MUST also count as zero, on the same reasoning as the stress path: a node that forwards one packet and replays it nine times counts ten received against ten sent, so scoring the ratio would hand a perfect result to a node delivering a tenth of the traffic. Each batch MUST be wrapped in a submission content carrying `{ signer, timestamp, results }`, given a timestamp that is strictly increasing across EVERY batch of one submission sweep (bumped by 1 nanosecond if the clock has not advanced since the previous batch), because nym-api's replay guard is per endpoint and two streams post to each, and signed with the orchestrator's ed25519 identity key. Each stream's watermark MUST be advanced only AFTER a successful POST, so a failed submission re-sends the same testruns on the next cycle (at-least-once delivery).

#### Scenario: A posted liveness run carries the node's five-hop liveness
- **WHEN** a mixnode liveness run scoring 1.0 is posted for a node whose five-hop liveness is 0.9
- **THEN** the performance posted to nym-api is 0.9

#### Scenario: A posted stress run is not scaled
- **WHEN** a mixnode stress run is posted for a node whose five-hop liveness is 0.9
- **THEN** its posted performance is the run's own

#### Scenario: A gateway stress run is posted as stress of a non-mixnode
- **WHEN** a gateway stress run is submitted
- **THEN** it is posted to the stress endpoint on its own stream, with `is_mixnode` false

#### Scenario: Only new testruns are submitted, in order
- **WHEN** the submitter runs with a watermark of N for a given kind
- **THEN** it submits testruns of that kind with id greater than N in ascending id order, chunked by the batch size

#### Scenario: One stream's progress does not advance another's
- **WHEN** a liveness batch is submitted successfully while stress results are still pending
- **THEN** only the liveness watermark advances and the pending stress results are still submitted on their own stream

#### Scenario: A failed POST is retried, not skipped
- **WHEN** a batch POST fails
- **THEN** that stream's watermark is not advanced and the same testruns are resubmitted on the next cycle

#### Scenario: Batch timestamps are strictly monotonic
- **WHEN** two batches are produced within the same clock tick, including two from different streams posting to the same endpoint
- **THEN** the second batch's timestamp is bumped so it is strictly greater than the first, satisfying nym-api's replay check

The submitter MUST NOT treat a successful POST as proof that the batch was stored: rows deduplicate at the database, so an accepted batch can store nothing. It MUST therefore read the per-result counts nym-api returns (`accepted`, `duplicates`, `rejected`), record each as a counter, and log a warning whenever `duplicates` or `rejected` is non-zero. A count that is absent (an older nym-api that does not report them) MUST be treated as "not reported" rather than as zero, and so neither logged nor counted.

#### Scenario: A batch that stored nothing is reported rather than silently accepted
- **WHEN** nym-api accepts a batch but deduplicates every result in it away
- **THEN** the submitter records the duplicate count and logs a warning, rather than inferring success from the 200 response

#### Scenario: Absent counts are not mistaken for zero
- **WHEN** the submitting orchestrator is talking to a nym-api that does not report the per-result counts
- **THEN** submission proceeds normally and no count is recorded or warned about, because "not reported" is distinct from "nothing stored"

### Requirement: Stale in-flight dispatches and old results are evicted

The stale-data eviction task SHALL clear `testrun_in_progress` rows whose `expires_at` has passed, so that a dispatch abandoned by a crashed or hung agent frees its node for reassignment, and MUST delete completed testruns older than `testrun_eviction_age` (default 7 days) from every kind's results table. One eviction sweep MUST run before the HTTP server begins serving.

These two duties SHALL run on independent cadences, `lease_release_interval` for releasing expired dispatches and `retention_sweep_interval` for deleting old rows, because their requirements are opposed: a held lease excludes its node from assignment and so must be released well inside the shortest lease budget, whereas deleting rows past a multi-day retention is expensive and need happen only rarely. Neither cadence SHALL be derived from the other, nor from any one kind's lease budget: a single cadence computed from the stress budget leaves an abandoned liveness wave holding its targets for several times its own lease.

The deadline MUST be materialised on the in-progress row at hand-out rather than derived by the sweep from a single global timeout, because different test kinds have different budgets (a stress run is minutes, a liveness wave is seconds) and a future kind may be more expensive still. The sweep therefore requires no knowledge of kinds.

#### Scenario: A timed-out dispatch is released
- **WHEN** a `testrun_in_progress` row's `expires_at` has passed
- **THEN** it is removed and the node becomes eligible for assignment again

#### Scenario: Kinds with different budgets coexist
- **WHEN** a long-budget stress dispatch and a short-budget liveness dispatch are both in flight
- **THEN** each is evicted according to its own deadline, and the short one does not keep the long one alive nor vice versa

#### Scenario: Old results are pruned
- **WHEN** completed testruns are older than `testrun_eviction_age`
- **THEN** they are deleted from their kind's results table

#### Scenario: Releasing leases does not wait on retention
- **WHEN** an abandoned dispatch of the shortest-lease kind passes its deadline between two retention passes
- **THEN** it is released on the next lease-release tick rather than waiting for a retention pass, so the node is excluded from assignment for no longer than one lease-release interval past its deadline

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

### Requirement: The agent authenticates to the orchestrator with a static bearer token and does not sign requests

Every agent-to-orchestrator call SHALL carry the orchestrator's shared `agents_token` as a bearer token. There MUST be no ed25519 (or other) request signing at the agent-to-orchestrator layer; the agent's on-chain identity is its pair of socket addresses plus x25519 noise key, written to the contract by the orchestrator at announce time, not proven per-request to the orchestrator. A corollary is that the orchestrator cannot distinguish an agent re-provisioned with a new noise key from a different agent claiming its ipv4 socket address, so a changed announcement is accepted and surfaced rather than rejected.

#### Scenario: Calls are bearer-authenticated only
- **WHEN** the agent announces, requests work, or submits a result
- **THEN** it authenticates solely with the bearer token and signs nothing

### Requirement: A mixnode stress test is a two-hop self-loop probe with a fixed connectivity, bloomfilter, and load sequence

A mixnode stress test SHALL route packets over a two-hop path `[tested_node, this_agent]`, so the tested node acts as a forward mix hop relaying each packet straight back to the agent's own listener. Packets MUST be `AckPacket`-sized sphinx packets typed as mix packets, each carrying a 16-byte payload of `{ id: u64, sending_timestamp }`, with per-hop sphinx delay `packet_delay` (default 50 milliseconds). A run MUST proceed through: establishing an outbound Noise egress connection to the node as initiator; spawning an ingress listener that accepts a connection only from an address the tested node is known by and completes a Noise handshake as responder; a connectivity probe (one packet, whose round trip minus `packet_delay` becomes the baseline `approximate_latency`); a bloomfilter probe (only when `reuse_header` is set); the load test; result collection; and teardown. A failure at the egress, connectivity, or bloomfilter step MUST abort the run with the error recorded in the result rather than crashing the agent.

The agent's own hop in the sphinx route MUST carry whichever of its two announced addresses matches the family of the address being tested, so that a run exercises one family in both directions rather than measuring the node's ipv6 ingress against its ipv4 egress.

Ingress acceptance MUST treat EVERY address the node is known by (all of `node_ips`, plus the assigned address) as the node itself, compared on canonical form, because a multi-homed node may return the packets from an address other than the one it was reached on, and because a dual-stack listener reports ipv4 peers in their ipv4-mapped ipv6 form. The tested node's noise key MUST likewise be registered under every one of those addresses, not only the assigned one: the Noise responder handshake looks the initiator up by source ip and silently downgrades to raw TCP on a miss, which the listener then rejects as the node not speaking the protocol. Both gates therefore have to learn the same set, or widening one only moves the failure to the other.

#### Scenario: The tested node loops packets back to the agent
- **WHEN** a mixnode stress test runs against a node
- **THEN** each probe packet enters the node as a mix hop and is relayed back to the agent's own ingress listener

#### Scenario: An ipv6 run is measured over ipv6 in both directions
- **WHEN** the assigned address is the node's ipv6 address
- **THEN** the sphinx return hop carries the agent's ipv6 address, so the node returns the packets over ipv6 rather than over ipv4

#### Scenario: A node replying from another of its addresses is still accepted
- **WHEN** the tested node returns the probe packets from an announced address other than the one it was reached on
- **THEN** the agent accepts the connection and completes the Noise handshake, because that address is one it knows the node by and the node's noise key is registered under it

#### Scenario: A node that never returns the connectivity packet aborts the run
- **WHEN** the connectivity probe packet does not come back
- **THEN** the run aborts and the failure is recorded in the result

### Requirement: The load test sends at a fixed rate for a fixed window and deduplicates returns by packet id

The load test SHALL send packets in batches of `sending_batch_size` (default 50), one batch per `batch_interval` (computed as `sending_batch_size / target_rate` seconds), using an interval whose missed-tick behaviour is "delay" so it does NOT burst to catch up. It MUST stop when `sending_duration` (default 30 seconds) elapses or when `expected_packets` (computed as `floor(target_rate * sending_duration)`, `target_rate` default 1000 packets/second) have been sent. Collection MUST drain immediately-available returned packets and then wait up to `waiting_duration` (default 5 seconds) for stragglers. Returned packets MUST be deduplicated by their `id`; a duplicate MUST set a `received_duplicates` flag and log an alarm. The received count MUST be the number of distinct, successfully-decrypted returned packets; undecryptable packets are dropped.

#### Scenario: Sending holds the target rate without bursting
- **WHEN** the sender falls behind its tick schedule
- **THEN** it delays rather than sending a catch-up burst, keeping to the target rate

#### Scenario: Duplicate returns are flagged
- **WHEN** the same packet id is returned more than once
- **THEN** the duplicate is not double-counted, the `received_duplicates` flag is set, and an alarm is logged

### Requirement: `reuse_header` replays one sphinx header to exercise the node's bloomfilter-bypass path

When `reuse_header` is enabled (the default), the agent SHALL pre-build a single sphinx header once, re-derive the per-hop payload keys by replaying the route key exchange, and re-encapsulate a fresh 16-byte payload into that shared header for every packet - deliberately REPLAYING the same header so that it exercises the node's replay/bloomfilter-bypass path for authorised monitors. When `reuse_header` is disabled, the agent MUST build a fresh header and sphinx key per packet. The bloomfilter probe step runs only under `reuse_header`, confirming before the load test that the node is configured to accept the monitor's replayed traffic.

#### Scenario: The default replays one header
- **WHEN** `reuse_header` is enabled
- **THEN** every load-test packet reuses the same sphinx header with a fresh payload, relying on the node's authorised-monitor replay bypass

#### Scenario: The bloomfilter probe validates the bypass first
- **WHEN** `reuse_header` is enabled and the bloomfilter probe packet does not come back
- **THEN** the run aborts before the load test, because the node is not accepting the monitor's replayed header

### Requirement: On success the reported sent count is forced to the expected count so back-pressure is penalised

On the successful completion of the load test the agent SHALL overwrite the reported `packets_sent` with `expected_packets` (`floor(target_rate * sending_duration)`), rather than the number it actually managed to push through. This makes the downstream `received / sent` ratio effectively `received / expected`, so a node that throttled the agent via TCP back-pressure - preventing it from pushing all expected packets - is correctly penalised as if all expected packets had been sent. The per-batch actual-sent counts MUST remain in place for the send-error early-exit path, so partial progress is still visible when a run aborts mid-send.

#### Scenario: A throttling node is scored as if fully loaded
- **WHEN** a node applies TCP back-pressure so the agent sends fewer than `expected_packets`
- **THEN** on success the reported `packets_sent` is set to `expected_packets`, lowering the node's `received / sent` score

#### Scenario: A send error preserves the actual sent count
- **WHEN** the load test aborts on a send error
- **THEN** the last per-batch actual-sent count is reported, not the expected count

### Requirement: The per-node result captures counts, handshake and latency statistics, and an optional error

Each test SHALL produce a result carrying `time_taken`, an optional `error`, and measurements SHAPED BY ITS KIND: one named measurement per interface the kind exercises, so that a result can neither omit an interface its kind requires nor carry one it does not. The kind is the tag of that shape rather than a separate field, so the two cannot disagree. Each measurement MUST carry: ingress and egress Noise-handshake durations; the sphinx packet delay; `packets_sent` and `packets_received`; the baseline `approximate_latency`; the per-packet round-trip distribution (minimum, mean, median, maximum, standard deviation); and a `received_duplicates` flag. The latency of the agent's own batch sends is NOT measured: it describes the agent's socket rather than the node, and nothing read it. A `mixnode_stress` or `mixnode_liveness` run carries exactly one measurement (`mix_forwarding`); a `gateway_liveness` or `gateway_stress` run carries one per phase (`client_ingest` and `client_delivery`). Only a critical failure (for example an inability to bind the ingress listener) MUST bubble up as an error return; node-level failures (no response, bloomfilter misconfiguration, a rejected Noise handshake, a refused client session) MUST be recorded inside the returned result so the orchestrator always receives partial data.

The per-interface breakdown MUST be persisted and exposed on the operator read surface even though downstream consumers receive only the averaged score, because a gateway with a healthy ingress and a dead egress is otherwise indistinguishable from one that is uniformly half-lossy.

The submission that carries a result to the orchestrator MUST additionally report WHICH address was tested, and that address MUST be persisted with the run and exposed on the operator read surface. A node may announce several addresses of which only some are healthy, so without it a per-address failure is indistinguishable from a dead node and gets averaged into that node's single result series.

Latency statistics MUST be recorded but MUST NOT contribute to any score. Two confounds make them unsuitable for scoring today: a node defers replay checking in batches bounded by its deferral time and pending-packet count and only defers when its bloomfilter lock is contended, so a low-volume probe measures a busy node as slower than an idle one in a step function; and measurements taken inside a concurrent wave include the agent's own queueing. Consequently liveness latency figures MUST NOT be compared with stress-test latency figures.

#### Scenario: A node-level failure still yields a result
- **WHEN** a node fails to respond, is misconfigured, or refuses the Noise handshake
- **THEN** the agent returns a result with the failure recorded in its `error` field rather than failing the job

#### Scenario: A result is attributable to the address it measured
- **WHEN** a run against one of a node's several announced addresses fails
- **THEN** the stored run records the tested address, so the failure is attributable to that address rather than to the node as a whole

#### Scenario: A gateway result keeps its per-phase breakdown
- **WHEN** a gateway liveness run is stored and read back
- **THEN** the ingress and egress measurements are separately visible, alongside the averaged score submitted downstream

#### Scenario: A rejected handshake scores zero rather than being excluded
- **WHEN** a node rejects the agent's Noise handshake, so nothing can be measured
- **THEN** the result records the failure and scores zero, because a node that will not accept a connection is not routable and an unmeasurable node must not score better than a measurably broken one

### Requirement: nym-api accepts batches only from contract-authorised orchestrators after staleness, replay, and signature checks

The nym-api handler for `POST /v3/nym-nodes/stress-testing/batch-submit` SHALL validate each submission through six ordered steps: (1) reject the batch if its body is older than a 30-second staleness window; (2) reject it unless the signer's ed25519 public key is in the `NetworkMonitorsCache` authorised set, which is populated from the network-monitors contract's authorised-orchestrator identity keys and refreshed lazily on a TTL (default 30 minutes); (3) reject it unless its timestamp is strictly greater than the per-signer high-water mark held in an in-memory `LastNMSubmissions` map, falling back to the process-online time when no prior submission is recorded (for example after a restart); (4) reject it unless the ed25519 signature over the JSON body verifies against the signer; (5) update the per-signer high-water mark; and (6) validate and insert the individual results.

The per-signer high-water mark MUST be scoped to the submission endpoint. Each ingest endpoint MUST keep its own map, so that two streams signed by one orchestrator identity cannot invalidate each other's timestamps.

Because the per-signer high-water mark is held in memory, it resets to the process-online time on restart; the database primary-key dedupe described in the next requirement is what ultimately guarantees idempotency. Intended follow-up (recorded here as a planned change, NOT current behaviour): persist the per-signer high-water mark across restarts as defense-in-depth.

#### Scenario: A batch from an unknown signer is rejected
- **WHEN** the signer's key is not in the contract-derived authorised set
- **THEN** the submission is rejected as unauthorised

#### Scenario: A replayed or out-of-order batch is rejected
- **WHEN** a batch's timestamp is not strictly greater than the signer's last accepted timestamp for that endpoint
- **THEN** the submission is rejected

#### Scenario: A tampered batch fails the signature check
- **WHEN** the body does not match its ed25519 signature for the given signer
- **THEN** the submission is rejected as failing its integrity check

#### Scenario: One endpoint's high-water mark does not gate another's
- **WHEN** the same orchestrator submits to the stress and liveness endpoints with interleaved timestamps
- **THEN** each endpoint evaluates monotonicity against its own map and both submissions are accepted

### Requirement: Per-entry validation drops invalid rows without failing the batch, and rows deduplicate at the database

Within an accepted batch, nym-api SHALL validate each result independently: an entry whose `test_performance` lies outside the range `[0.0, 1.0]` MUST be logged and skipped WITHOUT failing the batch. An entry MUST NOT be skipped for its role: a gateway's stress result is stored like a mixnode's, and whether it counts towards the gateway's score is the consumer's decision, per "Stored stress-test scores feed node performance and rewarding through a defined consumer surface". Surviving rows MUST be inserted into the `nym_node_stress_testing_result` table using an insert-or-ignore semantics, so an at-least-once resend of the same testrun is deduplicated at the database. An empty result set MUST be a no-op.

A measurement's identity MUST be the measurement itself - `(node_id, test_timestamp, submitter_pubkey)`, held as a UNIQUE constraint - and MUST NOT be the submitting orchestrator's `testrun_id`, which is an AUTOINCREMENT counter in that orchestrator's own database and is NOT durable: the orchestrator's storage may be wiped, restarting the counter from 1 while its on-chain ed25519 identity persists. Keying on it meant every resubmitted id collided with a stored row and was discarded silently behind a 200 response until the counter climbed back past its previous high-water mark, which takes about as long as the wiped database had been alive. `testrun_id` MUST still be stored, for tracing a row back to the orchestrator's own read surface, but carries no uniqueness guarantee. Each row MUST additionally carry an `id INTEGER PRIMARY KEY AUTOINCREMENT` as a stable store-assigned handle; AUTOINCREMENT (rather than a bare rowid alias) is required so that ids are not reused once retention pruning deletes rows, since reuse would reintroduce the same class of collision one layer up.

The UNIQUE constraint's column order MUST lead with `(node_id, test_timestamp)` so that its backing index also serves the per-node windowed average, which is the only read query against the table and which the previous `(testrun_id, submitter_pubkey)` key could not serve at all.

Because insert-or-ignore makes "accepted" and "stored" different outcomes, the response MUST report the split: how many results were newly stored, how many deduplicated against an already-stored measurement, and how many were dropped by per-entry validation, the three summing to the number submitted. nym-api MUST additionally log a warning when any result deduplicated away. Every count MUST be optional on the wire so that this response stays readable by an orchestrator predating it, and so that adding the counts cannot turn a stored batch into a decode failure at a reader that ignores them.

#### Scenario: A batch that stores nothing is distinguishable from one that stores everything
- **WHEN** every result in an accepted batch deduplicates against an already-stored measurement
- **THEN** the response reports zero accepted and a non-zero duplicate count, and nym-api logs a warning, rather than returning an indistinguishable success

#### Scenario: An out-of-range performance value is skipped
- **WHEN** an entry's `test_performance` is outside `[0.0, 1.0]`
- **THEN** it is logged and skipped while the rest of the batch is inserted

#### Scenario: A gateway's stress result is stored
- **WHEN** an entry's `is_mixnode` is false
- **THEN** it is validated and stored like any other entry

#### Scenario: A resent testrun does not duplicate rows
- **WHEN** the same measurement, `(node_id, test_timestamp, submitter_pubkey)`, is submitted twice due to an at-least-once retry
- **THEN** the second insert is ignored and no duplicate row is created

#### Scenario: A wiped orchestrator's restarted counter does not lose measurements
- **WHEN** an orchestrator's database is wiped, so it re-emits `testrun_id` values it has already used, against a nym-api still holding rows under those ids
- **THEN** each new measurement is stored, because its identity is its `(node_id, test_timestamp, submitter_pubkey)` triple rather than the reused id

### Requirement: The signed submission payload is a JSON-signed SignedMessage envelope

The submission payload SHALL be a `StressTestBatchSubmission`, a `SignedMessage<StressTestBatchSubmissionContent>` serialised as a camelCase `{ body, signature }` envelope where `signature` is the base58 ed25519 signature over the JSON serialisation of `body`. The `body` MUST carry `{ signer: ed25519 public key, timestamp, results }`, and each `results` entry MUST be a `StressTestResult { testrun_id, node_id, is_mixnode, test_timestamp, test_performance, was_reachable }`. The signed bytes MUST be the exact JSON serialisation of `body`, so byte-exact round-tripping of that JSON is required for the signature to verify.

#### Scenario: The signature covers the JSON body
- **WHEN** a submission is produced
- **THEN** its signature is an ed25519 signature over the JSON serialisation of `body`, verified by re-serialising `body` and checking it against `signer`

### Requirement: Stored stress-test scores feed node performance and rewarding through a defined consumer surface

The stored stress-test and liveness results SHALL form the subsystem's output contract to the rest of nym-api; the detailed behaviour of each consumer is owned by its own capability, and this requirement fixes only WHICH subsystems read the results and FOR WHAT. The stored per-node stress results MUST be aggregated (average performance and a reachability flag over a configured window) into a stress-testing score; the stored per-node liveness results MUST be aggregated the same way into a separate liveness score; each score MUST feed the node performance provider, which folds them - together with routing and configuration components - into each node's detailed performance, each gated by its own `use_*_data`, `minimum_available_*_results`, and `*_score_weight` configuration flags; and in legacy mode the resulting composite performance MUST flow into rewarding and active-set selection via the node's rewarding-performance derivation.

Everything this requirement describes is nym-api's OWN figure, and it is computed in legacy mode only, that is while `use_performance_contract_data` is off. With it on, nym-api MUST compute no figure of its own: the node-status refresher MUST skip the provider reads, the availability thresholds, the config score and the carry-over below, and MUST instead build the annotation map from the performance contract's verified routing figure, as "In contract mode nym-api publishes the verified routing figure as each node's performance" specifies. That map MUST replace the previous one rather than be merged into it, because the annotation cache is persisted, so a legacy map loaded from disk would otherwise go on being served after the switch is turned on. The `[performance_provider.scoring]` section MUST still be validated by the rules below and MUST have no effect while the switch is on, so that turning the switch on or off is a single change and leaves the weights in force before it untouched. In that mode rewarding and active-set selection take each node's figure from the performance contract, as "In contract mode rewarding pays the contract's figure for the sealed epoch" and "In contract mode the active set is selected by the contract's figure, and by stake alone when nothing was submitted at the epoch" specify.

Liveness MUST be INERT by default, so that it is recorded and queryable without affecting performance or rewarding until an operator deliberately enables it. This is required because two populations will score zero on liveness for reasons unrelated to their forwarding capability: nodes that have not ingested their agents' on-chain authorisations, and gateways not yet carrying the final-hop and monitor-session behaviour that gateway liveness depends on.

Node performance SHALL be computed as the weighted mean of whichever delivery properties APPLIED to that node, renormalised over their weights, MULTIPLIED by the node's config score. The properties are the legacy v1 routing score, the v3 stress score and the v3 liveness score; they measure the same thing from different sources, so their weights are proportions of one figure rather than independent axes.

This supersedes a formula in which each enabled component took its weight and `routing x config` absorbed the remainder. That form let a component ESCAPE the config gate: with stress at 0.3, three tenths of a node's performance was immune to its configuration score, so a node that was out of date, unfunded or had not accepted the terms could partially buy that back by stress-testing well. Multiplying the whole delivery figure by the config score removes that shield, and the difference for a given node is exactly `stress_weight x stress_score x (1 - config_score)` - zero for a node whose config score is 1.0.

Renormalisation over the APPLIED set is required rather than optional, because that set varies for two reasons outside the operator's control. A property may not apply to a node at all - stress testing covers gateways only while `include_gateways` is on, so a gateway outside that scope would otherwise be docked the stress share for a test that does not count - and a property may be dropped mid-flight when its availability threshold trips because an orchestrator is down, which would otherwise deflate every node's score for a fault that is not theirs. A consequence MUST be documented: effective weights therefore differ by role, so a declared weight is a share of whatever applies rather than a fixed fraction.

The ENABLED properties' weights MUST sum to 1.0, checked at startup. At least one property MUST be enabled with a non-zero weight, and at least one of legacy v1 routing or liveness MUST be enabled: stress testing applies to gateways only with `include_gateways`, so on its own it can leave every gateway with an empty applied set and no definable score. When a node's applied set IS empty, NO score may be computed for it.

The stress scope SHALL be every node declaring the mixnode role and, only while `[performance_provider.scoring.stress_testing].include_gateways` is on, every node declaring the entry-gateway role. The switch MUST default to off, so that the gateways' stored stress results change no score until an operator turns it on. The stress availability threshold MUST be measured over that scope on both sides of its ratio, the nodes in scope with a reachable sample over the nodes in scope: counting a reachable sample of a node outside the scope would let gateways' results stand in for missing mixnode ones while the switch is off. With the switch on, mixnodes and gateways share the one ratio, so it SHOULD be turned on only once the network monitor has stress-tested gateways for a whole stress data window; before that, the gateways without a sample lower the ratio and can drop stress for every node.

Its previous annotation MUST then be carried over only when the gap is nym-api's own fault: this refresh's availability threshold dropped a component the node is eligible for by nym-api's current description of it, and a zero would slash it for an outage that is not its own. The carried annotation MUST keep its previous performance figures and MUST take the node's current rewarded-set role and chain capabilities. Every other node without a score MUST be dropped from the annotation map and is served 0, like a node never annotated: a node nym-api cannot describe is eligible for no component and scores config zero anyway, a node no longer bonded has nothing to be scored for, and a node whose gap is not nym-api's fault must not be served its last figure, because a node that has shut down would otherwise keep it. A carried annotation MUST have no age limit. A carried node is still described, so one that stops answering drops out with the next rebuild of the describe cache, whereas a cap would empty every annotation at once during an orchestrator outage longer than it.

Inertness MUST rest on the component's `enabled` flag defaulting to off, NOT on its weight defaulting to zero. A zero default weight was specified originally and is REJECTED: it is a second gate on the same property, and its only observable effect is a state in which the component reads as enabled while changing nothing, which is indistinguishable from a broken feature. The weight SHOULD therefore default to the value the component is expected to carry once switched on, making enabling a single change. The consequence MUST be documented where an operator will see it: enabling takes effect immediately at that weight, so the divergence surface is to be consulted BEFORE the flip rather than after.

While the weight is zero, nym-api MUST expose a DIVERGENCE surface comparing each node's aggregated liveness score against the v1 monitor's routing score, PER NODE, carrying the two scores, their difference, whether any liveness sample reached the node, and the node's declared role. It MUST list every liveness-eligible bonded node including those with no sample yet, so that coverage and comparison are readable together: the decision to weight liveness needs both how much of the fleet has been measured and how the measured part compares. It MUST omit nodes the orchestrator would never assign a liveness test, since those have no divergence to report rather than a divergence of zero. This surface is the evidence on which the eventual decisions to weight liveness, and separately to retire the v1 routing score, are to be based.

It MUST be served under the UNSTABLE route tree and is explicitly TEMPORARY: it exists to inform those two decisions and is to be deleted once they are made, so nothing durable may be built on it. With `use_performance_contract_data` on it MUST stay mounted and answer 503 naming nym-api's own figure as missing: contract mode computes no routing score, and the liveness its annotations carry is the contract's median rather than nym-api's own figure the surface compares.

The only dimension beyond the per-node rows is the declared role, and only because nym-api already holds it. Bucketing on whether the node announces a wss entry was considered and REJECTED as unjustified complexity: it is inert for mixnodes, which announce no entry interface at all and will be most of the population, and it is second-order to the confound that actually dominates during rollout, namely whether a node yet carries the behaviour liveness depends on. The consequence is accepted rather than hidden: because this subsystem probes only the plain-ws ingress, a gateway with a broken TLS ingress will diverge for a reason this design created, and reading a gateway's divergence requires knowing that. The role field is what signals which of the two unrelated probe paths produced a row.

#### Scenario: Stress scores contribute to node performance when enabled
- **WHEN** stress-testing data is enabled and a mixnode has at least the minimum number of available results
- **THEN** its averaged stress score is folded into its detailed performance according to the configured weight

#### Scenario: Liveness scores are inert by default
- **WHEN** liveness results are stored and aggregated with the default configuration
- **THEN** they are queryable and appear on the divergence surface, but contribute nothing to any node's performance or reward, because the component's own enable flag is off

#### Scenario: A gateway outside stress scope is not docked the stress share
- **WHEN** stress testing is enabled with `include_gateways` off and a gateway is scored
- **THEN** the properties that do apply are renormalised to carry the whole measurement, so the gateway is scored on what it has rather than losing the stress share

#### Scenario: include_gateways puts a gateway's stress into its score
- **WHEN** stress testing is enabled with `include_gateways` on and a gateway has stored stress results in the window
- **THEN** its averaged stress score is folded into its performance at the stress weight, as a mixnode's is

#### Scenario: Out-of-scope samples do not count towards the stress threshold
- **WHEN** `include_gateways` is off and nym-api holds reachable stress results for gateways
- **THEN** the stress availability ratio counts only the mixnodes with a reachable sample, over the mixnodes

#### Scenario: Configuration gates every property
- **WHEN** a node with an imperfect config score scores well on a delivery property
- **THEN** that property's contribution is multiplied by the config score like every other, so a good delivery score cannot lift the node above its configuration ceiling

#### Scenario: A node with nothing applicable keeps its previous annotation
- **WHEN** no delivery property applies to a node because this refresh's availability threshold dropped a component the node is eligible for
- **THEN** no score is computed for it and its previous performance figures stand, under its current rewarded-set role and chain capabilities, rather than being replaced by a fabricated figure

#### Scenario: A node with nothing applicable through no fault of ours is dropped
- **WHEN** no delivery property applies to a node and no availability threshold dropped a component it is eligible for, as for a described node declaring no role while liveness is the only property enabled
- **THEN** it is left out of the annotation map and served 0, rather than keeping a figure from an earlier refresh

#### Scenario: An undescribed node is never carried over
- **WHEN** a node nym-api can no longer describe had an annotation, and this refresh's availability threshold dropped a component
- **THEN** it is left out of the annotation map, because it is eligible for no component, and is served 0

#### Scenario: Contract mode replaces nym-api's own annotations
- **WHEN** `use_performance_contract_data` is on, the annotation cache holds a legacy map loaded from disk, and a performance snapshot has settled
- **THEN** the next refresh replaces that map with annotations built from the contract's verified routing figure, reading no stress, liveness or routing data and computing no config score

#### Scenario: Divergence is reported per node
- **WHEN** a gateway scores zero on liveness while the v1 monitor scores it as routable
- **THEN** the surface reports that node's two scores, their difference, and its declared role, so the gap is attributable to that node and to which probe path measured it

#### Scenario: An unmeasured node is distinguishable from a broken one
- **WHEN** a liveness-eligible node has produced no sample in the window
- **THEN** it is still listed, with a zero score and its reachability flag false, so coverage is visible rather than being mistaken for a fleet of well-behaved nodes

#### Scenario: An ineligible node is absent rather than diverging
- **WHEN** a node declares neither a mixnode nor an entry role, so no liveness test is ever assigned to it
- **THEN** it does not appear on the surface at all

#### Scenario: The divergence surface is unavailable in contract mode
- **WHEN** the liveness divergence surface is requested with `use_performance_contract_data` on
- **THEN** it answers 503 naming nym-api's own figure as missing

#### Scenario: The consumer surface is bounded
- **WHEN** reasoning about the blast radius of a stress or liveness score
- **THEN** the readers are the performance aggregation query, the performance provider, and rewarding, each specified by its own capability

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

### Requirement: Liveness is tested by two kinds of its own, and the mixnode probe is the stress probe at a low-volume profile

The subsystem SHALL support liveness testing alongside stress testing. A test kind is ONE probe against ONE role, and the kinds are `mixnode_liveness`, `gateway_liveness`, `mixnode_stress` and `gateway_stress`; "liveness" names the family of the first two and "stress" that of the last two, rather than kinds of their own. Every unit of work MUST be identified by exactly one kind, and the orchestrator MUST be the party that decides which kind a given assignment carries; an agent MUST support every kind. Where this specification says "a stress test" or "the stress profile" without naming a role, it describes `mixnode_stress`; `gateway_stress` is specified by requirements of its own.

For a node reporting the mixnode role, a liveness probe SHALL be the same two-hop self-loop probe as a stress test - route `[tested_node, this_agent]`, `AckPacket`-sized mix packets, the same connectivity and bloomfilter probe sequence, the same `reuse_header` behaviour - executed under its own low-volume profile (`liveness_packets`, `liveness_target_rate`, `liveness_waiting_duration`) rather than the stress profile. The reported sent count MUST be forced to the profile's expected packet count on success, exactly as for a stress test, so a node that applies back-pressure to a liveness probe is penalised rather than flattered.

A liveness probe MUST be PACED at its configured rate rather than dispatched as a burst, because a burst applies exactly the load the kind exists to avoid applying. Since the inter-batch interval is the batch size divided by the rate, a batch that is large relative to the packet count collapses the send window into a couple of dispatches seconds apart, which is what inheriting the stress batch size would do. The liveness batch size MUST therefore be DERIVED from the per-target packet count, as a fixed number of dispatches spread across the send window, and MUST NOT be inherited from the stress profile or configured on its own, so that retuning the provisional count or rate cannot silently reintroduce bursting. At the profile's own values the interval between dispatches MUST remain on a millisecond scale.

Because the probe traverses exactly one node besides the agent, a liveness score MUST depend only on that node and the agent's own link. No other node of the network may appear in the measured path.

#### Scenario: A mixnode liveness probe measures only the tested node
- **WHEN** a liveness assignment for a mixnode is executed
- **THEN** the packets traverse only the tested node and return to the agent, so no third node's behaviour can affect the score

#### Scenario: The liveness profile is used rather than the stress profile
- **WHEN** a liveness probe runs against a mixnode
- **THEN** it sends `liveness_packets` packets at `liveness_target_rate` and waits `liveness_waiting_duration` for stragglers, leaving the stress profile's values untouched

#### Scenario: Back-pressure on a liveness probe is penalised
- **WHEN** a node throttles the agent so that fewer than the expected packets are pushed, and the probe otherwise completes
- **THEN** the reported sent count is the expected count, lowering the node's delivery ratio

### Requirement: Gateway liveness is one indivisible test of two phases over a single client session

A gateway liveness assignment SHALL be a single, indivisible unit of work performed by ONE agent within ONE gateway client session, comprising two phases:

1. **Ingress** - the agent, acting as a gateway client, submits a `ForwardSphinx` request whose next hop is the agent's own mixnet address, and counts the packets that arrive at its mixnet listener. This exercises the client session, the bandwidth path, and the gateway's outbound forwarder (including its Noise handshake as initiator). The gateway performs NO sphinx processing on this path: the client supplies an explicit next hop and the gateway forwards the packet verbatim, so an ingress failure implicates the session or the forwarder and never the sphinx layer.
2. **Egress** - the agent, acting as a mixnode, sends packets to the gateway's mixnet listener as FINAL-hop packets addressed to its own client session, and counts the packets pushed back to it over that session. This exercises the gateway's mixnet ingress, its final-hop sphinx unwrapping, its destination resolution, and its delivery to a live client.

The client session MUST be established before either phase and held open through the drain window of both, because final-hop delivery requires a live session at the instant the packet arrives. The two phases MUST NOT be assignable, executable, or submittable separately.

A gateway liveness run MUST produce a measurement for each phase. The score denominator MUST be fixed by the test kind at two measurements, so a phase that produces no measurement scores zero rather than being excluded from the average. A phase-1 failure MUST NOT abort the run; only failure to establish the client session aborts it, in which case both measurements are zero. Neither phase relies on `forward_hop_processing_enabled`, which is derived from a node's mixnode mode and is disabled on a gateway-only node.

#### Scenario: Both phases run in one session by one agent
- **WHEN** a gateway liveness assignment is handed out
- **THEN** a single agent establishes one client session and performs both the ingress and egress phases within it, and no other agent is ever assigned either phase of that run

#### Scenario: A dead egress path is not hidden by a healthy ingress path
- **WHEN** the ingress phase returns every packet and the egress phase returns none
- **THEN** the run records one full and one zero measurement, and the reported score is their average over the kind's fixed two-measurement denominator

#### Scenario: An ingress failure still yields an egress measurement
- **WHEN** the gateway fails to forward the ingress phase's packets
- **THEN** the run continues into the egress phase and records the ingress measurement as zero, rather than aborting

#### Scenario: A session that cannot be established scores zero on both phases
- **WHEN** the agent cannot establish its client session with the gateway
- **THEN** the run aborts with the failure recorded and both measurements are zero

### Requirement: Gateway client sessions are established over plain ws at an announced ip address

The agent SHALL establish its gateway client session at `ws://<announced-ip>:<clients_ws_port>`, constructed from the address the orchestrator assigned and the gateway's announced client websocket port. It MUST ignore any announced hostname and any announced wss entry, and MUST NOT reuse a topology helper that prefers either.

This is required so that the session reaches the node itself rather than an operator-owned TLS terminator or reverse proxy, and so that the probe carries no DNS or certificate dependency. A Nym node binds NO TLS listener: its clients websocket is bound unconditionally in entry mode and the announced wss port is an announcement field only, so an announced wss entry always denotes externally terminated TLS and the plain ws port is the node's own listener. Authenticity is unaffected: the registration handshake authenticates the gateway's ed25519 identity, which the orchestrator holds from the mixnet contract, so no transport-level certificate is needed to know which gateway answered.

A gateway liveness run MUST use ONE announced address for both of its phases, so that a run exercises a single address family end to end, consistent with the per-address rotation. Testing a gateway's wss ingress path is explicitly NOT covered by this kind and is recorded as intended future work (a separate test kind), which means a gateway whose plain-ws path works while its wss path is broken WILL score well here.

#### Scenario: The session targets an ip, not a hostname
- **WHEN** a gateway announces both a hostname with a wss port and a plain client websocket port
- **THEN** the agent connects to `ws://<announced-ip>:<clients_ws_port>` and neither resolves the hostname nor negotiates TLS

#### Scenario: The gateway is still authenticated
- **WHEN** the session is established without TLS
- **THEN** the gateway's identity is verified through the registration handshake against the identity key recorded for that node

#### Scenario: Both phases use one address family
- **WHEN** the rotation selects a gateway's ipv6 address for a run
- **THEN** both the client session and the mixnet leg use that ipv6 address, and the sphinx return hop carries the agent's ipv6 address

### Requirement: A liveness assignment is a wave of targets probed concurrently

A liveness assignment SHALL carry a wave of targets that the agent probes CONCURRENTLY, and one wave MUST be one concurrent batch: the agent MUST NOT split a wave into sequentially-executed sub-waves. A stress assignment remains a single target.

Concurrency is required so that the assignment's lease is bounded by the WORST CASE OF ONE target rather than by the sum over the wave, which is what makes a full-population sweep feasible at liveness cadence and what makes a multi-target lease safe at all.

To execute a wave the agent MUST bind ONE shared ingress listener and MUST treat the union of every target's announced addresses, canonicalised, as its known-source set, so that any target's return connection is accepted from any address that target is known by. The Noise view the responder is given MUST be scoped to the single source of the connection being upgraded rather than spanning the wave: the responder consults it only as a membership gate, falling back to plain TCP on a miss, and authenticates using the agent's own key rather than the initiator's, so a wave-spanning view would be the known-source set held a second time. The initiator side is where a target's noise key is actually required, and there each target's egress connection is established against its own. Returned packets MUST be attributed to a target by the source address of the connection they arrive on, which is sound because node ip addresses are unique across the node population (unlike agent addresses, which may share an ip and be disambiguated only by port). The union is collision-free for the same reason.

The send rate MUST be configured PER TARGET and MUST NOT depend on the wave width, so that a node is probed at the same rate whether its wave held three targets or a hundred and its delivery ratio is comparable across waves. A rate derived by dividing an aggregate budget across the received wave MUST NOT be used, because it would probe a node in a narrow wave far harder than the same node in a full one, and liveness measures delivery rather than throughput.

It follows that the agent's aggregate egress is the per-target rate times the wave width, and so is bounded by the orchestrator's wave size rather than by any agent-side knob. The per-target rate MUST stay far enough below the stress profile's that no individual target is placed under load, but a full wave's aggregate rate is NOT required to stay within one stress run's. A liveness probe sends orders of magnitude fewer packets per target than a stress test and finishes in about a second, so a full wave is a FRACTION of a stress run's volume even while briefly exceeding its instantaneous rate; volume is what the cost bound is expressed in, because the wave width the rate is multiplied by is the orchestrator's knob rather than the agent's.

Every result MUST be submitted as soon as its own target completes, rather than at the end of the wave, so that each target's in-flight lock is released independently and an agent that dies mid-wave loses only the targets it had not yet reported.

#### Scenario: A wave's duration is bounded by its slowest target, not their sum
- **WHEN** a wave contains several unresponsive targets
- **THEN** they time out concurrently, so the wave completes within roughly one target's worst case rather than the sum of them

#### Scenario: Returned packets are attributed to the right target
- **WHEN** several targets in one wave return packets to the shared listener at the same time
- **THEN** each packet is attributed to the target whose address the connection originated from

#### Scenario: A node is probed at the same rate in a narrow wave as in a full one
- **WHEN** one wave carries three targets and another carries a hundred
- **THEN** every target in both is probed at the configured per-target rate, so the two waves' delivery ratios are directly comparable

#### Scenario: A crashed agent only holds its unreported targets
- **WHEN** an agent completes part of a wave and then dies
- **THEN** the completed targets have already been submitted and unlocked, and only the unreported ones wait for the lease to expire

### Requirement: The agent's gateway client identity is derived, announced on-chain, and verified by the gateway

The agent SHALL obtain the ed25519 client identity it needs for a gateway client session WITHOUT any additional on-disk key material, by deriving it deterministically from its existing x25519 noise private key using a labelled key-derivation function whose output is used directly as the ed25519 seed. The derivation MUST carry a domain-separation label so that it can never collide with any other value derived from the same secret. Seeding a general-purpose random number generator with the raw private key bytes MUST NOT be used, because it provides no such separation.

The identity MUST be STABLE rather than freshly generated per test, because it is announced before it is used: the agent SHALL include its base58 ed25519 identity public key in its announcement to the orchestrator, and the orchestrator SHALL record it on-chain with the agent's authorisation. A gateway SHALL grant the ephemeral unmetered monitor session ONLY to a client whose registration handshake authenticates an identity present in the on-chain authorised-agent set, and MUST NOT grant it on the basis of the connection's source IP.

Keying this gate on the identity rather than the source IP is required, not preferred. The registration handshake already possession-authenticates the client's ed25519 key before any session exists, so the check costs no new protocol; the exemption it guards grants unmetered mixnet transit that the routing filter does not confine to monitor destinations; and agents share source IPs through distinct host ports while address pools recycle them, so an IP-keyed exemption can be inherited by an unrelated workload. The Noise-authenticated static key that the separately-identified follow-up applies to the mixnet gates CANNOT serve here, because the client websocket port performs no Noise handshake.

The agent's client identity is permanently recognisable to a gateway. This is accepted: the agent's addresses are published on-chain, so liveness traffic is not covert regardless of the identity's lifetime. Rotating the noise key rotates the derived identity and therefore requires re-announcement.

#### Scenario: No new key file is required
- **WHEN** an agent performs a gateway liveness test
- **THEN** it uses an identity derived from its noise key, and no additional key is generated on disk or provisioned by an operator

#### Scenario: A derived identity is stable across runs
- **WHEN** the same agent tests the same gateway on two occasions
- **THEN** the same client identity is presented both times, so an on-chain announcement remains valid and at most one stored entry could ever exist for that pair

#### Scenario: The session exemption follows the identity, not the address
- **WHEN** an authorised agent opens a client session from an egress address that is not among its authorised mixnet addresses, presenting its announced identity
- **THEN** the gateway grants the ephemeral unmetered session, because the gate is the verified identity

#### Scenario: An unannounced identity is metered like any client
- **WHEN** a client presents an ed25519 identity that is not in the gateway's authorised-monitor identity set
- **THEN** the session is metered and requires credentials as normal, whatever its source IP

#### Scenario: A gateway that has not ingested the identity scores the run zero
- **WHEN** an agent tests a gateway that has not yet ingested its announced identity
- **THEN** the session cannot be established without credentials and both phases score zero, which is the same outcome as a missed authorisation event

### Requirement: nym-api ingests liveness batches on their own endpoint with their own replay state

nym-api SHALL accept liveness result batches on an endpoint distinct from the stress-testing batch endpoint, applying the same ordered validation (staleness window, contract membership of the signer, strict per-signer timestamp monotonicity, ed25519 signature over the JSON body) and the same `SignedMessage` envelope shape.

The per-signer high-water mark used for the monotonicity check MUST be held SEPARATELY per endpoint. It MUST NOT be shared with the stress-testing endpoint, because a single orchestrator identity submits both streams and two interleaved streams validated against one high-water mark would reject each other indefinitely.

Like stress-test ingest, liveness ingest MUST accept results for gateway-capable nodes as well as mixnodes. Each result MUST carry a SINGLE averaged score and no per-interface breakdown, so the submitted shape is identical for a mixnode and a gateway; the breakdown stays on the orchestrator, per "The per-node result captures counts, handshake and latency statistics, and an optional error" below, which already fixes downstream consumers as receiving only the averaged score.

Rows MUST deduplicate at the database on `(node_id, test_timestamp, submitter_pubkey)`, the measurement's own identity, so that at-least-once resends are idempotent. The submitting orchestrator's testrun id MUST NOT be part of that key: it is an orchestrator-local autoincrement counter, so wiping that database restarts it at 1 and every resubmitted id then collides with a stored row and is dropped silently behind a `200` until the counter climbs back past its previous high-water mark. This is not hypothetical - it is the defect that migration `20260806120000_stress_testing_result_identity` exists to fix on the stress table, and the liveness table MUST NOT reintroduce it. The testrun id MUST still be stored, so a row remains traceable to the submitter's own read surface.

#### Scenario: Interleaved streams do not reject each other
- **WHEN** one orchestrator submits a stress batch and then a liveness batch whose timestamp is lower than the stress batch's
- **THEN** both are accepted, because each endpoint tracks that signer's high-water mark independently

#### Scenario: Gateway liveness results are accepted
- **WHEN** a liveness batch contains a result for a gateway-only node
- **THEN** it is validated and stored, rather than being dropped for its role

#### Scenario: A resent liveness result does not duplicate rows
- **WHEN** the same `(node_id, test_timestamp, submitter_pubkey)` measurement arrives twice
- **THEN** the second insert is ignored

#### Scenario: A wiped orchestrator database does not collide with stored rows
- **WHEN** an orchestrator loses its local database, restarts its testrun counter at 1, and submits fresh measurements under ids it has used before
- **THEN** they are stored, because the row identity is the measurement rather than that counter

### Requirement: Each test kind defines which nodes it assigns and how their results are typed

Each test kind SHALL declare the role a node must report to be eligible for it. `mixnode_stress` and `mixnode_liveness` MUST assign only nodes reporting the mixnode role, and `gateway_liveness` and `gateway_stress` MUST assign only nodes reporting the entry-gateway role. A dual-role node, reporting both, is therefore eligible for all four kinds, each with its own staleness; its liveness score MUST be the average over the runs of both liveness kinds, and its stress score the average over the runs of both stress kinds.

A node with no description, because it has never been completely described or is no longer bonded, MUST be ineligible for every kind, as MUST a described node that reports no roles.

#### Scenario: A gateway-only node is assignable for the gateway kinds only
- **WHEN** the orchestrator selects work for a gateway-only node
- **THEN** it may assign `gateway_liveness` and `gateway_stress` and never `mixnode_liveness` or `mixnode_stress`

#### Scenario: A dual-role node is measured in both roles
- **WHEN** a dual-role node is due for liveness
- **THEN** it is assigned both `mixnode_liveness` and `gateway_liveness`, and its score averages the runs of both

#### Scenario: An undescribed node is never assigned
- **WHEN** a node has never answered its self-description completely
- **THEN** no test of any kind is assigned to it

#### Scenario: An unbonded node is no longer assigned
- **WHEN** a node disappears from the mixnet contract's bonds
- **THEN** its description is deleted at the next successful refresh and no test of any kind is assigned to it

### Requirement: Orchestrator state is a per-kind SQLite schema and the agent registry is in-memory only

The orchestrator SHALL persist state in a SQLite database of: `nym_node_bond`, the bonded-node registry (node id, identity key, and when the node was last seen bonded); `nym_node_description`, each node's latest complete self-description (mix port, announced address set, noise key, sphinx key and key-rotation id, the mixnode and entry-gateway role flags as the node reports them, plain client websocket port, and whether the gateway enforces zk-nyms), at most one per bonded node; a work-state table keyed `(node_id, test_kind)` holding that kind's last-tested timestamp and address rotation pointer; one results table PER KIND (`mixnode_liveness_testrun`, `gateway_liveness_testrun`, `mixnode_stress_testrun`, `gateway_stress_testrun`), each row recording the node, the address that was tested, the run's timing and error, and one column group per interface that kind exercises; a submission-watermark table with one row per kind; and `testrun_in_progress` (the in-flight dispatch lock set, keyed by `node_id` alone so that only one test of any kind runs against a node at a time, and carrying a materialised `expires_at` plus the kind it was dispatched for). It SHALL also hold `five_hop_mixnet_run`, one row per route run handed out, with its start, its expiry and when its sessions were submitted; and `five_hop_mixnet_session`, one row per session of a submitted run that produced a batch, with the gateway, the mixnet epoch its batch names, whether the discard rule keeps it, and the batch itself as it was received; `network-monitor-five-hop-liveness` specifies them.

The set of kinds MUST be listed once, in a `test_kind` table keyed by the kind's name that every kind column references, so that adding a kind inserts a row rather than rebuilding each table naming one, SQLite being unable to alter a `CHECK` constraint. `gateway_stress` SHALL be added that way, by a migration that inserts its row and creates its results table and touches no other table.

Every column of a description MUST be non-null except the client websocket port, which MUST be null exactly when the node does not report the entry-gateway role, and the zk-nym enforcement flag, which MUST be null for a node that does not report that role and stays null on a description written before the column existed, until the next complete reading replaces it. The roles MUST be stored as the two flags the node reports rather than folded into a combined classification, since every reader asks about one role at a time. A node therefore has either a complete description or none, so no consumer has to reason about a partially described node, and eligibility for every kind requires one. Results and work state MUST reference the bond rather than the description, so deleting a description loses neither.

Each kind's results table MUST carry the same column group for every interface it exercises: one `mix_forwarding` group for the two mixnode kinds, and a `client_ingest` and a `client_delivery` group for the two gateway kinds. A result MUST be stored only under the kind recorded on its in-flight row, and a result shaped for any other kind MUST be rejected; because a result carries exactly one measurement per interface its kind exercises, every column group is written from the submission and none can be missing or extra. A testrun id is unique only within its kind, so the operator read surface MUST address a completed run by its kind as well as its id.

Because each liveness role is a kind of its own, a dual-role node has separate work state for `mixnode_liveness` and `gateway_liveness`, and one kind's run never advances the timestamp that gates the other's eligibility. The dispatched kind MUST be recorded on the in-flight row, because the submission reports only the node and the address, so the orchestrator would otherwise depend on the agent echoing back a value the orchestrator itself chose in order to know which table the result belongs in.

The per-kind last-tested timestamp MUST be stored directly rather than read through a join onto the last testrun row, so that evicting an old result does not make a node read as never-tested and jump the assignment queue.

The agent registry MUST NOT be persisted; it lives only in the in-memory `KnownAgents` cache and is rebuilt from the contract on each startup, which means agents' announced flags reset across a restart and each agent re-announces (and is re-authorised on-chain) on its next run.

Rehydrating that cache from the contract requires recovering which pair of on-chain entries belongs to one agent. The contract stores one entry per socket address and carries no field linking an agent's two addresses, so the orchestrator MUST group the entries by their x25519 noise key, which is unique per agent (see the network-monitors-contract capability, which does NOT enforce that uniqueness). Entries that do not form exactly one ipv4/ipv6 pair MUST be dropped from the cache rather than guessed at - they are either authorisations predating the paired announcement or leftovers from an agent that has since changed an address - which is safe precisely because the cache only exists to skip redundant contract transactions, and an agent always announces before requesting work. The identity key is subject to the same rule: a pair whose two entries do not both carry the SAME identity MUST be dropped, an absent one being an authorisation predating the field and a disagreeing one being a half-written pair. Dropping rather than tolerating is what keeps every cached entry complete, so no consumer has to reason about a rehydrated agent whose identity is unknown, and it costs only the one redundant authorisation transaction the drop rule already accepts.

#### Scenario: Each kind keeps its own staleness and rotation position
- **WHEN** a node has been tested by several kinds
- **THEN** the work-state table holds one row per kind, each with its own last-tested timestamp and rotation pointer

#### Scenario: A dual-role node is not starved of either liveness probe
- **WHEN** a dual-role node has just been tested by `mixnode_liveness`
- **THEN** its `gateway_liveness` eligibility is unaffected, because that kind has its own last-tested timestamp

#### Scenario: Evicting an old result does not reset staleness
- **WHEN** a node's last completed testrun is deleted by result eviction
- **THEN** the node's per-kind last-tested timestamp is unchanged, so it does not read as never-tested

#### Scenario: A gateway description always carries its client port
- **WHEN** a gateway-capable node's description is stored
- **THEN** it carries the plain client websocket port, and a gateway-capable description without one cannot be written

#### Scenario: An unread enforcement flag is not read as "does not enforce"
- **WHEN** a gateway's description was written before the zk-nym enforcement column existed
- **THEN** the column is null until the next complete reading of that gateway replaces the description

#### Scenario: A result of the wrong kind is rejected
- **WHEN** a node dispatched for `mixnode_liveness` submits a result shaped for `gateway_liveness`
- **THEN** the submission is rejected and nothing is stored

#### Scenario: An agent's two on-chain entries are re-paired after a restart
- **WHEN** the orchestrator restarts and reads its agents from the contract
- **THEN** the ipv4 and ipv6 entries sharing one noise key are rehydrated as a single announced agent

#### Scenario: An unpairable on-chain entry is dropped rather than guessed
- **WHEN** an agent has an on-chain entry with no counterpart of the other family under the same noise key
- **THEN** it is left out of the rehydrated cache and re-created by that agent's next announcement, at the cost of one redundant authorisation transaction

#### Scenario: An on-chain pair without one identity is dropped rather than half-restored
- **WHEN** an agent's on-chain entries were written before the identity field existed, or carry identities that differ from one another
- **THEN** the pair is left out of the rehydrated cache and re-created, complete with its identity, by that agent's next announcement, with no revocation of the old entries because the authorisation save overwrites them in place

#### Scenario: Node registry and results survive a restart
- **WHEN** the orchestrator restarts
- **THEN** its node bonds and descriptions, per-kind work state, per-kind completed testruns, and per-kind submission watermarks are loaded from SQLite

#### Scenario: The agent set is rebuilt from the contract, not from disk
- **WHEN** the orchestrator restarts
- **THEN** its agent registry is rehydrated from the network-monitors contract rather than read from local storage

#### Scenario: The two gateway kinds' results are stored apart
- **WHEN** a gateway has completed runs of both `gateway_liveness` and `gateway_stress`
- **THEN** each kind's runs are read from that kind's own table, and a gateway stress result submitted for a node dispatched for `gateway_liveness` is rejected although the two share a shape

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

### Requirement: Scheduling telemetry is published per kind from the scheduler's own predicate

The orchestrator SHALL publish, per test kind, the number of nodes due and not in flight, the number in flight, the number in flight whose lease has already expired, how long the longest-running dispatch has been outstanding, how overdue the oldest due node is, the number of nodes it has never tested, and the number of nodes that kind can test. The due count SHALL be produced by the same eligibility predicate the assignment path uses, counted rather than limited, so it cannot report a population the assignment would not have drawn from. A kind holding nothing in flight SHALL report an outstanding age of zero, so that an idle kind is not confused with one holding a very old dispatch.

The overdue figure SHALL be taken over nodes the kind has measured at least once, and nodes it has never measured SHALL be reported only as a count. A node with no result has no due time to be overdue against, and the assignment order places never-tested nodes ahead of every measured one, so folding them in would let a single newly bonded node own the head indefinitely and leave the overdue figure undefined for as long as the network keeps gaining nodes. Kept apart, the overdue figure answers whether the cadence is slipping and the count answers whether new nodes are being picked up, which are different failures with different responses.

#### Scenario: The due count agrees with what an assignment would draw
- **WHEN** telemetry reports a due count for a kind and an agent then requests work for that kind
- **THEN** the nodes the assignment locks are drawn from the same set the count was taken over, because both apply one predicate

#### Scenario: Expired leases are distinguishable from live ones
- **WHEN** in-flight rows exist whose `expires_at` has passed but which the eviction sweep has not yet reaped
- **THEN** they are counted both as in flight and as expired, so a consumer can tell a fleet busy with live work from one holding locks for abandoned runs

#### Scenario: A saturated kind does not read as an idle one
- **WHEN** every node due for a kind is currently locked in flight, so the kind has nothing assignable
- **THEN** its due count is zero while its in-flight count is positive, which together report saturation rather than idleness

#### Scenario: A wave running long is visible before its lease expires
- **WHEN** a dispatch has been outstanding for most of its lease but has not yet passed its deadline
- **THEN** the oldest outstanding age for its kind reflects it while its expired count stays zero, so narrowing headroom against the lease is observable without waiting for the dispatch to expire

#### Scenario: A newly bonded node does not make the overdue figure meaningless
- **WHEN** a node is described for the first time and a kind has never tested it, while every node that kind has measured is comfortably within its cadence
- **THEN** the overdue figure stays low and the never-tested count rises by one, rather than the new node becoming the head and leaving the overdue figure undefined

#### Scenario: New nodes going unpicked is visible on its own
- **WHEN** nodes have been described but a kind has not tested any of them for an extended period
- **THEN** its never-tested count stays elevated, which is a distinct failure from the cadence slipping on nodes already being measured

### Requirement: Utilisation is published as accumulated pending time rather than a computed ratio

For each kind the orchestrator SHALL maintain a monotonic counter of elapsed time during which that kind had work pending or in flight, advancing it by measured elapsed time on each telemetry tick. It SHALL NOT publish a pre-averaged utilisation ratio.

#### Scenario: The counter advances only while work exists

- **WHEN** a kind has neither due nor in-flight work across several telemetry ticks
- **THEN** its pending-time counter does not advance over those ticks, so the idle interval is recoverable as a rate over any window

#### Scenario: Utilisation survives a restart

- **WHEN** the orchestrator restarts and the counter resets to zero
- **THEN** a rate taken over the counter still reports utilisation correctly across the restart, because a counter reset is handled by the query rather than reported as an idle fleet

### Requirement: The orchestrator publishes the required assignment rate rather than the configuration behind it

The orchestrator SHALL publish, per kind, the assignment rate required to hold that kind's cadence, computed as its testable population over its configured staleness interval over its configured wave size cap. The wave size used SHALL be the configured cap rather than an observed average, because an observed average falls below the cap exactly when a kind's queue has drained and capacity is most plentiful, which would overstate the requirement precisely when there is most slack.

The orchestrator SHALL NOT publish configuration values as telemetry in their own right. A value that a consumer can read from configuration or environment is not an observation, and republishing it makes the process restate its own input.

#### Scenario: A required rate is available without a consumer knowing the configuration

- **WHEN** a consumer computes how far the fleet is from meeting a kind's requirement
- **THEN** it divides the published required rate by the observed work-request rate, carrying no cadence or wave size of its own

#### Scenario: A cadence change is reflected without consumer changes

- **WHEN** a kind's staleness interval is reconfigured and the orchestrator restarts
- **THEN** the published required rate reflects the new interval, and consumers dividing by it follow without being edited

### Requirement: The capacity denominator counts testable nodes, with exclusions published separately

The per-kind population SHALL count only nodes the scheduler can assign, meaning bonded, described and carrying that kind's role. The orchestrator SHALL separately publish the number of bonded nodes with no usable description, so nodes that are absent from every population remain visible.

#### Scenario: An undescribed bonded node is excluded and counted

- **WHEN** a node is bonded but has never answered a refresh with a usable description
- **THEN** it is absent from every kind's population and is counted among the excluded nodes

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

### Requirement: A stalled telemetry task is distinguishable from an idle fleet

The orchestrator SHALL publish a monotonic count of completed telemetry ticks.

#### Scenario: A stopped task is detectable

- **WHEN** the telemetry task stops running while the orchestrator continues to serve
- **THEN** the tick count stops advancing, distinguishing a stalled task from a fleet that genuinely has no pending work, which would otherwise look identical

### Requirement: Per-kind telemetry is carried as a label rather than as one metric name per kind

Series that differ only by the test kind, the node role, or the outcome of one operation SHALL be published as a single metric family carrying that dimension as a label. A series that totals an operation SHALL remain distinct from the family that breaks that operation down by outcome, so that a breakdown is never aggregated together with its own total.

#### Scenario: One family covers every kind

- **WHEN** a consumer queries assignments, in-flight counts, expired leases or wave sizes
- **THEN** each is one metric family whose series are distinguished by a kind label, and an aggregate across kinds requires no enumeration of metric names

#### Scenario: A new kind needs no new metric name

- **WHEN** a further test kind is introduced
- **THEN** it appears as an additional label value on the existing families, without a new metric name and without changes to consumers that aggregate across the label

#### Scenario: Run duration is readable per kind

- **WHEN** test-run durations are queried for a single kind
- **THEN** that kind's distribution is recoverable from the shared duration family, whose buckets span both the liveness lease and the longer stress lease, rather than being merged with every other kind's durations

### Requirement: nym-api keeps a window of the performance contract's per-epoch medians

A nym-api with `[rewarding].enabled` SHALL keep a local window of the performance contract: for each epoch from `R - MAX_FALLBACK_LOOKBACK_EPOCHS` (24) to R, and for the current mixnet epoch X, every node's per-kind medians as `EpochPerformancePaged` returns them, together with the weights in force at X (`WeightsAt { epoch_id: X }`). R SHALL be the newest held epoch not after X in which any node has a bundle. The window MUST NOT keep the pages' scores, which are under each epoch's own weights rather than X's, and MUST hold an epoch read with no nodes as absent, so that it never counts as R.

At startup the window MUST read `LastSubmittedMeasurement` and the weights at X, and, when the contract has received a submission, page the newest submission's epoch, even when X is lower because the mixnet contract cache is behind, and each earlier epoch until one at or below X holds nodes, which is R, then every epoch down to `R - 24`. Submissions go only to the current epoch, so no bundle lies above the newest submission's epoch and no epoch above it is paged. That epoch is paged even above X because X can later reach it without a new submission to trigger a re-page. No epoch below `R - 24` is ever needed, however long an outage lasted, because the contract anchors its fallback at R. When none of the 25 epochs from where the walk starts holds nodes, the load MUST fail rather than walk on toward epoch 0. When the contract has never received a submission, the window holds nothing. Every `contract_polling_interval` (default 150 seconds) the window MUST read `LastSubmittedMeasurement` and the current epoch. When the current epoch has moved on, it MUST read the weights at the new X. When the last submission differs from the one last seen, it MUST re-page every epoch from the recorded submission's epoch to the new one's: only the current epoch takes submissions, but it can move on between two polls, so each epoch that was current at some point in between may have received one. A window that has seen no submission yet MUST be loaded afresh instead. It MUST then drop every epoch below `R - 24`. A poll MUST read everything it needs before changing the window, so that a failed poll leaves it as it was. The current epoch the window holds MUST never move backwards: a poll naming an older epoch keeps the one held, so that a caller with a stale view cannot move the figures, and with them the rewards being computed, to the previous epoch. The last submission the window records MUST be the one read before the pages it triggered, so that a submission landing while they are read shows up as a change at the next poll rather than being masked.

The window is exact against the contract because only the current epoch is writable: every epoch below X is frozen once paged, and the epoch operations run one more poll once X is sealed. Its pages therefore need not be pinned to one height: a node written between two pages of X is picked up when the next poll sees the last submission change.

#### Scenario: A start after an outage loads only what the rule can reach
- **WHEN** nym-api starts while the newest submission is for epoch 100, every epoch from 60 to 100 holds bundles, and the current epoch is 130
- **THEN** the window holds epochs 76 to 100 and the weights at 130, pages no epoch above 100, and holds epoch 130 as absent

#### Scenario: A newest submission whose epoch holds nothing
- **WHEN** the newest submission's epoch holds no bundle, because every node of its batch was skipped as not bonded, and the newest epoch holding bundles is two below it
- **THEN** the load walks down to that epoch as R and holds the 24 epochs below it as well

#### Scenario: A start while the mixnet contract cache is an epoch behind
- **WHEN** nym-api starts while the newest submission is for epoch 100, which holds bundles, and its mixnet contract cache still names epoch 99
- **THEN** the window pages epoch 100 too, and once the cache names 100 it resolves every node from epoch 100's bundles without waiting for another submission

#### Scenario: A load finding nothing near the newest submission fails
- **WHEN** the contract has received a submission but none of the 25 epochs from where the walk starts holds a bundle
- **THEN** the load fails after paging those 25 epochs, and pages nothing below them

#### Scenario: A new submission is picked up at the next poll
- **WHEN** a poll finds that the last submission has changed and names the current epoch X
- **THEN** X is re-paged, and it becomes R with every epoch below `X - 24` dropped

#### Scenario: A new epoch keeps the window while R stays
- **WHEN** the current epoch advances from X to X + 1 while nothing has yet been submitted for X + 1
- **THEN** the weights at X + 1 are read, no epoch is paged, X + 1 is held as absent, and no epoch from `X - 24` to X is dropped

#### Scenario: A stale caller does not move the window back
- **WHEN** the window holds X and a poll names X - 1
- **THEN** the window keeps X and its weights, and reads nothing but the last submission

#### Scenario: A late chunk is not lost to the next epoch's first
- **WHEN** between two polls a chunk lands for X, the epoch moves on to X + 1, and a chunk lands for X + 1
- **THEN** the next poll re-pages both X and X + 1, and the window holds both chunks

### Requirement: nym-api resolves a node's contract figure with the contract's own resolution rule

The resolution of a node's source bundle for an epoch X that `performance-contract` specifies for `RewardingInputs` SHALL be one function in `nym-performance-contract-common`, called by the contract over its storage and by nym-api over its window, so that the two cannot drift. The function MUST read its inputs through lookups it calls only when the rule needs them, in the contract's order (the bundle at X, then R, then the node's newest-bundle hint, then the walk), so that a hit at X still costs the contract one read. The hint MUST NOT change the result, and nym-api, which holds no pointer, passes none.

nym-api SHALL score the resolved source's medians with `Weights::score` under the window's weights at X, the score being absent when either is. A node's contract figure at X is its source epoch, the source's medians and that score, or nothing when the node has no source.

#### Scenario: nym-api's figure equals the contract's RewardingInputs
- **WHEN** the window holds the bundles and weights the contract holds, for a node with a bundle at X, a node falling back to an earlier bundle, a node whose newest bundle lies below `R - 24`, and a node whose source cannot be scored
- **THEN** in each case nym-api's figure at X has the source epoch, medians and score that `RewardingInputs { epoch_id: X, node_id }` returns

#### Scenario: The pointer hint never changes the source
- **WHEN** the rule runs over any layout of a node's bundles, once with the pointer the contract would hold for it and once without
- **THEN** both runs resolve the same source

### Requirement: In contract mode rewarding pays the contract's figure for the sealed epoch

With the switch on, the epoch operations SHALL compute the rewards for epoch X only after X's transition has begun, whether this run sent `BeginEpochTransition` or found it begun by this nym-api after a restart, and MUST first bring X up to date in the window with one more poll, X being frozen from then on. That poll reads the contract's last submission and, only when it differs from the one the window recorded, re-pages every epoch from the recorded submission's epoch to X, normally X alone, so in the usual case, where nothing has landed since the epoch's first minutes, it costs one query. Each node of the rewarded set MUST be paid its contract figure's score at X as its rewarding `Performance`, directly: never as a routing component and never multiplied by nym-api's config score, which the contract's score already includes through its config median. A node without a score at X, whether it has no source or its source cannot be scored, MUST be paid zero. A failed read of the contract MUST fail the epoch operation, which is retried, and MUST NOT pay any node zero in place of its figure.

With the switch off, the rewards are computed from nym-api's annotations at the same point, after the transition has begun.

#### Scenario: Rewards follow the sealed epoch
- **WHEN** the orchestrator's last chunk for X landed after the window's latest poll and X's transition then begins
- **THEN** the poll before the rewards finds the last submission changed and re-pages X, and every node of that chunk is paid from it

#### Scenario: An unchanged epoch is not re-read
- **WHEN** X's transition begins and the contract's last submission is the one the window recorded at its last poll
- **THEN** the poll before the rewards makes no query beyond that one read, and the rewards are computed from the window as it stands

#### Scenario: The contract score is paid as it is
- **WHEN** a rewarded node's contract score at X is 0.8 and nym-api's own config score for it is 0.5
- **THEN** it is paid a performance of 0.8

#### Scenario: A node without a score is paid zero
- **WHEN** a rewarded node has no source at X, or a source the contract cannot score
- **THEN** it is paid a performance of zero

#### Scenario: A failed read pays no one
- **WHEN** the poll bringing X up to date fails after the transition has begun
- **THEN** no `RewardNode` is sent, the epoch operation fails and is retried, and the epoch stays marked as being advanced by this nym-api

#### Scenario: Legacy mode reads annotations after the transition
- **WHEN** the switch is off and an epoch's operations run
- **THEN** the rewards are computed from the annotations after `BeginEpochTransition` has been sent

### Requirement: In contract mode the active set is selected by the contract's figure, and by stake alone when nothing was submitted at the epoch

With the switch on, the rewarded set that follows epoch X SHALL be selected with each candidate weighted by `saturation x performance^20`, where performance is the candidate's contract figure's score at X from the window as brought up to date for rewarding. Candidates are chosen as in legacy mode: bonded, described by nym-api, and declaring at least one role they can be assigned. A candidate without a score MUST be skipped. When nothing was submitted at X, that is R < X, every candidate with a score above 0 MUST be given a performance of 1, so that selection among them is by stake alone, and one warning MUST be logged. A candidate whose score is 0 MUST keep it: a node last measured completely dead stays out of the stake-weighted draw and remains available only to the sampler's uniform filler, as in normal operation.

A test kind the orchestrator omits is not that fault, because R keeps advancing on the other kinds. A node measured by that kind alone keeps its last figure for 24 epochs and is then skipped, leaving the draw entirely: the sampler's uniform filler draws only from candidates that remain, so a role whose candidates are all skipped is left underfilled or empty.

#### Scenario: Candidates are weighted by their contract figure
- **WHEN** two candidates of equal saturation have contract scores of 0.9 and 0.5 at X
- **THEN** they are weighted `saturation x 0.9^20` and `saturation x 0.5^20`

#### Scenario: Selection falls back to stake when nothing was submitted
- **WHEN** no bundle exists at X and the candidates' scores come from bundles at R, one of them 0
- **THEN** every candidate with a score above 0 is weighted by its saturation alone, the candidate scoring 0 keeps weight 0, and a warning is logged

#### Scenario: A candidate without a score is skipped
- **WHEN** a candidate has no score at X, with or without a bundle at X for other nodes
- **THEN** it is not among the weighted candidates

### Requirement: nym-api serves a temporary contract-divergence route while it holds both figures

On the nym-api holding the window, the one with `[rewarding].enabled`, with the switch off, nym-api SHALL serve `GET /v3/unstable/nym-nodes/contract-divergence`, comparing, for every bonded node, N, the `performance_score` of nym-api's annotation, with C, the node's contract figure at the current epoch X. Each node MUST land in exactly one category, the first that matches: `missing` (N > 0 and C has no source), `contract_only` (no annotation and C has a score), `unscoreable` (C has a source but no score), `fallback` (C's source epoch is below X), `divergent` (|N - C| at least the threshold), and `agree`. A node that has no annotation or N = 0, and no source in C, MUST NOT be listed or counted. The threshold SHALL be a fixed 0.2, not a request parameter. `fallback` precedes `divergent` so that a stale contract figure is never reported as a measurement disagreement.

The response MUST carry X, the threshold, `refreshed_at` (the oldest of the annotation cache, the describe cache and the window), and for each category a count in total and per declared role (mixnode, entry and exit, from nym-api's describe cache), a node counting under every role it declares and a node nym-api has not described counting in the total only. It MUST carry one row per node in every category except `agree`, holding: the category; nym-api's N, routing score and config score when the node has an annotation; C's source epoch, score, and liveness, stress and config medians when C has a source; the node's role in the current rewarded set, if it has one; and, on `missing` rows only, the node's version and declared roles.

The route MUST stay mounted in every mode. On a nym-api holding no window, with the switch on, or before the window has loaded, it MUST answer 503 with a message naming what is missing: the contract side (this nym-api does not reward, so it holds no window), nym-api's own figure (which contract mode does not compute), or the window. It is TEMPORARY: it exists for the shadow period before the switch is turned on, it is served under the unstable route tree, and it is to be deleted afterwards, so nothing durable may be built on it.

#### Scenario: A node the contract has nothing for is missing
- **WHEN** a node's N is 0.9 and C has no source
- **THEN** it is `missing`, and its row carries nym-api's figures, its version and its declared roles

#### Scenario: A node only the contract scores is contract-only
- **WHEN** a node has no annotation and C has a score of 0.7
- **THEN** it is `contract_only`, and its row carries the contract's side only

#### Scenario: A source the contract cannot score is unscoreable
- **WHEN** C has a source without a score, whatever N is
- **THEN** the node is `unscoreable`

#### Scenario: A stale contract figure is fallback, not divergent
- **WHEN** a node's N is 0.9 and C is 0.2 from a source epoch below X
- **THEN** it is `fallback`, and its row carries both figures

#### Scenario: A measured disagreement is divergent
- **WHEN** a node in the current rewarded set has N 0.9 and C 0.6 from a bundle at X
- **THEN** it is `divergent`, and its row carries both sides and its rewarded-set role

#### Scenario: Both sides scoring zero agree
- **WHEN** a node's N is 0 and C is 0 from a bundle at X
- **THEN** it is `agree`, counted, and has no row

#### Scenario: A node neither side has anything for is not listed
- **WHEN** a bonded node has no annotation and C has no source
- **THEN** it is neither counted nor listed

#### Scenario: Counts are per declared role
- **WHEN** a node declaring both the mixnode and the entry role is `divergent`, and a node nym-api has not described is `contract_only`
- **THEN** the `divergent` count includes it under both mixnode and entry, and the `contract_only` count includes the undescribed node in its total and under no role

#### Scenario: A difference below the threshold agrees
- **WHEN** a node's N is 0.9 and C is 0.75 from a bundle at X
- **THEN** it is `agree`, the difference being below 0.2

#### Scenario: The route names the side it lacks
- **WHEN** the route is called on a nym-api that does not reward, with the switch on, or before the window has loaded
- **THEN** it answers 503 with a message naming respectively the contract side, nym-api's own figure, or the window

### Requirement: Every nym-api reads the performance contract, and only the rewarding one holds the window

Every nym-api SHALL read the performance contract, producing attested performance snapshots as `performance-attestation-provider` specifies, whatever its configuration. No setting SHALL decide whether nym-api reads the contract, and it MUST NOT be inferred from the network details carrying the address: the address is assumed present, and network details that do not carry it MUST fail startup. The window of the contract's per-epoch medians ("nym-api keeps a window of the performance contract's per-epoch medians") SHALL be held exactly when `[rewarding].enabled` is set, the only nym-api on which its readers exist: contract-mode rewarding and active-set selection and, with the switch off, the `contract-divergence` route. `[performance_provider].use_performance_contract_data`, the switch, defaulting to `false`, SHALL decide whether nym-api uses its own figure or the contract's: with it on, rewarding and active-set selection use the contract's figure on the nym-api that rewards, every nym-api publishes the contract's verified routing figure, and nym-api computes no figure of its own, as the consumer-surface requirement specifies. The switch MUST NOT require any other setting. Enabled `[performance_provider.scoring.*]` properties MUST NOT be rejected alongside the switch: they have no effect in contract mode, as the consumer-surface requirement specifies.

Startup MUST depend on the mode on the nym-api holding the window. With the switch off, the window is loaded best effort: a failure to load it is logged, the window keeps retrying at its polling interval, and nothing else waits for it. With the switch on, the window MUST be loaded at startup, before the epoch operations start, and startup MUST fail when it cannot be, or when the contract has never received a submission. Contract-mode rewarding and selection have no other figure: an empty contract would pay every node zero and, since a node without a figure is skipped, leave the active set empty, whereas a contract that holds data can never become empty again, its bundles being append-only. A nym-api without `[rewarding].enabled` holds no window and MUST NOT load or check one at startup.

`[performance_provider].read_performance_contract`, `[performance_provider.debug].max_performance_fallback_epochs` and `max_epoch_entries_to_retain` SHALL no longer exist. A configuration that still sets any of them MUST load, the value being ignored.

#### Scenario: A nym-api that does not reward holds no window
- **WHEN** nym-api runs without `[rewarding].enabled`
- **THEN** it produces performance snapshots, holds no window, reads no per-epoch medians for one, and its `contract-divergence` route answers 503

#### Scenario: The switch needs no other setting
- **WHEN** a configuration sets `use_performance_contract_data` and nothing else in `[performance_provider]`
- **THEN** validation accepts it

#### Scenario: A missing address fails startup
- **WHEN** the network details carry no performance contract address
- **THEN** startup fails, whatever the configuration

#### Scenario: Reading is best effort while the switch is off
- **WHEN** `[rewarding].enabled` is set, the switch is off, and the window's first load fails
- **THEN** nym-api starts, the failure is logged, the load is retried at the polling interval, and the `contract-divergence` route answers 503 until it succeeds

#### Scenario: A contract that never received a submission stops a contract-mode start
- **WHEN** `[rewarding].enabled` and the switch are both on, and the contract's last submission carries no data
- **THEN** startup fails before the epoch operations start

#### Scenario: The scoring section stays as it is across the flip
- **WHEN** the switch is turned on in a configuration whose scoring section enables `legacy_v1_routing` at its default weight
- **THEN** validation accepts it, and turning the switch off again restores scoring under exactly those weights

#### Scenario: A removed knob does not break a configuration
- **WHEN** a configuration still sets `read_performance_contract`, `max_performance_fallback_epochs` or `max_epoch_entries_to_retain`
- **THEN** it loads and the value has no effect

### Requirement: In contract mode nym-api publishes the verified routing figure as each node's performance

With the switch on, the node-status refresher SHALL build the annotation map from the latest settled performance snapshot (`performance-attestation-provider`): for every node in that snapshot's bond set with a committed entry, an annotation whose `performance_score` is the entry's committed score, or 0 when the entry has none, whose current role is the node's role in the current rewarded set, and which carries no chain capabilities. The topology routes publish a node's performance from `performance_score` alone, as its nearest whole percent, so in contract mode every one of them publishes the value the contract's digest committed at that snapshot's height, which nym-api verified before signing it, to that precision. A bonded node without a committed entry MUST have no annotation, and is served 0 like a node never annotated. No describe-based filter applies: whether a node is alive is the network monitor's measurement. The annotations MUST NOT carry the rewarding figure, which differs from the routing figure only after a partial measurement gap longer than the contract's 24-epoch lookback or in the minutes after a weights update, and which is on chain through `RewardingScore`.

The remaining performance fields are served only by the per-node annotation and performance routes, and MAY therefore carry values the digest does not commit. The config, stress and liveness scores SHALL come from the medians of the entry's bundle that the producer holds beside that snapshot (`performance-attestation-provider`), each 0 when the kind has no median, with the stress and liveness reachability flags set exactly when their median is present. An entry from an epoch older than the one before the newest among the snapshot's entries has no medians, and its sub-scores SHALL keep their defaults. The config score's breakdown is not in the contract and SHALL be inferred from the score, since a node scores 0 unless it is described, runs nym-node and accepted the terms, and 1 only with no versions behind: a positive score SHALL mark the node described, running nym-node and having accepted the terms, and a score of 1 SHALL give 0 versions behind, the versions behind being absent otherwise; a score of 0, or no config median, SHALL leave the config score at the shape served for a node nym-api cannot describe. The config score's chain capabilities and the routing score SHALL keep their defaults. An entry without a score, a bundle the contract cannot score (no config median, or only zero-weighted kinds measured), SHALL be annotated with `performance_score` 0 and the sub-scores of its medians.

While no performance snapshot has settled, a contract-mode refresh MUST fail and leave the annotation map as it is.

Each mode SHALL persist its annotations to a file of its own, so that neither mode loads, or carries over, annotations the other built.

#### Scenario: Published performance is the committed score
- **WHEN** node 7's committed entry in the latest settled snapshot is from epoch 10 with score 0.85
- **THEN** its annotation's `performance_score` is 0.85, and the skimmed routes publish it at 85%

#### Scenario: Published performance is the nearest whole percent
- **WHEN** a node's committed score is 0.29
- **THEN** the skimmed routes publish it at 29%

#### Scenario: Sub-scores come from the entry's bundle medians
- **WHEN** node 7's entry is from the newest epoch among the snapshot's entries, and its bundle there has liveness 0.9, stress 0.8 and config 0.95 medians
- **THEN** its annotation carries liveness 0.9 and stress 0.8 with both reachability flags set, config 0.95 marking it described, running nym-node and having accepted the terms with no versions-behind figure, and the routing score at its default

#### Scenario: A full config score means no versions behind
- **WHEN** a node's bundle has a config median of 1
- **THEN** its annotation's config score is 1 with 0 versions behind

#### Scenario: A gateway's stress score is unset
- **WHEN** a gateway's bundle has liveness and config medians and no stress median
- **THEN** its stress score is 0 with the reachability flag unset

#### Scenario: An entry from an older epoch keeps default sub-scores
- **WHEN** node 8's committed entry is from epoch 80 with score 0.7, and the newest epoch among the snapshot's entries is 100
- **THEN** its `performance_score` is 0.7 and its config, stress, liveness and routing scores keep their defaults

#### Scenario: A node never measured has no annotation
- **WHEN** a node is in the snapshot's bond set but has no committed entry
- **THEN** it has no annotation and is served 0

#### Scenario: An unscoreable entry is published at zero
- **WHEN** a node's committed entry has no score
- **THEN** its annotation's `performance_score` is 0 and it carries its bundle's medians as sub-scores

#### Scenario: An undescribed node is still published
- **WHEN** a node nym-api cannot describe has a committed entry with a score
- **THEN** it is annotated with that score

#### Scenario: No settled snapshot leaves the annotations as they are
- **WHEN** a contract-mode refresh runs while no performance snapshot has settled
- **THEN** the refresh fails and the annotation map is left unchanged

#### Scenario: A switch flip does not reuse the other mode's annotations
- **WHEN** nym-api restarts with the switch flipped, within the annotation cache's age limit
- **THEN** it loads no persisted annotations, and its first map carries none over

### Requirement: Gateway stress is the gateway liveness test under its own stress profile, one target per assignment

The subsystem SHALL stress-test gateways through a kind of its own, `gateway_stress`. A gateway stress run SHALL be the test that "Gateway liveness is one indivisible test of two phases over a single client session" specifies, performed the same way in every respect: one agent, one client session established as "Gateway client sessions are established over plain ws at an announced ip address" specifies, the ingress phase followed by the egress phase, one measurement per phase (`client_ingest` and `client_delivery`) over a denominator fixed at two, and one announced address for both phases. It differs in two things only: it runs under the gateway stress profile rather than the liveness profile, and an assignment carries exactly ONE target.

Each phase MUST send the profile's packet count in full, that count being the profile's rate held for its sending duration. No packet may be sent ahead of a phase's load to test connectivity or the replay bypass: a phase that returns nothing is measured as a zero, exactly as in a liveness run.

The two gateway kinds are therefore one sequence at two volumes, which is the relation the two mixnode kinds have. A gateway cannot be given the mixnode stress probe, because a gateway-only node processes no forward hops. The load is one client session's worth in each direction: an agent holds one identity and a gateway accepts one session per identity, so a run does not measure many concurrent clients, and it does not exercise a gateway's exit services.

#### Scenario: A gateway stress run is the liveness sequence at stress volume
- **WHEN** a gateway stress assignment is executed
- **THEN** the agent establishes one client session, runs the ingress phase and then the egress phase within it under the gateway stress profile, and reports one measurement per phase

#### Scenario: A gateway stress assignment carries one target
- **WHEN** an agent is assigned gateway stress work and many gateways are eligible
- **THEN** the assignment carries exactly one target

#### Scenario: Each phase sends the profile's full count
- **WHEN** the gateway stress profile is 200 packets/second for 30 seconds
- **THEN** the ingress phase and the egress phase each send 6000 packets

#### Scenario: A phase that returns nothing is measured rather than skipped
- **WHEN** the gateway forwards none of the ingress phase's packets
- **THEN** the phase sends its whole load and records a zero, and the egress phase still runs

#### Scenario: The gateway stress profile is used rather than another
- **WHEN** a gateway stress run executes
- **THEN** it sends at the gateway stress profile's rate, duration and batch size, leaving the liveness profile and the mixnode stress profile untouched

### Requirement: A gateway phase stops sending when its send window ends and counts what arrived

Each phase of a gateway run, of either gateway kind, SHALL stop sending once its profile's send window has elapsed since the phase began sending, whether or not every packet has been handed to the gateway, and MUST do so even while a write is blocked by the gateway's back-pressure. The reported sent count MUST be the profile's expected count for the phase, so the packets the gateway did not take inside the window count as lost.

A phase that stops before completing its sends, because its window ended or because sending failed part-way, MUST still wait out its straggler window and count every packet that arrived, scored against the full expected count. A run cut off by its per-target deadline MUST count the packets that had already arrived for the phase then in flight, without waiting further. In neither case may arrivals be discarded because the phase did not complete. A phase ended by its window or by a failed send MUST NOT prevent the other phase from running; a phase the deadline left no time to run reports zero.

A gateway that cannot take the load inside the window is not sustaining it, which is what the delivery ratio exists to show. Without the bound a slow ingress path would stretch its phase until the run's deadline, and the egress phase would report zero without having been measured, so one interface's slowness would erase the other's result. Counting what arrived keeps the ratio proportional: a gateway that sustained four fifths of the rate scores about 0.8 on that interface rather than 0. The rule belongs to the sequence both gateway kinds share. At the liveness profile's values it changes an outcome only under back-pressure or a mid-phase failure.

#### Scenario: Packets not taken inside the window are lost
- **WHEN** a gateway takes forwards at half the profile's rate throughout the ingress phase
- **THEN** the phase stops sending at the end of its send window, reports the expected count as sent, and its delivery ratio is about one half

#### Scenario: A blocked write does not outlast the window
- **WHEN** a write to the gateway blocks for longer than the phase's send window
- **THEN** the phase stops sending when the window ends rather than when the run's deadline passes

#### Scenario: A slow ingress phase leaves the egress phase its measurement
- **WHEN** the ingress phase is ended by its send window with packets unsent
- **THEN** the egress phase runs in full and is measured

#### Scenario: A phase whose sending fails part-way keeps what arrived
- **WHEN** the gateway closes the session after 5000 of an ingress phase's 6000 forwards, 4900 of which reached the agent
- **THEN** the ingress measurement reports 6000 sent and 4900 received

#### Scenario: A run cut off by its deadline keeps what arrived
- **WHEN** the per-target deadline passes during the egress phase
- **THEN** the run reports the ingress measurement it completed and the egress packets that had already arrived, with the deadline recorded as the run's error

### Requirement: Gateway stress is scheduled on the stress cadence behind its own switch

`gateway_stress` SHALL use the staleness interval and the lease budget of `mixnode_stress` (`test_interval` and `test_timeout`) and a wave size of one. It SHALL be declared after `mixnode_stress`, so that equally overdue kinds resolve as the liveness kinds, then mixnode stress, then gateway stress. The orchestrator MUST carry an enable flag for gateway stress alone; while it is off the scheduler MUST NOT consider `gateway_stress`, and every other kind continues unaffected.

The stress kinds share their cadence as the liveness kinds share theirs, which also keeps a dual-role node's two stress kinds at comparable sample counts when they are combined. The kind has a switch of its own because its pass mark is provisional. A newly enabled kind has never tested any node, so under the scheduler's rule it is offered on every request until each gateway has been tested once.

#### Scenario: Gateway stress follows the stress interval
- **WHEN** a gateway was last tested by `gateway_stress` 2 hours 5 minutes ago against a 2-hour `test_interval`
- **THEN** it is due for `gateway_stress`

#### Scenario: Gateway stress can be disabled without a new build
- **WHEN** the orchestrator's gateway stress enable flag is set to off
- **THEN** no gateway stress assignment is handed out, and mixnode stress and both liveness kinds continue unaffected

#### Scenario: A cold start reaches gateway stress last
- **WHEN** no kind has yet tested any node
- **THEN** requests are assigned the liveness kinds, then `mixnode_stress`, and `gateway_stress` only once none of those has a never-tested node left to hand out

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

