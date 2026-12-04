# network-monitors-contract Specification

## Purpose
The on-chain authorisation registry for the network-monitor stress-testing fleet: a three-tier admin/orchestrator/agent hierarchy that decides who may probe Nym nodes. It records authorised orchestrators (with their announced ed25519 identity keys) and authorised agents (by socket address and x25519 noise key), and is the shared, auditable source of truth that nym-api reads to authorise result submissions and that every nym-node reads to decide whose probe traffic to accept.
## Requirements
### Requirement: The contract is a three-tier authorisation registry whose admin is fixed at instantiation

The `network-monitors` contract SHALL maintain a chain-backed authorisation hierarchy with three tiers: a single contract admin (in production the Nymtech SA multisig / governance), a set of authorised network-monitor orchestrators, and a set of authorised network-monitor agents. The admin authorises and revokes orchestrators; an orchestrator authorises and revokes agents; an authorised agent is thereby permitted to send stress-test packets to Nym nodes. State MUST be held in exactly four stores: a cw-controllers `Admin` under storage key `contract-admin`, `authorised_orchestrators: Map<&OrchestratorAddress, AuthorisedNetworkMonitorOrchestrator>` under `authorised-orchestrators`, `authorised_agents: Map<AgentStorageKey, AuthorisedNetworkMonitor>` under `authorised-network-monitors`, and the audit keys as a map keyed by the base58 key under `audit-keys`.

On `instantiate`, the contract MUST set the admin to the message sender (`info.sender`), NOT to a field of the message, and MUST save exactly one initial orchestrator taken from `InstantiateMsg { orchestrator_address }` with `identity_key = None`, `api_url = None` and `authorised_at = env.block.time`. `instantiate` MUST also record the cw2 contract name (`crate:nym-network-monitors-contract`) and version and set build information. No other configuration is stored, and no audit key is stored.

An `AuthorisedNetworkMonitorOrchestrator` MUST carry `{ address, identity_key: Option<String>, authorised_at, api_url: Option<String> }`; an `AuthorisedNetworkMonitor` (agent) MUST carry `{ mixnet_address: SocketAddr, authorised_by, authorised_at, bs58_x25519_noise, noise_version, bs58_ed25519_identity: Option<String> }`.

#### Scenario: Instantiation seeds the admin and the first orchestrator
- **WHEN** the contract is instantiated by an account with `InstantiateMsg { orchestrator_address }`
- **THEN** the admin is set to that instantiating account
- **AND** one orchestrator entry for `orchestrator_address` is stored with `identity_key = None`, `api_url = None` and `authorised_at` equal to the block time

#### Scenario: The three tiers are distinct authorities
- **WHEN** the registry is inspected
- **THEN** it exposes an admin, a set of orchestrators, and a set of agents, where each agent records which orchestrator authorised it

#### Scenario: Audit keys are no tier of their own
- **WHEN** the admin has added audit keys
- **THEN** the three tiers and what each may do are unchanged, and holding an audit key grants nothing in the contract

### Requirement: Only the admin may authorise or revoke orchestrators, and revocation cascades to that orchestrator's agents

`AuthoriseNetworkMonitorOrchestrator { address }` MUST be admin-only (else a cw-controllers admin error). It MUST be a no-op when `address` is already an orchestrator, preserving that entry's original `authorised_at` and `identity_key`; otherwise it MUST save a new entry with `identity_key = None` and `authorised_at = env.block.time`.

`RevokeNetworkMonitorOrchestrator { address }` MUST be admin-only. It MUST remove the orchestrator entry (a no-op if absent) and MUST cascade-delete every agent whose `authorised_by` equals that orchestrator address. This cascade iterates the whole agent map in a single transaction; the in-source `TODO` noting that a very large agent set could exceed a single block's gas is recorded as a known scaling limitation, not current-behaviour risk at present cardinality. Note when reasoning about that cardinality that an agent occupies one entry per announced address, so the map holds roughly two entries per agent rather than one.

`UpdateAdmin { admin }` MUST transfer the admin role to the validated `admin` address via the cw-controllers `Admin`. Because the message field is a required `String`, the admin can be transferred but can never be cleared through the contract's message surface.

#### Scenario: Non-admin cannot authorise an orchestrator
- **WHEN** a non-admin account sends `AuthoriseNetworkMonitorOrchestrator`
- **THEN** the call fails with an admin authorisation error and no orchestrator is added

