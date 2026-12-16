# nym-network-monitor Spec Delta

## MODIFIED Requirements

### Requirement: The node refresher builds the testable-node registry from the mixnet contract and each node's self-description

The node refresher SHALL source the node list from the MIXNET contract (all `NymNodeBond`s), NOT from nym-api. For each bonded node it MUST query that node's self-described HTTP endpoint directly (with host-info verification) to learn EVERY ip address the node announces, its announced mix port, its versioned x25519 noise key, its sphinx key and key-rotation id, and whether it reports the mixnode and the entry-gateway role. For a node that announces an entry-gateway interface it MUST additionally learn that interface's plain client websocket port and whether the gateway enforces zk-nyms, which the route test reads so as not to draw a gateway that would refuse a client without a ticket. It MUST additionally record, when the node announces them, the gateway's hostname and its wss port, because the gateway TLS probes of the config score read them, with the announced address set, to decide where to connect. A node that announces neither is still completely described: their absence MUST NOT discard a reading. The gateway liveness probe reads the hostname and the wss port to establish its client session over `wss://`. The submission carries no such field, and the divergence surface still does not bucket on them. Per-node queries MUST be bounded by `node_info_query_timeout` (default 10 seconds) and run with concurrency `number_of_concurrent_node_queries` (default 32).

A node MUST be described COMPLETELY or not at all: every self-described field comes from one reading of the node's endpoint, and a failure of any part of that reading - including the client websocket interface or the zk-nym enforcement of a gateway-capable node - MUST discard the whole reading rather than storing the fields that did answer. The refresher MUST record the bond of ALL bonded nodes, including unreachable ones, and MUST write a node's description only from a complete reading, replacing the previous description whole. A node that could not be described keeps its previous description untouched: deleting it would drop a merely slow node out of EVERY kind until a later cycle answered, which at the liveness cadence costs several test slots per incident. A missing description therefore means "never completely described" or "no longer bonded", never "did not answer this time". `identity_key` is never updated, since a `node_id` maps to exactly one identity and is never reassigned.

After every SUCCESSFUL read of the contract's bonds, the refresher MUST delete the description of every node absent from that read and keep its bond, so that an unbonded node stops being assigned while remaining visible on the read surface with its last-seen time. A failed contract read MUST write nothing, so it can never delete a description. Without this an unbonded node keeps its last reading forever and is tested indefinitely, since nothing else removes it.

The consequence, accepted deliberately, is that a node which stops answering keeps its last reading indefinitely while it remains bonded, and continues to be assigned against it. That is the intended behaviour: a probe against stale data fails, and for a liveness measurement an unreachable node failing its probe is the measurement, whereas silently not testing it is not.

The announced address set MUST be canonicalised (`IpAddr::to_canonical()`), deduplicated and sorted before being stored, because test runs rotate through it by position: a node is free to report its addresses in a different order on every refresh (a resolved hostname typically will), and a duplicate entry would stall the rotation on a subset of the set. The description MUST store the announced mix port rather than a socket address: the address a run targets comes from the rotation over the announced set, so an address stored beside the port would only ever be read for its port.

#### Scenario: A reachable node's keys are recorded
- **WHEN** the refresher queries a bonded node that answers its self-description
- **THEN** its description is stored with the node's announced address set, mix port, noise key, sphinx key, key-rotation id, and reported roles

#### Scenario: A gateway's client websocket port is recorded
- **WHEN** the refresher queries a node that announces an entry-gateway interface
- **THEN** the node's plain client websocket port is stored

#### Scenario: A gateway's TLS announcement is recorded
- **WHEN** the refresher queries a gateway that announces a hostname and a wss port
- **THEN** both are stored with its description, for the gateway TLS probes and the gateway liveness session to read

#### Scenario: A gateway without a TLS announcement is still described
- **WHEN** the refresher queries a gateway that announces no hostname and no wss port
- **THEN** its description is stored with both absent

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

### Requirement: Orchestrator state is a per-kind SQLite schema and the agent registry is in-memory only

