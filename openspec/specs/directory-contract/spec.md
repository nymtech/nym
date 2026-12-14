# directory-contract Specification

## Purpose

The directory contract is the on-chain source of truth for nym-node configuration, flipping distribution from per-node HTTP pulls to a push model: each nym-node pushes its ed25519-signed configuration (public keys, addresses, roles, and other categories) to the contract and consumers read it from chain instead of querying every node directly. Node entries are keyed by `(node_id, label)` and stored as opaque bytes, so the contract is schema-agnostic about the payload; writes are authorized by the node's mixnet identity key and ordered by a per-node gap-free sequence for replay protection. A second, admin-managed `curated` entry class holds well-known or override entities that are not bonded nodes. The contract maintains an O(1) incremental LtHash multiset digest over all entries so a whole-directory read can be recomputed and verified against the on-chain digest. Scope is the contract itself; the off-chain retrieval and verification client is a separate capability.

## Requirements
### Requirement: NYM-REQ-00060 — Separate entry classes
The contract SHALL partition stored entries into distinct classes (initially `node` entries and `curated` entries) held in separate stores, with a class tag forming part of the digest leaf. The set of classes SHALL be extensible to future entry types. Keys from different classes SHALL NOT collide, and the contract SHALL route write authorization by class.

#### Scenario: Cross-class keys do not collide
- **WHEN** a node entry and a curated entry have key parts that would otherwise coincide
- **THEN** they remain distinct entries with distinct storage keys and distinct digest leaves

#### Scenario: Authorization routed by class
- **WHEN** a write targets the node class versus the curated class
- **THEN** the contract applies identity-key-signature authorization for node entries and admin authorization for curated entries

### Requirement: NYM-REQ-00061 — Node configuration entries
The contract SHALL store node-published configuration as opaque bytes keyed by `(node_id, label)` within the node store, where each entry records the data, the block height it was last updated, the `sequence` it was signed at, and the authoring ed25519 signature. The contract SHALL NOT interpret the byte payload. Node `data` SHALL be non-empty: an empty-data write is rejected. This keeps a set signature (over non-empty `data`) disjoint from a delete signature (which signs the canonical payload with empty `data`), so neither can be replayed as the other without a separate operation tag.

#### Scenario: Node publishes an entry
- **WHEN** a transaction carries data for `(node_id, label)` with a valid ed25519 signature over `node_id || label || sequence || data` by the node's identity key, the node is bonded and not unbonding, `label` is allowed, and `data` is within the label's `max_size`
- **THEN** the contract stores `{ data, updated_at_height = current height, sequence, signature }`, advances the node's expected sequence, updates the global digest, and the entry is returned verbatim by a later query

#### Scenario: Empty data rejected
- **WHEN** a node write carries empty `data`
- **THEN** the contract rejects it and makes no state change

#### Scenario: Opaque payload preserved
- **WHEN** a node publishes arbitrary bytes under an allowed label
- **THEN** the contract stores and returns the exact bytes without parsing or validating their schema

### Requirement: NYM-REQ-00062 — Identity-key write authorization
A write or self-delete SHALL be authorized solely by an ed25519 signature from the node's identity key (fetched from the mixnet bond and base58-decoded to 32 bytes), independent of the transaction sender. The contract SHALL reject the operation if the signature does not verify.

#### Scenario: Valid signature from any relayer
- **WHEN** any account submits a node's correctly-signed write
- **THEN** the contract accepts it regardless of who sent the transaction

#### Scenario: Invalid signature rejected
- **WHEN** a write carries a signature that does not verify against the node's identity key
- **THEN** the contract rejects it and makes no state change

### Requirement: NYM-REQ-00063 — Per-node replay protection
The contract SHALL maintain a per-`node_id` expected next sequence (gap-free) and SHALL reject any write or delete whose signed sequence does not exactly equal it. The expected sequence SHALL advance by one only on a successful operation, so a rejected operation does not consume a sequence. The signed payload SHALL bind `node_id`, `label`, and `sequence` so a signature cannot be replayed or moved to another slot. The expected sequence SHALL persist independently of whether any entry currently exists.