#### Scenario: Re-authorising an existing orchestrator is a strict no-op
- **WHEN** the admin authorises an address that is already an orchestrator
- **THEN** the existing entry is left untouched, retaining its original `authorised_at` and any announced `identity_key`

#### Scenario: Revoking an orchestrator removes only its agents
- **WHEN** the admin revokes an orchestrator that had authorised some agents
- **THEN** the orchestrator entry is removed and every agent it had authorised is deleted, while agents authorised by other orchestrators remain

### Requirement: An authorised orchestrator self-announces its ed25519 identity key, validated by shape only

`UpdateOrchestratorIdentityKey { key }` MUST update only the calling account's own orchestrator entry. Authorisation is implicit: the sender MUST already have an orchestrator entry, otherwise the call fails with `NotAnOrchestrator`. The `key` MUST be validated as base58 decoding to exactly 32 bytes (an ed25519 public key), failing with `MalformedEd25519OrchestratorIdentityKey` otherwise; the key's validity as a curve point MUST NOT be checked on-chain (a malformed key simply fails downstream signature verification). The validated key MUST be stored verbatim, overwriting any previously announced key.

This announced identity key is the mechanism by which off-chain consumers (notably nym-api) learn the ed25519 public key against which an orchestrator's signed submissions are verified.

#### Scenario: A non-orchestrator cannot announce an identity key
- **WHEN** an account that is not an authorised orchestrator sends `UpdateOrchestratorIdentityKey`
- **THEN** the call fails with `NotAnOrchestrator`

#### Scenario: A malformed key is rejected on shape
- **WHEN** an orchestrator submits a `key` that is not valid base58 or does not decode to exactly 32 bytes
- **THEN** the call fails with `MalformedEd25519OrchestratorIdentityKey`

#### Scenario: A valid key overwrites the previous one
- **WHEN** an authorised orchestrator submits a well-formed 32-byte base58 key
- **THEN** its own entry's `identity_key` is set to that value, replacing any prior key, without a curve-point check

### Requirement: An authorised orchestrator self-announces the public URL of its API, validated by length only

`UpdateOrchestratorApiUrl { url }` MUST update only the calling account's own orchestrator entry. Authorisation is implicit, as for the identity key: the sender MUST already have an orchestrator entry, otherwise the call fails with `NotAnOrchestrator`. `url` MUST be non-empty and at most 256 bytes long, failing with a dedicated error otherwise. The contract MUST NOT parse it as a URL and MUST NOT check its scheme. The accepted value MUST be stored verbatim as the entry's `api_url`, overwriting any previously announced one, and is returned with the entry by `NetworkMonitorOrchestrators {}`. An orchestrator entry MUST start with no `api_url`, whether it was seeded at instantiation or authorised by the admin.

The URL tells anyone reading the registry where an orchestrator's HTTP API is served, so that its public routes can be read and an audit token can be presented to it without the operator being asked. It is not parsed because a URL parser has no place in the contract, and because nothing on-chain acts on it: whether a URL is acceptable, including whether it is `https`, is the concern of whoever sends a request to it.

#### Scenario: A non-orchestrator cannot announce a URL
- **WHEN** an account that is not an authorised orchestrator sends `UpdateOrchestratorApiUrl`
- **THEN** the call fails with `NotAnOrchestrator`

#### Scenario: An empty or overlong URL is rejected
- **WHEN** an orchestrator submits a `url` that is empty or longer than 256 bytes
- **THEN** the call fails and its entry is unchanged

#### Scenario: A URL overwrites the previous one
- **WHEN** an authorised orchestrator submits a `url` within the length limit
- **THEN** its own entry's `api_url` is set to that value verbatim, replacing any prior one, with no check that it parses as a URL

#### Scenario: A newly authorised orchestrator has no URL
- **WHEN** the admin authorises an orchestrator
- **THEN** its entry carries no `api_url` until the orchestrator announces one

### Requirement: Only an authorised orchestrator may authorise agents, keyed by socket address as an upsert

