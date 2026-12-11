# nym-swizzle-zcash Specification

> Synced on archive (2026-08-14) from changes `add-nym-swizzle-zcash-crate` and `address-nym-swizzle-pr-review`.

## Purpose

Zcash-specific traffic-shaping built on nym-swizzle: quantized sync-range emission with checkpoint collision, cover-block classification, deterministic sync execution over a transport slot, and decoupled, persistable broadcast scheduling with fire-time transaction building.

## Requirements

### Requirement: NYM-REQ-00452 — Quantized sync-range emission

The crate SHALL provide a pure quantization function that maps a queued half-open scan range `[a, b)` and the public chain tip to an emitted range `[a', b')` on a network-wide grid: the spacing `S` MUST be the smallest rung of the ladder `S_j = 144 * 2^j` that is `>= b - a`, clamped to a minimum of `S_floor = 1152`; the emitted start MUST be `a' = S * floor(a / S)`; the emitted end MUST be `b' = min(S * ceil(b / S), tip + 1)` (the tip itself is always includable since it is public). The constants (shard size 144, floor 1152) MUST be exposed as named public constants and MUST NOT be configurable knobs on the standard path (a custom floor is a fingerprint). Because the quantization rule is network-wide by construction, the range-reading convention MUST be pinned: ranges are half-open and the ladder is selected by half-open length, with tests fixing the boundary cases at rung multiples (a 1152-block range takes `S = 1152`, a 1153-block range takes `S = 2304`); and `S_floor` MUST be verified (at compile time or by test) to sit on the `144 * 2^j` ladder — shard divisibility alone does not guarantee the nesting.

#### Scenario: Start rounds down and end rounds up to the grid
- **WHEN** a queued range `[a, b)` is quantized with a tip far above `b`
- **THEN** the emitted start is the greatest multiple of `S` that is `<= a`, the emitted end is the least multiple of `S` that is `>= b`, and `S` is the smallest ladder rung `max(1152, 144·2^j) >= b − a`

#### Scenario: Emitted end never exceeds the tip
- **WHEN** rounding the end up to the grid would pass the chain tip
- **THEN** the emitted end is capped at the tip, and a queued range ending at the tip emits an end at the tip

#### Scenario: Identical requests for clients in the same grid cell
- **WHEN** two wallets with different resume points inside the same grid cell quantize their catch-up ranges at the same tip
- **THEN** both produce byte-identical emitted ranges

#### Scenario: Half-open convention pinned at rung boundaries
- **WHEN** a queued range is exactly one rung long (e.g. 1152 or 2304 blocks, half-open)
- **THEN** the spacing equals that rung, one more block selects the next rung, and a wallet exactly 1152 blocks behind the tip (a 1153-block half-open catch-up) takes `S = 2304` — an implementation reading the rule inclusively would diverge here and partition the collision sets

#### Scenario: Floor stays on the ladder family
- **WHEN** the crate is compiled
- **THEN** `S_floor` is asserted to be a power-of-two multiple of the shard, so the doubling ladder keeps nesting with the ZIP 318 anchor grid

### Requirement: NYM-REQ-00453 — Verify-window handling

Quantization SHALL accept a range kind distinguishing normal scan ranges from the reorg-verify range. For a sync with a resume point `a`, the crate MUST NOT emit any separate request for the verify range (the `VERIFY_LOOKAHEAD = 10` blocks below `a`); instead it MUST enforce `a - a' >= VERIFY_LOOKAHEAD` on the emitted catch-up range, widening the start by exactly one grid cell (`a' = a' - S`) when the condition fails. The sync driver MUST run the wallet's hash comparison on the verify-window blocks as their request arrives and MUST NOT report the sync as committable until the comparison passes.

#### Scenario: Resume point too close to a grid boundary widens by one cell
- **WHEN** a resume point lies fewer than 10 blocks above the grid-rounded start
- **THEN** the emitted start moves down by one full grid spacing so the verify window is inside the emitted range

#### Scenario: Commit withheld until verify passes
- **WHEN** all requests of a sync have been fetched but the verify-window hash comparison has not yet been answered
- **THEN** the sync outcome is not reported as committed, and it is reported as committed only after the wallet's comparison confirms the stored hashes match