The orchestrator SHALL persist state in a SQLite database of: `nym_node_bond`, the bonded-node registry (node id, identity key, and when the node was last seen bonded); `nym_node_description`, each node's latest complete self-description (mix port, announced address set, noise key, sphinx key and key-rotation id, the mixnode and entry-gateway role flags as the node reports them, plain client websocket port, whether the gateway enforces zk-nyms, and the gateway's announced hostname and wss port), at most one per bonded node; `node_gateway_tls_capability`, the cached result of the gateway TLS probes, at most one per bonded node, holding whether every announced IP address serves a valid IP address certificate, whether the gateway negotiates ML-KEM, whether a served certificate key is below P-384, whether its hostname certificate is valid, whether it offers plain `ws://`, the key types it served, when it was probed and when it is next due; `gateway_tls_coverage`, one row per completed gateway TLS sweep with the number of entry gateways probed and the number that passed the IP address certificate check on every announced IP address; a work-state table keyed `(node_id, test_kind)` holding that kind's last-tested timestamp and address rotation pointer; one results table PER KIND (`mixnode_liveness_testrun`, `gateway_liveness_testrun`, `mixnode_stress_testrun`), each row recording the node, the address that was tested, the run's timing and error, and one column group per interface that kind exercises; a submission-watermark table with one row per kind; and `testrun_in_progress` (the in-flight dispatch lock set, keyed by `node_id` alone so that only one test of any kind runs against a node at a time, and carrying a materialised `expires_at` plus the kind it was dispatched for). It SHALL also hold `five_hop_mixnet_run`, one row per route run handed out, with its start, its expiry and when its sessions were submitted; and `five_hop_mixnet_session`, one row per session of a submitted run that produced a batch, with the gateway, the mixnet epoch its batch names, whether the discard rule keeps it, and the batch itself as it was received; `network-monitor-five-hop-liveness` specifies them.

The set of kinds MUST be listed once, in a `test_kind` table keyed by the kind's name that every kind column references, so that adding a kind inserts a row rather than rebuilding each table naming one, SQLite being unable to alter a `CHECK` constraint.

Every column of a description MUST be non-null except the announced hostname and wss port, which MUST be null when the node does not announce them and on a description written before the columns existed, the client websocket port, which MUST be null exactly when the node does not report the entry-gateway role, and the zk-nym enforcement flag, which MUST be null for a node that does not report that role and stays null on a description written before the column existed, until the next complete reading replaces it. The roles MUST be stored as the two flags the node reports rather than folded into a combined classification, since every reader asks about one role at a time. A node therefore has either a complete description or none, so no consumer has to reason about a partially described node, and eligibility for every kind requires one. Results and work state MUST reference the bond rather than the description, so deleting a description loses neither.

Each kind's results table MUST carry the same column group for every interface it exercises: one `mix_forwarding` group for the two mixnode kinds, and a `client_ingest` and a `client_delivery` group for `gateway_liveness`. A result MUST be stored only under the kind recorded on its in-flight row, and a result shaped for any other kind MUST be rejected; because a result carries exactly one measurement per interface its kind exercises, every column group is written from the submission and none can be missing or extra. A testrun id is unique only within its kind, so the operator read surface MUST address a completed run by its kind as well as its id.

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

#### Scenario: A description from before the TLS columns still loads
- **WHEN** the orchestrator starts on a database written before the TLS announcement columns existed
- **THEN** every stored description loads with those columns null, and the node stays eligible for testing

### Requirement: Gateway client sessions are established over wss at an announced ip address when the gateway announces wss

The agent SHALL establish its gateway client session at the address the orchestrator assigned, and MUST dial that IP address itself, without a resolver. The assignment SHALL carry, beside the gateway's plain client websocket port, the gateway's WSS announcement when it has one: the wss port and the hostname when announced.