`AuthoriseNetworkMonitor { mixnet_address, bs58_x25519_noise, noise_version, bs58_ed25519_identity }` MUST be orchestrator-only, failing with `NotAnOrchestrator` for any other sender. It MUST fail with a dedicated error, changing nothing, when `mixnet_address` already has an entry whose `authorised_by` is a different account. It MUST fail with `AgentAddressNotCanonical`, changing nothing, when `mixnet_address` is not in canonical form, that is when it is an ipv4 address written in its ipv4-mapped ipv6 form (`::ffff:a.b.c.d`). `bs58_x25519_noise` MUST be validated as base58 decoding to exactly 32 bytes (an x25519 noise key), failing with `MalformedX25519AgentNoiseKey` otherwise. On success it MUST save an `AuthorisedNetworkMonitor` keyed by `mixnet_address`, recording `authorised_by = info.sender`, `authorised_at = env.block.time`, and the supplied noise key and version. The save MUST be an upsert for the orchestrator that holds the entry: re-authorising a socket address it already authorised renews the entry (including `authorised_at`), in contrast to orchestrator authorisation which is a no-op for an existing entry.

An orchestrator therefore writes only its own agents: it can neither take over an entry another orchestrator holds nor replace the keys recorded under it. An address another orchestrator holds becomes available again only once that orchestrator or the admin revokes it. The refusal is a failed transaction, which a Nym node skips, so no node's view diverges from the contract's over it.

The canonical form is required because the contract keys an entry by the address as sent, while a Nym node keys the agents it mirrors by canonical address, under which the ipv4-mapped form of an address is that ipv4 address. The mapped form of an address another orchestrator holds would otherwise be a separate entry to the contract and the same agent to every node, and so a way around the rule above. Revocation is not restricted by form, so an entry stored in the mapped form before this check existed can still be removed.

`bs58_ed25519_identity` MUST be OPTIONAL, and when present MUST be validated as base58 decoding to exactly 32 bytes (an ed25519 public key), failing with a dedicated malformed-identity error otherwise. It records the ed25519 client identity the agent presents when it opens a gateway client session, which is what allows a gateway to grant an unmetered monitor session against a cryptographically verified identity instead of a source IP. The contract MUST NOT require it, MUST NOT infer it, and MUST NOT treat its absence as an error: an entry without one is a validly authorised agent that simply cannot be recognised on the client-session path. Because the save is an upsert, entries written before the field existed acquire it the next time their agent announces itself, without any data migration or backfill.

The contract places NO uniqueness constraint on `bs58_x25519_noise` OR on `bs58_ed25519_identity`: the same noise key MAY appear under several socket addresses, and does so by design, because a single agent authorises one ipv4 and one ipv6 address so that nodes accept its probes over either family. The registry therefore holds roughly TWO entries per agent, both carrying that agent's noise key and, once announced, the same identity key, and nothing on-chain records that a pair of entries belongs to one agent.

An off-chain consumer that needs to recover which entries belong to one agent MUST group them by that noise key; the two entries of one agent are NOT adjacent in the pagination order, which sorts ipv4 before ipv6. The nym-network-monitor orchestrator does exactly this when it rehydrates its agent cache after a restart. That grouping is only sound as long as distinct agents never share a noise key, and the contract does not enforce it, so this is an assumption held by the consumer rather than an on-chain guarantee. A consumer that builds a set of authorised monitor identities MUST likewise tolerate the same identity arriving from several entries.

#### Scenario: One agent's two addresses are two independent entries
- **WHEN** an orchestrator authorises one ipv4 and one ipv6 address for the same agent, both with its noise key
- **THEN** the registry holds two entries sharing that noise key, each independently revocable, with nothing on-chain marking them as one agent

#### Scenario: Only orchestrators can authorise agents
- **WHEN** an account that is not an authorised orchestrator sends `AuthoriseNetworkMonitor`
- **THEN** the call fails with `NotAnOrchestrator`

#### Scenario: A malformed noise key is rejected on shape
- **WHEN** the supplied `bs58_x25519_noise` is not valid base58 or does not decode to exactly 32 bytes
- **THEN** the call fails with `MalformedX25519AgentNoiseKey`

#### Scenario: Re-authorising the same agent renews the entry
- **WHEN** an orchestrator authorises an agent for a socket address whose entry it already holds
- **THEN** the entry is overwritten with the new `authorised_at`, noise key, version, and identity key, and its `authorised_by` is unchanged

#### Scenario: An address held by another orchestrator is refused
- **WHEN** an orchestrator authorises an agent for a socket address whose entry records a different orchestrator as its `authorised_by`
- **THEN** the call fails and the entry keeps its holder, noise key, version, and identity key

