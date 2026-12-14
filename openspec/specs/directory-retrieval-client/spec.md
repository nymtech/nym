# directory-retrieval-client Specification

## Purpose

TBD - created by archiving change directory-retrieval-client. Update Purpose after archive.
## Requirements
### Requirement: NYM-REQ-00084 — Verifiable whole-directory retrieval
The client SHALL retrieve the complete set of directory entries and, before returning them, verify that the set equals the entry set committed by the on-chain LtHash digest at a single block height. On any verification failure it MUST return an error and MUST NOT return partial or unverified entries as if verified.

#### Scenario: Successful verified retrieval
- **WHEN** the client reads the digest and all entries at height `H` and the locally recomputed digest equals the proven digest
- **THEN** it returns the entries together with `H` and the verified digest

#### Scenario: Tampered entry is rejected
- **WHEN** any returned entry differs from what the digest at `H` commits (so the recomputed digest does not match)
- **THEN** the client returns a verification error and no entries

### Requirement: NYM-REQ-00085 — Single-block-height read consistency
Every read that feeds one verification - the digest proof and every paginated `AllEntries` page - MUST be executed at one fixed block height `H`. The client MUST NOT combine entries read at different heights into a single verification.

#### Scenario: Pagination is pinned to one height
- **WHEN** `AllEntries` spans multiple pages
- **THEN** every page request is issued at `height = H`, the same height as the digest proof

#### Scenario: A concurrent write does not corrupt the result
- **WHEN** a write is committed at a height later than `H` while pagination is in progress
- **THEN** because all pages are read at `H`, the returned set still matches the digest committed at `H`

### Requirement: NYM-REQ-00086 — Digest integrity proof against the app hash
In proven mode the trusted digest SHALL be established by an ICS23 membership or non-membership proof of the raw digest storage item, verified against the block `app_hash` for height `H` (read from `header[H+1]`); a proven-absent item (a contract with no digest yet) SHALL resolve to the empty accumulator. A proof that does not verify against that `app_hash` MUST cause rejection.

#### Scenario: Valid proof yields a trusted digest
- **WHEN** the ICS23 proof of the digest item verifies against the `app_hash` for `H`
- **THEN** the proven digest value is treated as trusted for `H`

#### Scenario: Forged or non-verifying proof is rejected
- **WHEN** the ICS23 proof does not verify against the `app_hash` for `H`
- **THEN** the client returns a verification error and does not treat the digest as trusted

#### Scenario: Wrong-height app hash is rejected
- **WHEN** the proof is checked against an `app_hash` from a height other than the one committing `H`
- **THEN** verification fails

### Requirement: NYM-REQ-00087 — Local digest recomputation
The client SHALL recompute the digest locally from the retrieved entries using the same canonical leaf encoding the contract uses, and SHALL accept the set only if the recomputed 32-byte digest exactly equals the proven digest.

#### Scenario: Recomputation matches the proven digest
- **WHEN** the LtHash recomputed over all retrieved entries equals the proven digest
- **THEN** the set is accepted as complete and untampered

#### Scenario: Recomputation differs from the proven digest
- **WHEN** the recomputed digest differs from the proven digest
- **THEN** the set is rejected

### Requirement: NYM-REQ-00088 — Pluggable trust anchor
The trusted digest SHALL be produced by a trust-anchor abstraction, and the retrieval and verification core SHALL be independent of which anchor produced it, so alternative anchors (a nym-api quorum, a full light client) can be added later without changing the verify core. That abstraction SHALL be the domain-neutral `TrustAnchor` trait provided by `nym-contract-anchor` (formerly `DirectoryTrustAnchor`, defined in this crate), and `nym-directory-client` SHALL re-export it so its own public surface does not move for existing callers.

#### Scenario: Verify core is anchor-independent
- **WHEN** the verify core is given any anchor that yields a trusted digest at `H`
- **THEN** retrieval, recomputation, and comparison proceed identically regardless of anchor implementation