When the gateway announces a wss port, the agent SHALL run TLS over the TCP stream to `<assigned-ip>:<wss_port>` with the assigned IP address as the certificate name and no SNI. When the gateway also announces a hostname and that handshake, its certificate validation or the WebSocket upgrade after it fails, the agent SHALL try again on a new TCP connection to the same address with the hostname as the SNI and as the name the certificate is validated against. This is the order a client uses, so the session passes when one of the two names validates: a gateway with a valid IP address certificate and an invalid hostname certificate passes, and so does a hostname gateway without an IP address certificate. Certificate validation MUST be on, against public trust roots, and a TLS or certificate failure on every name MUST fail the session: the agent MUST NOT fall back to plain `ws://` for a gateway that announces a wss port. A gateway that announces no wss port SHALL be measured at `ws://<assigned-ip>:<clients_ws_port>`, as before.

The TLS configuration of the session MUST NOT restrict key-exchange groups to post-quantum ones, so that liveness does not measure a key-exchange policy.

This replaces the earlier rule that the session always used plain `ws://` and ignored every wss entry. That rule kept any operator-owned TLS terminator or reverse proxy out of the measurement. It is given up deliberately: gateways are asked to close their public plain listener, a Nym node still binds no TLS listener of its own, and clients reach the node through the operator's nginx, so the liveness measurement now goes through nginx as client connections do. The IP address certificate check of `network-monitor-config-score` scores the IP address path separately, and the hostname certificate result has no penalty, so the liveness result does not depend on the hostname certificate when the IP address certificate is valid. What the session validates from the removal of plain `ws://` on is decided in `deprecate-gateway-plain-ws`, not here. Authenticity of the gateway is still established by the registration handshake against the ed25519 identity the orchestrator holds from the mixnet contract. The gateway does not need the agent's source address to recognise a monitor session, which it grants by the announced on-chain identity. Behind nginx the node learns the agent's address from the `X-Real-IP` header, which it trusts only from a loopback peer.

A gateway liveness run MUST use ONE announced address for both of its phases, so that a run exercises a single address family end to end, consistent with the per-address rotation.

#### Scenario: A hostname gateway is reached over wss at the assigned ip
- **WHEN** a gateway announces a hostname, a wss port and a plain client websocket port, and serves only its hostname certificate
- **THEN** the agent connects to `<assigned-ip>:<wss_port>` without resolving the hostname, the validation against the IP address fails, and the agent then negotiates TLS with the hostname as SNI and validates the certificate against the hostname

#### Scenario: A valid IP address certificate passes with an invalid hostname certificate
- **WHEN** a gateway announces a hostname and a wss port, serves a valid certificate for the assigned address without SNI, and a certificate that does not validate for the hostname
- **THEN** the session is established on the first attempt, with the IP address as the certificate name

#### Scenario: A hostless gateway is reached over wss by its assigned address
- **WHEN** a gateway announces a wss port and no hostname
- **THEN** the agent negotiates TLS on `<assigned-ip>:<wss_port>` and validates the certificate against that IP address

#### Scenario: A gateway that announces no wss is measured over plain ws
- **WHEN** a gateway announces only a plain client websocket port
- **THEN** the agent connects to `ws://<assigned-ip>:<clients_ws_port>` and negotiates no TLS

#### Scenario: An uncovered address without a hostname fails the run
- **WHEN** a gateway announces a wss port and no hostname, and its certificate does not cover the assigned address
- **THEN** the session fails with the certificate error and no connection is made to the plain client websocket port

#### Scenario: A certificate failure fails the run and does not downgrade
- **WHEN** a gateway announces a wss port and a hostname, and presents certificates that validate neither for the assigned address nor for that hostname
- **THEN** the session fails with the certificate error and no connection is made to the plain client websocket port

#### Scenario: The gateway is still authenticated by its identity
- **WHEN** the session is established, over wss or over plain ws
- **THEN** the gateway's identity is verified through the registration handshake against the identity key recorded for that node

#### Scenario: Both phases use one address family
- **WHEN** the rotation selects a gateway's ipv6 address for a run
- **THEN** both the client session and the mixnet leg use that ipv6 address, and the sphinx return hop carries the agent's ipv6 address

## RENAMED Requirements

- FROM: `### Requirement: Gateway client sessions are established over plain ws at an announced ip address`
- TO: `### Requirement: Gateway client sessions are established over wss at an announced ip address when the gateway announces wss`