#### Scenario: An address in ipv4-mapped form is refused
- **WHEN** an orchestrator authorises an agent for an ipv4 address written in its ipv4-mapped ipv6 form
- **THEN** the call fails with `AgentAddressNotCanonical` and nothing is saved

#### Scenario: An omitted identity key is accepted
- **WHEN** an orchestrator authorises an agent without supplying `bs58_ed25519_identity`
- **THEN** the entry is saved with no identity recorded, and the agent is authorised for every gate that does not depend on one

#### Scenario: A malformed identity key is rejected on shape
- **WHEN** the supplied `bs58_ed25519_identity` is not valid base58 or does not decode to exactly 32 bytes
- **THEN** the call fails with a malformed-identity error and nothing is saved

#### Scenario: An entry predating the field acquires it on the next announcement
- **WHEN** an agent whose stored entry has no identity re-announces and is authorised again
- **THEN** the upsert records its identity, with no data migration involved

### Requirement: An agent is revoked by the admin or the orchestrator that authorised it, and wholesale only by the admin

`RevokeNetworkMonitor { address }` MUST succeed for the admin, and for an authorised orchestrator only when the entry for `address` records that orchestrator as its `authorised_by`; it removes the entry. An authorised orchestrator naming an entry another orchestrator authorised MUST fail with `Unauthorized`, as MUST any sender that is neither the admin nor an authorised orchestrator. Naming an address with no entry MUST remain a no-op for the admin and for any authorised orchestrator. `RevokeAllNetworkMonitors` MUST be restricted to the admin (else `Unauthorized`) and MUST clear the entire agent map regardless of which orchestrator authorised each agent.

An orchestrator therefore manages only the agents it authorised, and removes its own fleet with one `RevokeNetworkMonitor` per address, which may travel in one transaction. Wholesale revocation is narrowed to the admin rather than rescoped to the sender's own agents, because a Nym node applies a successful message by what it means and skips a failed one: narrowing who may send a message leaves every node's view in step with the contract, whereas a `RevokeAllNetworkMonitors` that removed only the sender's agents would still make every node already running clear its whole set.

#### Scenario: An orchestrator revokes an agent it authorised
- **WHEN** an authorised orchestrator sends `RevokeNetworkMonitor` for a socket address whose entry it authorised
- **THEN** that agent entry is removed

#### Scenario: An orchestrator cannot revoke another orchestrator's agent
- **WHEN** an authorised orchestrator sends `RevokeNetworkMonitor` for a socket address whose entry another orchestrator authorised
- **THEN** the call fails with `Unauthorized` and the entry is unchanged

#### Scenario: The admin revokes any agent
- **WHEN** the admin sends `RevokeNetworkMonitor` for an existing agent socket address
- **THEN** that agent entry is removed, whichever orchestrator authorised it

#### Scenario: An orchestrator cannot revoke wholesale
- **WHEN** an authorised orchestrator sends `RevokeAllNetworkMonitors`
- **THEN** the call fails with `Unauthorized` and no agent entry is removed

#### Scenario: Wholesale revocation wipes every agent
- **WHEN** the admin sends `RevokeAllNetworkMonitors`
- **THEN** all agent entries are removed, whichever orchestrator authorised each

#### Scenario: An unrelated account cannot revoke agents
- **WHEN** an account that is neither the admin nor an orchestrator sends `RevokeNetworkMonitor` or `RevokeAllNetworkMonitors`
- **THEN** the call fails with `Unauthorized`

### Requirement: A revoked orchestrator loses all agent-management authority

Once an orchestrator's entry has been removed, that account MUST no longer be able to authorise agents, update an identity key, or revoke agents; such calls MUST fail with `NotAnOrchestrator` or `Unauthorized` as appropriate. Agent-management authority is derived solely from the presence of the caller's orchestrator entry, so revocation is immediate on the next call.

#### Scenario: A revoked orchestrator cannot authorise agents
- **WHEN** an orchestrator is revoked and then attempts `AuthoriseNetworkMonitor` or `UpdateOrchestratorIdentityKey`
- **THEN** the call fails with `NotAnOrchestrator`

### Requirement: The registry is read through four queries with no single-address membership lookup