#### Scenario: Non-matching sequence rejected
- **WHEN** a write carries a sequence that is not exactly the node's expected next sequence (whether lower or higher)
- **THEN** the contract rejects it

#### Scenario: Replay after delete rejected
- **WHEN** a node deletes an entry and an old signed write for that slot (carrying an already-used sequence) is replayed
- **THEN** the contract rejects it because the sequence no longer matches the expected value

### Requirement: NYM-REQ-00064 — Bonded-and-not-unbonding precondition
The contract SHALL accept node writes and self-deletes only when the node is bonded and not unbonding, as reported by the mixnet contract.

#### Scenario: Unbonding node rejected
- **WHEN** a node that has begun unbonding submits a write
- **THEN** the contract rejects it

#### Scenario: Unknown node rejected
- **WHEN** a write references a `node_id` with no mixnet bond
- **THEN** the contract rejects it

### Requirement: NYM-REQ-00065 — Node self-deletion
A node SHALL be able to delete its own entry via a signed, sequence-advancing operation, and the deletion SHALL update the global digest. The deletion SHALL be authorised by a signature over the canonical payload with empty `data`; combined with the non-empty-data rule on writes, this keeps the set and delete signature spaces disjoint. The operation SHALL advance the node's sequence even when the targeted entry does not exist, so a delete signature cannot be replayed.

#### Scenario: Entry deleted and digest updated
- **WHEN** a node submits a valid signed delete for `(node_id, label)`
- **THEN** the contract removes the entry, advances the sequence, and subtracts the entry's leaf from the global digest

### Requirement: NYM-REQ-00066 — Admin-managed label whitelist
The contract SHALL store the set of allowed labels with a per-label maximum byte size, mutable only by the admin. A label `max_size` SHALL NOT exceed the contract hard ceiling of 128 KiB. Writes under a label not in the set SHALL be rejected. Removing a label SHALL be non-destructive.

#### Scenario: Admin adds a label
- **WHEN** the admin adds a label with a `max_size` at or below 128 KiB
- **THEN** subsequent writes under that label are accepted up to that size

#### Scenario: Oversized max_size rejected
- **WHEN** the admin tries to set a label `max_size` above 128 KiB
- **THEN** the contract rejects the operation

#### Scenario: Non-admin label change rejected
- **WHEN** a non-admin account tries to add, change, or remove a label
- **THEN** the contract rejects it

#### Scenario: Non-destructive removal
- **WHEN** the admin removes a label that has existing entries
- **THEN** new writes under that label are rejected, but the existing entries remain readable and counted in the digest

### Requirement: NYM-REQ-00067 — Per-entry size enforcement
The contract SHALL reject a write whose `data` length exceeds the `max_size` configured for its label.

#### Scenario: Oversized data rejected
- **WHEN** a node writes data larger than its label's `max_size`
- **THEN** the contract rejects the write

### Requirement: NYM-REQ-00068 — Curated entries
The contract SHALL store admin-managed curated entries keyed by a single admin-chosen path string within the curated store over opaque bytes, writable and removable only by the admin, and SHALL fold them into the same global digest as node entries. The contract SHALL impose no further structure on the curated key (the admin chooses a sensible path).

#### Scenario: Admin sets a curated entry
- **WHEN** the admin sets a curated entry (for example a nym-api identity key)
- **THEN** the contract stores it, updates the global digest, and it is queryable

#### Scenario: Non-admin curated write rejected
- **WHEN** a non-admin account tries to set or remove a curated entry
- **THEN** the contract rejects it