#### Scenario: Hash mismatch surfaces a reorg
- **WHEN** the wallet's verify-window comparison reports a mismatch
- **THEN** the sync resolves with a reorg-detected outcome so the wallet can rewind and requeue exactly as its SDK does today

### Requirement: NYM-REQ-00454 — Cover-block classification

The crate SHALL classify every delivered block height relative to the quantized range so the wallet applies the correct rule: heights below the requested start (outside the verify window) are cover and MUST be marked for discard without re-scanning or duplicate note insertion; heights in the verify window are marked for hash comparison; heights inside the requested range are marked for normal scanning; heights above the requested end (grid cover) are marked for dedupe-then-scan since they may be new.

#### Scenario: Cover below the requested start is discarded
- **WHEN** a delivered height is below the wallet's true resume point and outside the verify window
- **THEN** it is classified as cover-below, signalling discard without scanning

#### Scenario: Cover above the requested end is scanned after dedupe
- **WHEN** a delivered height is at or above the wallet's queued end but inside the emitted range
- **THEN** it is classified as cover-above, signalling dedupe against scan state and scanning of what is new

### Requirement: NYM-REQ-00455 — Deterministic sync execution with a transport slot

The crate SHALL define a `BlockSource` trait as the wallet author's slot for their own lightwalletd transport, taking a half-open height range and returning height-tagged, otherwise-opaque blocks (the block type is generic; the crate performs no network I/O). The sync driver SHALL put the emitted range on the wire deterministically: split at network-uniform, `S_floor`-aligned boundaries, issued in ascending order, disjoint and gapless, with no random sizes, no overlap, and no shuffling — randomization among wallets that already emit an identical union buys nothing against the lightwalletd adversary, costs bandwidth, and per-wallet variation would itself be a distinguishing dimension. Every block SHALL be delivered to the wallet together with its classification.

#### Scenario: Wallet author plugs in their own transport
- **WHEN** a wallet author implements `BlockSource` for their gRPC client and runs a sync
- **THEN** every network request is made through their implementation, with request boundaries chosen by the crate (quantized range, grid-aligned split)

#### Scenario: Requests cover exactly the emitted range
- **WHEN** a sync executes over an emitted range
- **THEN** the requests are ascending, disjoint `S_floor`-aligned cells (the last shorter only when tip-capped) whose union equals the emitted range — no gaps, no spill, no re-fetched blocks

#### Scenario: Identical wallet states emit identical requests
- **WHEN** two syncs run from the same queued range and tip
- **THEN** they issue byte-identical requests in identical order, with no randomness involved

### Requirement: NYM-REQ-00456 — Decoupled broadcast scheduling with persistable plans

The crate SHALL provide a broadcast scheduler that samples a delay from an exponential distribution with mean 144 blocks, rejection-resampled (never clamped) above 576 blocks (standard profile), or mean 24 blocks with a proportional cap (fast profile). Scheduling SHALL be two-phase: `schedule()` samples the delay exactly once and returns a plain-old-data plan with public primitive fields that the wallet can persist; resuming a plan waits only the remaining delay (the wallet supplies elapsed time) and MUST NOT resample. Serde-derived serialization SHALL be available by default via a `serde` cargo feature that is on by default and can be disabled (`default-features = false`); persistence MUST NOT require it — the plan's fields remain public primitives.

#### Scenario: Delay sampled once, restart-safe
- **WHEN** a wallet schedules a broadcast, persists the plan, restarts, and resumes with the elapsed time
- **THEN** the broadcast fires after the originally sampled delay in total, with no resampling on resume

#### Scenario: Samples respect the profile bounds
- **WHEN** many delays are sampled from the standard profile
- **THEN** every sample is at most 576 blocks' worth of time, and the empirical mean approximates 144 blocks' worth (rejection-resampling, no boundary accumulation)

#### Scenario: Plans serialize out of the box
- **WHEN** a wallet builds the crate with default features
- **THEN** the plan (and the stored form coupling it with the scheduling moment) derives `Serialize`/`Deserialize`, and disabling default features still compiles for `wasm32-unknown-unknown`

### Requirement: NYM-REQ-00457 — Transaction building deferred to fire time

The broadcast API SHALL accept the transaction builder as a callback invoked only after the delay elapses, so expiry is derived from a tip fetched at fire time (expiry = fresh tip + 40). The API MUST make it impossible for the crate itself to use a pre-delay tip for expiry, and documentation MUST warn that stale-tip expiry reveals the last sync height on-chain.