The contract SHALL expose exactly four queries. `Admin {}` MUST return the current admin. `NetworkMonitorOrchestrators {}` MUST return all orchestrators ascending by address with NO pagination (the set is expected to stay small), each entry carrying its announced identity key and API URL when it has them. `NetworkMonitorAgents { start_next_after, limit }` MUST be paginated with a default limit of 100 and a hard maximum of 200; `start_next_after` MUST be an exclusive cursor and the response MUST carry a next-page cursor equal to the last returned agent's `mixnet_address`, or `None` when the page is empty. `AuditKeys {}` MUST return every audit key with when it was added, ascending by key with NO pagination (the set is expected to stay small), and no key while none is stored.

There MUST be no dedicated "is this address an authorised agent" query; a consumer answering that question MUST page through `NetworkMonitorAgents` (and typically cache the result). The agent primary key MUST order deterministically by socket address (IPv4 before IPv6, then by IP octets, then by port), and this ordering defines the pagination sequence.

#### Scenario: Orchestrators are returned unpaginated
- **WHEN** `NetworkMonitorOrchestrators {}` is queried
- **THEN** every orchestrator is returned in ascending address order in a single response

#### Scenario: Agents are paginated with a capped limit
- **WHEN** `NetworkMonitorAgents { start_next_after, limit }` is queried with a `limit` above 200
- **THEN** at most 200 agents are returned, starting strictly after the `start_next_after` cursor, with a next cursor equal to the last returned agent's socket address

#### Scenario: Membership is derived by paging
- **WHEN** a consumer needs to know whether a given socket address is authorised
- **THEN** it must page through `NetworkMonitorAgents`, because no single-address membership query exists

#### Scenario: An orchestrator's announced URL is read with its entry
- **WHEN** `NetworkMonitorOrchestrators {}` is queried after an orchestrator announced its API URL
- **THEN** that orchestrator's entry carries the URL, and an entry that never announced one carries none

### Requirement: The admin adds and removes audit keys one at a time, validated by shape only

`AddAuditKey { key }` and `RemoveAuditKey { key }` MUST be admin-only. `AddAuditKey` MUST validate `key` as base58 decoding to exactly 32 bytes (an ed25519 public key), failing with a dedicated error otherwise, and MUST NOT check its validity as a curve point on-chain; it MUST add the key to the set, recording when it was added, and MUST be a no-op for a key already in the set. `RemoveAuditKey` MUST remove the key from the set and MUST be a no-op for a key not in it. The contract MUST store nothing beside a key but the time it was added, and MUST place no limit on how many keys the set holds. `AuditKeys {}` MUST return every key in the set with when it was added, ascending by key, in one response with no pagination, and no key while the set is empty.

An audit key is a public key whose holder may read every orchestrator's audit routes, as `network-monitor-audit-access` specifies. The keys live here so that one admin transaction grants or withdraws a holder's access at every orchestrator and no operator can add a key of their own. There is a set rather than one key so that Nym and trusted community members each hold their own key and issue their own tokens, and so that one holder's access is withdrawn without touching anyone else's. Nothing names a key's holder, since the chain is public: who holds which key is the admin's own record. A key is rotated by adding the new one and removing the old one, which may travel in one transaction, and nothing keeps a removed key valid.

#### Scenario: A non-admin cannot add or remove an audit key
- **WHEN** an account that is not the admin, an authorised orchestrator included, sends `AddAuditKey` or `RemoveAuditKey`
- **THEN** the call fails with an admin authorisation error and the set is unchanged

#### Scenario: A malformed key is rejected on shape
- **WHEN** the admin adds a `key` that is not valid base58 or does not decode to exactly 32 bytes
- **THEN** the call fails and the set is unchanged

#### Scenario: Added keys are held side by side
- **WHEN** the admin adds a well-formed key while other keys are in the set
- **THEN** `AuditKeys {}` returns every one of them, each with when it was added

#### Scenario: Adding a key already in the set changes nothing
- **WHEN** the admin adds a key that is already in the set
- **THEN** the call succeeds and the key keeps the time it was first added

#### Scenario: Removing one key leaves the others
- **WHEN** the admin removes a key that is in the set
- **THEN** `AuditKeys {}` no longer returns it and returns every other key unchanged

#### Scenario: Removing a key not in the set is a no-op
- **WHEN** the admin removes a key that is not in the set
- **THEN** the call succeeds and the set is unchanged

#### Scenario: The set is empty until the admin adds a key
- **WHEN** `AuditKeys {}` is queried before any `AddAuditKey` has succeeded
- **THEN** it returns no key