### Requirement: NYM-REQ-00069 — Global integrity digest
The contract SHALL maintain a single global incremental multiset digest (LtHash) over all entries (node and curated), updated on every write and delete using a secure (non-linear) multiset hash. Each leaf SHALL be led by the class tag byte and fully length-frame its variable components so neither cross-class nor intra-class entries can collide: a node leaf commits `(node_id, label, data, signature, sequence)` and a curated leaf commits `(key, data)`; `updated_at_height` SHALL NOT be committed. The leaf encoding SHALL be independent of how each store lays out its on-chain key, so the contract and an off-chain client derive identical leaves. Recomputing the digest over the full set of stored entries SHALL equal the stored digest.

#### Scenario: Digest updated on write
- **WHEN** an entry is added, changed, or removed
- **THEN** the global digest reflects the change by subtracting the old leaf and adding the new leaf

#### Scenario: Digest matches recomputation
- **WHEN** a consumer enumerates all entries and recomputes the multiset hash over their canonical leaves
- **THEN** the result equals the digest stored in contract state

#### Scenario: Re-publishing advances the leaf
- **WHEN** a node re-publishes an entry (even with byte-identical `data`) using its next sequence and a fresh signature
- **THEN** the new leaf differs from the old (the committed `signature` and `sequence` changed) and the digest reflects the delta

### Requirement: NYM-REQ-00070 — Mixnet unbond callback cleanup
The contract SHALL expose an `OnNymNodeUnbond { node_id }` handler callable only by the configured mixnet contract; it SHALL delete all of that node's entries and update the digest, without unbounded iteration.

#### Scenario: Mixnet callback clears a node
- **WHEN** the configured mixnet contract invokes `OnNymNodeUnbond` for a node that has entries
- **THEN** the contract deletes that node's entries and subtracts their leaves from the global digest

#### Scenario: Unauthorized caller rejected
- **WHEN** any account other than the configured mixnet contract invokes `OnNymNodeUnbond`
- **THEN** the contract rejects it with an unauthorized-callback error

### Requirement: NYM-REQ-00071 — Directory queries
The contract SHALL provide queries for the admin, a single node entry, a single curated entry (by its key string), all entries of a node, a paginated enumeration of all curated entries, a paginated enumeration of all entries across both classes, the global digest, a node's current sequence, and the label whitelist. Provable reads SHALL be available via raw store reads of the digest item and of individual entries at their deterministic keys.

#### Scenario: Enumerate the whole directory
- **WHEN** a consumer calls the paginated `all_entries` query
- **THEN** the contract returns all entries deterministically across pages (node entries first, then curated), which suffices to recompute the order-independent multiset digest

#### Scenario: Query a node's sequence
- **WHEN** a relayer queries a node's current sequence
- **THEN** the contract returns the expected next sequence so the next signed write can use exactly that value


### Requirement: NYM-REQ-00072 — Snapshot cadence parameter

The contract SHALL store a `snapshot_interval` (a positive number of blocks) set at instantiate and mutable only by the admin, and SHALL expose it via a query. It dictates the heights at which attestation producers snapshot the directory, so independent producers converge on identical snapshot heights. The interval SHALL be stored as a plain configuration item: it SHALL NOT be committed into the global integrity digest, SHALL NOT form or alter any digest leaf, and SHALL NOT affect entry storage. Setting or updating it SHALL leave the global digest unchanged. An interval of zero SHALL be rejected.

#### Scenario: Interval set at instantiate

- **WHEN** the contract is instantiated with a positive `snapshot_interval`
- **THEN** the interval is stored and returned by its query, and the global digest is unaffected

#### Scenario: Admin updates the interval

- **WHEN** the admin submits an update to the snapshot interval with a positive value
- **THEN** the stored interval changes to the new value and the global digest is unchanged

#### Scenario: Non-admin update rejected

- **WHEN** a non-admin account attempts to update the snapshot interval
- **THEN** the contract rejects the message and the interval is unchanged

#### Scenario: Zero interval rejected

- **WHEN** an interval of zero is supplied at instantiate or in an update
- **THEN** the contract rejects it

#### Scenario: Interval is not part of the digest

- **WHEN** the snapshot interval is set or updated
- **THEN** recomputing the global digest over the full set of stored entries still equals the stored digest (the interval contributes no leaf)
