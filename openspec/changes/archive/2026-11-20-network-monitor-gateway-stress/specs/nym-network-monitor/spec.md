## RENAMED Requirements

- FROM: `### Requirement: A stress test is a two-hop self-loop probe with a fixed connectivity, bloomfilter, and load sequence`
- TO: `### Requirement: A mixnode stress test is a two-hop self-loop probe with a fixed connectivity, bloomfilter, and load sequence`

## ADDED Requirements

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

## MODIFIED Requirements

### Requirement: The subsystem's behaviour is governed by orchestrator and agent configuration surfaces with defined defaults

The orchestrator SHALL be configured with the following defaults: `test_interval` 2 hours, `test_timeout` 5 minutes, `node_refresh_rate` 2 hours, `node_info_query_timeout` 10 seconds, `testrun_eviction_age` 7 days, `result_submission_interval` 15 minutes, `result_submission_batch_size` 50, `number_of_concurrent_node_queries` 32, `chain_authorisation_check_max_attempts` 10, `chain_authorisation_check_retry_delay` 1 minute, `metrics_refresh_interval` 15 seconds, `agent_liveness_window` 15 minutes, `lease_release_interval` 30 seconds, `retention_sweep_interval` 1 hour, and an HTTP bind of `0.0.0.0:8080`; plus required secrets (`agents_token`, `metrics_and_results_token`, the bip39 `mnemonic`, and the base58 ed25519 `private_key`) and required endpoints (`nym_api_endpoint`, `rpc_url`, the mixnet and network-monitors contract addresses, and `database_path`). `metrics_refresh_interval` MUST NOT exceed the deployment's Prometheus scrape interval, or sampled series go stale between scrapes. `lease_release_interval` MUST NOT exceed the shortest configured lease budget, since every lease held past its deadline is a node excluded from assignment; configuration SHALL fail rather than accept a value that cannot satisfy this.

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