### Requirement: Migration refreshes build information only

`MigrateMsg` MUST be an empty message. `migrate` MUST refresh build information and MUST guard against a downgrade or a wrong contract name via cw2 (`ensure_from_older_version`), and MUST perform no data migration. The `queued_migrations` module MUST contain no migration logic.

This MUST remain true across the addition of the optional agent identity key. That field is deliberately shaped so that no stored entry needs rewriting: an absent value deserialises as `None` under the new schema, and the existing upsert populates it as agents re-announce. A future contract change that cannot be expressed this way MUST add its logic to `queued_migrations` rather than relaxing this requirement silently.

It MUST likewise remain true across the addition of the orchestrator's optional `api_url` and of the audit keys. An orchestrator entry stored before the field existed deserialises with `api_url = None` and gains one when its orchestrator announces it, and the audit keys are a new map that is empty until the admin adds one. The narrowed agent authorisation and revocation rules read the `authorised_by` every agent entry already carries, so they need no rewrite either.

#### Scenario: Migration performs no data changes
- **WHEN** the contract is migrated to a newer version of the same contract
- **THEN** build information is refreshed, the cw2 version guard passes, and no stored orchestrator or agent data is altered

#### Scenario: Migration performs no data rewrite
- **WHEN** the contract is migrated to a version carrying the optional agent identity key
- **THEN** build information is refreshed, the cw2 version guard runs, and no agent entry is read or rewritten

#### Scenario: Pre-existing entries remain readable after the migration
- **WHEN** an agent entry stored before the migration is queried afterwards
- **THEN** it deserialises with no identity key and every other field unchanged

#### Scenario: An orchestrator entry predating the API URL remains readable
- **WHEN** an orchestrator entry stored before the migration is queried afterwards
- **THEN** it deserialises with no `api_url` and every other field unchanged, and `AuditKeys {}` returns no key

### Requirement: Schema evolution MUST remain parseable by un-upgraded consumers

The contract's message and response types SHALL only ever be extended in ways that an un-upgraded third-party consumer can still parse. Concretely: a new field on an existing `ExecuteMsg` variant, or on a stored type carried in a query response, is PERMITTED and MUST be optional; introducing a NEW `ExecuteMsg` variant, or changing the type of an existing field, MUST be treated as a breaking fleet change and MUST NOT be used to deliver behaviour that un-upgraded nodes are required to keep observing.

The reason is asymmetric failure. Contract types use `cw_serde`, which does NOT set `deny_unknown_fields`, so a consumer compiled against an older schema silently ignores an unknown field on a variant it recognises and continues to apply the message. A consumer that meets an unrecognised variant, or a field whose type no longer matches, fails deserialisation instead; a Nym node's contract event handler treats that failure as non-fatal, logs that the schema may have changed, and continues processing later blocks. The observable result is not a loud error but a node that has silently stopped learning about agent authorisations and revocations, keeping a stale replay bypass for a revoked address indefinitely.

A change that genuinely requires a new or retyped variant MUST therefore be staged: add the new form alongside the old, wait for the node fleet to carry it, and only then retire the old form.

`UpdateOrchestratorApiUrl`, `AddAuditKey` and `RemoveAuditKey` are new variants within this rule: no node acts on any of them, so nothing a node is required to observe travels in them. An un-upgraded node that meets one fails to deserialise that message alone, logs that the schema may have changed, and applies every other message as before, its agent set unaffected.

#### Scenario: An added optional field does not disturb an un-upgraded node
- **WHEN** an orchestrator sends `AuthoriseNetworkMonitor` carrying a field that a node's compiled schema does not know
- **THEN** that node parses the message, ignores the unknown field, and still authorises the agent

#### Scenario: A new variant would silently strand an un-upgraded node
- **WHEN** a hypothetical new `ExecuteMsg` variant is used to authorise or revoke an agent
- **THEN** an un-upgraded node fails to deserialise it, logs that the schema may have changed, continues with later blocks, and never applies the authorisation or revocation

#### Scenario: A new variant no node acts on costs an un-upgraded node a log line
- **WHEN** an orchestrator sends `UpdateOrchestratorApiUrl`, or the admin sends `AddAuditKey` or `RemoveAuditKey`, while a node's compiled schema knows none of them
- **THEN** that node logs that the schema may have changed and its authorised-agent set is exactly what it would have been had it parsed the message