#### Scenario: Builder runs after the delay
- **WHEN** a scheduled broadcast fires
- **THEN** the wallet's build callback executes at fire time and the built transaction is then handed to the broadcaster slot

### Requirement: NYM-REQ-00458 — Broadcast transport slot separate from sync

The crate SHALL define a `TxBroadcaster` trait, distinct from `BlockSource`, as the slot for the wallet author's send transport; the scheduler SHALL accept only a `TxBroadcaster`, and the sync driver only a `BlockSource`, so no crate API ever couples one session object to both roles. Documentation MUST state that sync and broadcast should use different sessions and preferably different servers.

#### Scenario: Send path exercisable with a mock
- **WHEN** a developer implements `TxBroadcaster` with a mock that records the raw transaction instead of sending it
- **THEN** the full schedule–persist–resume–build–broadcast path runs without a funded wallet

### Requirement: NYM-REQ-00459 — Anchor-age refresh decision

The crate SHALL provide a pure helper deciding whether a broadcast may proceed without a preceding sync: given the last-synced height and the current tip, it returns that no refresh is needed while the gap is within the ZIP 318 anchor-retention bound, and that a refresh sync (on its own session, with the broadcast on a later timer) is needed otherwise.

#### Scenario: Recent sync broadcasts without a preceding request
- **WHEN** the last sync is younger than the anchor-retention bound
- **THEN** the helper approves building and sending with no preceding sync request

### Requirement: NYM-REQ-00460 — Block-denominated time conversion

The crate SHALL expose the Zcash target block time as a named constant (75 seconds) and a conversion function from a block count to a `Duration`, so delay parameters are written in blocks as in the protocol literature and no caller hardcodes the block time.

#### Scenario: Delays written in blocks
- **WHEN** a developer configures the standard profile
- **THEN** the parameters read as block counts (mean 144, cap 576) and convert via the exposed constant

### Requirement: NYM-REQ-00461 — Dependency discipline and wasm compatibility

The library's mandatory dependencies SHALL be limited to `nym-swizzle` and `futures` (plus optional `serde` behind the off-by-default feature). It MUST NOT depend on librustzcash or any Zcash consensus/wallet crate (the crate targets upstreaming into librustzcash; a dependency would be circular). Every non-dev dependency MUST compile for `wasm32-unknown-unknown`, and the check MUST be wired into CI alongside `nym-swizzle`'s. Network stacks (tonic, TLS) are confined to dev-dependencies.

#### Scenario: wasm target check passes
- **WHEN** `cargo check -p nym-swizzle-zcash --target wasm32-unknown-unknown` runs in CI
- **THEN** it succeeds, with no tokio or gRPC/TLS stack in the resolved wasm dependency graph

### Requirement: NYM-REQ-00462 — Live example with real sync and mocked send

The crate SHALL ship a runnable example that connects to a real public lightwalletd (default `zec.rocks`, overridable) to fetch compact blocks through the quantized, deterministic sync path using a `BlockSource` implementation included with the example, and demonstrates the broadcast path end-to-end — schedule, persist through the plan-storage slot, simulate a restart, resume, build at fire time, and deliver to a mock `TxBroadcaster` — without requiring a wallet seed or funds. Example inputs MUST fail loudly: a malformed or out-of-range knob (e.g. a gap exceeding the tip) aborts with a clear message rather than silently substituting a default. The example's support client MUST return errors for invalid requests rather than relying on debug assertions, and MUST name its half-open-to-inclusive wire conversion explicitly.

#### Scenario: Example fetches real blocks
- **WHEN** the example runs with network access
- **THEN** it fetches a real block range from the configured lightwalletd via the trait slot and reports the emitted (grid-aligned) ranges it requested

#### Scenario: Example demonstrates save-and-resume
- **WHEN** the example schedules a broadcast
- **THEN** it persists the plan via the plan-storage slot, drops all in-memory state, restores, resumes, and the mock broadcaster receives the transaction built at fire time

#### Scenario: Malformed knobs abort loudly
- **WHEN** the example runs with an unparseable or tip-exceeding gap setting
- **THEN** it exits with an explanatory error instead of proceeding with a silent default