#### Scenario: Existing callers are unaffected by the move
- **WHEN** a caller that named `nym_directory_client::DirectoryTrustAnchor` is updated only for the rename to `TrustAnchor`
- **THEN** it compiles against the re-export without adding a direct dependency on `nym-contract-anchor`

### Requirement: NYM-REQ-00089 — Node entry signature verification
For each node entry the client SHALL verify the stored ed25519 signature over `node_signing_payload(node_id, label, sequence, data)` against the node's identity key obtained from the mixnet bond. An entry whose signature does not verify MUST be surfaced as unauthenticated and MUST NOT be presented as node-authored.

#### Scenario: Valid node signature
- **WHEN** a node entry's signature verifies against the bonded node's identity key
- **THEN** the entry is marked as verified node-authored

#### Scenario: Invalid node signature
- **WHEN** a node entry's signature does not verify
- **THEN** the entry is flagged as unauthenticated rather than accepted as node-authored

#### Scenario: Curated entries are not signature-checked
- **WHEN** an entry is a curated entry
- **THEN** no per-entry node signature is required or checked (its authority is the contract admin)

### Requirement: NYM-REQ-00090 — Trust-tier classification
The client SHALL classify each verified entry by trust tier: node self-authored (signature-verified against the bonded node's identity key) versus admin-curated (authored by the contract admin, with no per-entry signature).

#### Scenario: Entries are labeled by tier
- **WHEN** the returned set contains both node and curated entries
- **THEN** each entry is labeled with its trust tier

### Requirement: NYM-REQ-00091 — Single-entry verified read
The client SHALL support retrieving and verifying a single entry - a node entry `(node_id, label)` or a curated entry `(key)` - via an ICS23 proof of that entry's raw storage key against the `app_hash` at `H` (obtained from the trust anchor, not re-fetched from the RPC serving the proof), decoding the value with the entry value codec. Presence versus absence MUST be decided by the proof (a membership proof versus a non-existence proof), not by whether the read value is empty. A node entry's signature is additionally checked against the bonded node's identity key; a curated entry carries no per-entry signature (its authority is the contract admin), so a verified membership proof is itself the authentication.

#### Scenario: Present node entry is proven
- **WHEN** the membership proof for a node entry's raw key verifies against the `app_hash` for `H`
- **THEN** the decoded entry is returned, with its signature-verification status against the bonded node's identity key

#### Scenario: Present curated entry is proven
- **WHEN** the membership proof for a curated entry's raw key verifies against the `app_hash` for `H`
- **THEN** the decoded curated payload is returned (no per-entry signature is required)

#### Scenario: Entry not present
- **WHEN** the entry does not exist at `H`
- **THEN** a verified non-existence proof causes the client to report it as absent, distinct from a verification failure

### Requirement: NYM-REQ-00092 — Partial publication is not tamper
The client SHALL verify over exactly the entry set the digest commits and MUST NOT treat bonded nodes that have not published entries as a verification failure.

#### Scenario: Some bonded nodes have not published
- **WHEN** only a subset of bonded nodes has entries in the directory at `H`
- **THEN** verification over that committed subset still succeeds

### Requirement: NYM-REQ-00093 — Fail closed on missing chain state
When the RPC cannot supply the block header / `app_hash`, or the retained state needed to prove the digest at `H`, the client MUST return a typed error and MUST NOT return unverified entries as if verified. The error variants covering anchoring and proving SHALL be owned by `nym-contract-anchor`, and the client SHALL return the anchor crate's shared verification error, which wraps them, rather than defining an error type of its own.

#### Scenario: State at H is unavailable
- **WHEN** the required state or header for `H` is pruned or otherwise unavailable from the RPC
- **THEN** the client returns a typed error and returns no unverified data

#### Scenario: Anchor failures keep their specific cause
- **WHEN** a verified read fails inside the anchor rather than inside directory-specific logic
- **THEN** the shared verification error wraps the core anchor error, preserving which anchoring step failed

### Requirement: NYM-REQ-00094 — Light-client anchor for production use
When compiled with the `light-client` feature on `nym-contract-anchor`, that crate SHALL provide `LightClientAnchor` as a `ChainAnchor` implementation that verifies block headers via the Tendermint light-client protocol before returning `trusted_app_hash`; a `ContractAnchor` over it is the `TrustAnchor` a client takes. Production deployments SHOULD use a light-client chain anchor instead of `ProvenChainAnchor`, which remains available for local-dev and test contexts. The checkpoint that seeds the anchor SHALL be obtained from the checkpoint-bootstrap layer (a root-signed datum from a hardcoded or well-known source, verified against the root key), rather than requiring the caller to supply a checkpoint out-of-band.

#### Scenario: A light-client contract anchor satisfies TrustAnchor
- **WHEN** `DirectoryClient` is constructed with a `ContractAnchor` over a `LightClientAnchor`
- **THEN** `verified_directory` and `verified_node_entry`/`verified_curated_entry` behave identically to the proven path, with the sole difference that `trusted_app_hash` additionally verifies validator-set signatures before returning

#### Scenario: Production anchor is bootstrapped from a root-signed checkpoint
- **WHEN** a production client constructs a `LightClientAnchor`
- **THEN** the seed checkpoint is loaded and verified via the checkpoint-bootstrap layer, so no manually supplied checkpoint is required

#### Scenario: ProvenChainAnchor remains available
- **WHEN** `nym-contract-anchor` is compiled without the `light-client` feature
- **THEN** `ProvenChainAnchor` is available and `LightClientAnchor` is not

### Requirement: NYM-REQ-00095 — Attested anchor for keyless bootstrap
`nym-contract-anchor` SHALL provide `AttestedTrustAnchor` as a `TrustAnchor` implementation that establishes the trusted `app_hash`, contract digest, and node-identity binding from a K-of-N quorum of configured nym-api identity keys, requiring no root key and no light-client checkpoint. It SHALL ship with a small, overridable default trust root. Deployments that cannot yet provision a light-client checkpoint MAY use it; contract anchors over `ProvenChainAnchor` and `LightClientAnchor` remain available and unchanged.

#### Scenario: AttestedTrustAnchor satisfies TrustAnchor
- **WHEN** `DirectoryClient` is constructed with an `AttestedTrustAnchor`
- **THEN** `verified_directory` and `verified_node_entry` / `verified_curated_entry` behave identically to the other anchors, with the sole difference that `trusted_app_hash` and `trusted_digest` are sourced from a signed-snapshot quorum instead of an RPC header or a light-client verification

#### Scenario: Whole-directory recompute still guards the attested digest
- **WHEN** `verified_directory(H)` runs against an `AttestedTrustAnchor` and the locally recomputed accumulator over the fetched entries does not equal the quorum-attested accumulator
- **THEN** the client returns a `DigestMismatch` error and no entries, so a false attested digest fails closed rather than being accepted

#### Scenario: Single-entry reads remain ICS23-proven
- **WHEN** `verified_node_entry` or `verified_curated_entry` is called against an `AttestedTrustAnchor`
- **THEN** the entry is still verified by an ICS23 membership proof against the quorum-attested `app_hash`, preserving the trustless per-entry path

### Requirement: NYM-REQ-00096 — Whole-directory retrieval without a chain RPC connection
When the configured anchor's trusted snapshot carries a node-identities hash (today, only `AttestedTrustAnchor`), the crate SHALL provide a way to verify a whole-directory fetch - entries and node identities alike - using only locally recomputed hashes, with no `CosmWasmClient` / chain RPC connection required. That path SHALL be the anchor crate's shared offline read, which takes the whole quorum-agreed snapshot, with a `VerifiedDirectory` built from its result. The existing RPC-backed `DirectoryClient::verified_directory` path SHALL remain available for all anchors and fetch exactly as before.

#### Scenario: Directory verified from data sourced without any chain connection
- **WHEN** a caller supplies directory entries and a node-identity mapping obtained from any source (not a chain RPC connection) alongside an `AttestedTrustAnchor`'s trusted snapshot for height `H`
- **THEN** the crate verifies both the entries (against the accumulator) and the node-identity mapping (against the node-identities hash) by local recompute alone, and returns the same `VerifiedDirectory` shape as the RPC-backed path

#### Scenario: Decoupled verification fails closed without a node-identities hash
- **WHEN** a caller holds a trusted snapshot that carries no node-identities hash (e.g. from a `ContractAnchor` over `ProvenChainAnchor` or `LightClientAnchor`)
- **THEN** the decoupled verification path cannot be invoked, because it takes a quorum-agreed snapshot, which always carries the hash, so authorship verification is never skipped silently

#### Scenario: Existing RPC-backed retrieval is unaffected
- **WHEN** `DirectoryClient::verified_directory` is called as before, with any anchor
- **THEN** it fetches entries and node identities via the client's own chain connection exactly as it did previously, reporting failures through the shared verification error

### Requirement: NYM-REQ-00097 — HTTP attestation source

The crate SHALL provide a concrete HTTP `AttestationSource` that fetches signed snapshots from a nym-api producer over HTTP, so `AttestedTrustAnchor` can reach quorum against real producers rather than only a mock. It SHALL fetch the producer's latest signed snapshot and a signed snapshot at a specific height, deserialize them into the canonical `SignedDigestSnapshot`, and report its configured source identity. Transport or decode failures SHALL surface as a typed error rather than being silently treated as an absent snapshot.

#### Scenario: Anchor reaches quorum over HTTP sources

- **WHEN** an `AttestedTrustAnchor` is configured with HTTP attestation sources pointing at K trusted producers that agree on a snapshot
- **THEN** the anchor fetches their signed snapshots over HTTP and reaches quorum exactly as it does with in-memory sources

#### Scenario: Transport failure is typed

- **WHEN** a producer is unreachable or returns undecodable data
- **THEN** the source returns a typed transport error, distinct from a validly-signed absent-snapshot response, and the anchor treats it as a non-answer rather than a false result

### Requirement: NYM-REQ-00098 — Signed subset quorum retrieval

The crate SHALL provide a client path to retrieve a canonical subset under quorum trust: reach a K-of-N quorum of trusted signers on a subset's committed hash (`SignedSubsetDigest`) at a height, then fetch the subset data (`AttestedSubset<T>`) from a single source and accept it only if the locally recomputed hash over its canonical bytes equals both the fetched digest's hash and the quorum-agreed hash. A `SignedSubsetDigest` embedded in a fetched `AttestedSubset<T>` SHALL count as at most one quorum candidate, with no elevated trust for being the data-serving source. Any mismatch SHALL fail closed.

#### Scenario: Subset accepted under quorum with data from one source

- **WHEN** K distinct trusted signers agree on a subset's hash at height `H` and the client fetches the subset data from one source whose canonical bytes recompute to that hash
- **THEN** the client returns the subset data

#### Scenario: Tampered or sub-quorum subset rejected

- **WHEN** the fetched subset data does not recompute to the quorum-agreed hash, or fewer than K distinct trusted signers agree on any single hash
- **THEN** the client returns an error and no subset data

### Requirement: NYM-REQ-00099 — Whole-directory retrieval from a nym-api

The crate SHALL provide a way to fetch a whole directory (entries and the node-identity mapping) from a nym-api producer over HTTP and verify it, with no chain RPC connection, against an `AttestedTrustAnchor`'s quorum-attested `accumulator` and `node_identities_hash` for that height (via the existing offline verification path). This SHALL use the values committed by the snapshot rather than the generic subset mechanism.

#### Scenario: No-RPC client verifies a directory fetched from a nym-api

- **WHEN** a client fetches the full directory at a retained height `H` from a nym-api producer and holds the `AttestedTrustAnchor`'s quorum-attested snapshot for `H`
- **THEN** it verifies the entries against the `accumulator` and the node identities against the `node_identities_hash` by local recompute alone, returning the same `VerifiedDirectory` shape as the RPC-backed path

#### Scenario: Mismatch fails closed

- **WHEN** the directory fetched from the nym-api does not recompute to the attested `accumulator` (or the node identities do not match the attested hash)
- **THEN** the client returns a verification error and no directory