### Requirement: NYM-REQ-00463 — Opt-in integration tests on real chain data

The crate SHALL include integration tests that exercise the verify-window rule against real chain data (stored hashes match ⇒ committed; a corrupted stored hash ⇒ reorg detected), assert that every emitted range lands on grid boundaries, and measure quantization overhead for the two practical regimes (daily incremental sync and long catch-up). The live tests MUST be gated behind an explicit environment variable and skip cleanly (with a message) when it is unset — they MUST NOT rely on `#[ignore]`, because this repository's CI runs ignored tests as its expensive-test step. Asserted overhead bounds MUST be derived from the quantization arithmetic (`emitted length <= requested length + spacing + VERIFY_LOOKAHEAD`), not fixed ratios that boundary widening can exceed. Tests MUST keep block counts modest and the server overridable.

#### Scenario: Reorg rule verified on real data
- **WHEN** the live suite runs with the gating environment variable set, against a live lightwalletd
- **THEN** a sync whose stored verify-window hashes match real chain data commits, and the same sync with one corrupted stored hash reports a reorg

#### Scenario: Overhead measured per regime
- **WHEN** the overhead test runs
- **THEN** it reports cover-block overhead separately for a daily-sync-sized range and a long catch-up range, asserting only the derived structural bound

#### Scenario: CI stays network-free
- **WHEN** `cargo test` runs without the gating environment variable — including with `-- --ignored`
- **THEN** no network connection is attempted and the live tests report themselves skipped

### Requirement: NYM-REQ-00464 — Documentation written for Zcash wallet developers

The README and example documentation SHALL address Zcash wallet developers as the sole audience: they MUST be standalone, with no references to internal process artifacts (issue trackers, internal documents, proposal/spec files, PR numbers); the tone SHALL be conversational and positive about Nym while avoiding overpromised anonymity claims (unvalidated tuning is labelled as such); and every substantive privacy claim MUST be paired with a concrete way for the reader to verify it themselves (runnable tests, inspecting emitted ranges, wire-level observation).

#### Scenario: Docs stand alone
- **WHEN** a wallet developer reads the README with no access to internal systems
- **THEN** nothing in it refers to or depends on internal process artifacts, and every referenced resource is public

#### Scenario: Claims come with verification hooks
- **WHEN** the README asserts a privacy property (e.g. grid-aligned requests, restart-safe delays)
- **THEN** it points to a command or procedure the reader can run to check the property locally

### Requirement: NYM-REQ-00465 — Complete delivery enforcement

The sync driver SHALL verify that every wire request's response delivers exactly the heights of the requested half-open range: no missing heights, no duplicates, no heights outside the range. Any violation MUST resolve a delivery error — a sync whose responses were censored or padded MUST NOT resolve `Committed`, regardless of whether the verify window itself passed. Order of delivery within a response is not constrained.

#### Scenario: Censoring server cannot reach Committed
- **WHEN** a source's response omits heights inside a request's range (whether wallet-requested or cover)
- **THEN** the sync resolves a delivery error naming the deficient request, and no `Committed` outcome is reported

#### Scenario: Well-behaved server is unaffected
- **WHEN** every response delivers exactly its requested range
- **THEN** the sync completes as before, with no additional network traffic or per-block allocation proportional to the range
### Requirement: NYM-REQ-00466 — Plan storage slot

The crate SHALL define a plan-storage trait as the wallet author's persistence slot: saving, loading, and clearing a stored plan that couples the broadcast plan with the caller-supplied scheduling moment. Scheduling and resumption SHALL offer store-integrated helpers so the persist–restart–resume–clear lifecycle is a single obvious path; the raw two-phase API (schedule, then resume with elapsed time) SHALL remain for wallets with their own storage discipline. Firing a stored broadcast SHALL clear the stored plan through the same slot.

#### Scenario: Store-integrated lifecycle survives restarts
- **WHEN** a wallet schedules through the store helper, the process restarts, and startup calls the resume helper with the current time
- **THEN** the pending plan is loaded from the wallet's store, the remaining delay elapses, the transaction is built at fire time and broadcast, and the store is cleared

#### Scenario: No pending plan is a no-op
- **WHEN** the resume helper runs and the store holds no plan
- **THEN** nothing fires and no error is raised
