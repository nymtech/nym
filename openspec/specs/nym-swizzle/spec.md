# nym-swizzle Specification

## Purpose
Application-layer traffic-shape obfuscation primitives (randomized delay scheduling, overlapping randomized range chunking, start-edge obfuscation) for privacy-preserving applications such as light-client wallets.
## Requirements

### Requirement: NYM-REQ-00442 — Randomized delay scheduling of async work

The crate SHALL provide a `delay` primitive constructed with minimum and maximum delay bounds (and a distribution configuration, see the distributions requirement) that wraps a caller-supplied future or async closure. On each invocation it MUST sample a fresh delay within `[min, max]`, wait that long, then execute the wrapped future and return its output unchanged. The wrapped future MUST NOT be polled before its scheduled time. Successive invocations of the same configured instance MUST draw independent samples.

#### Scenario: Broadcast is deferred by a sampled delay
- **WHEN** a delay instance configured with `min = 0s, max = 10s` runs `async move { broadcast_tx(...) }`
- **THEN** a delay `d` with `0s <= d <= 10s` is sampled, the future is first polled only after `d` has elapsed, and the broadcast's result is returned to the caller

#### Scenario: No early side effects
- **WHEN** the wrapped future would perform an observable side effect on first poll
- **THEN** that side effect cannot occur before the sampled delay has elapsed

#### Scenario: Independent samples per call
- **WHEN** the same delay instance is invoked repeatedly
- **THEN** each invocation samples a new delay independently rather than reusing the first sample

### Requirement: NYM-REQ-00443 — Configurable delay distributions with rejection-resampling

The delay sampler SHALL support at least three distributions: uniform over `[min, max]`; Poisson-process (exponential inter-arrival times with a configured mean, matching the mixnet's `sample_poisson_duration` construction); and normal with configured mean and standard deviation. For unbounded distributions, samples falling outside `[min, max]` MUST be discarded and redrawn (rejection-resampling) rather than clamped, so no probability spike accumulates at the bounds. A bounded retry count MUST guard against non-terminating resampling for pathological configurations. No termination fallback may concentrate probability mass on a single constant: for a min-truncated exponential with no upper bound, the sampler SHALL use the exact memoryless form (`min` plus a fresh exponential draw); for other unbounded-above configurations the exhaustion fallback SHALL be a continuous distribution anchored at `min` (e.g. a shifted half-normal); for bounded configurations the uniform in-bounds fallback remains. Reconfiguring both bounds together MUST validate the supplied pair against each other, not against previously configured values.

#### Scenario: Exponential samples respect bounds without a boundary spike
- **WHEN** many delays are drawn from a Poisson-process configuration with a maximum bound
- **THEN** all returned delays lie within the bounds and the empirical distribution shows no excess mass at the maximum

#### Scenario: Normal distribution with configured spread
- **WHEN** a normal configuration with mean `m` and standard deviation `s` is sampled many times
- **THEN** the in-bounds samples are consistent with `Normal(m, s)` restricted to the bounds

#### Scenario: Pathological configuration terminates
- **WHEN** a distribution's mass lies almost entirely outside `[min, max]`
- **THEN** sampling still terminates via the bounded-retry fallback and returns an in-bounds value

#### Scenario: Min-only exponential is exact and spike-free
- **WHEN** a Poisson-process configuration has a minimum bound and no maximum
- **THEN** sampling terminates without retry exhaustion, the empirical mean approximates `min + mean`, and no probability mass concentrates at exactly `min`

#### Scenario: Rebinding both bounds validates the new pair
- **WHEN** an existing sampler with bounds `[100s, 200s]` is reconfigured with the valid pair `[0s, 20s]`
- **THEN** the reconfiguration succeeds; only a pair with `min > max` is rejected

### Requirement: NYM-REQ-00444 — Range decomposition into overlapping randomized chunks

The crate SHALL provide a `range` primitive that decomposes a requested index range into chunks with randomly sampled sizes, where consecutive chunks (in index order) overlap by a randomly sampled amount within configured `[min_overlap, max_overlap]` bounds (e.g. `1..100` becomes `1..10, 8..12, 11..21, 19..50, 45..75, ...`). The union of all chunks MUST equal the (start-obfuscated) range exactly: full coverage, no spill past the end. Chunk-size bounds and overlap bounds MUST be configurable; when unset, the overlap default SHALL be derived as a clamped fraction of the total range so it degrades sensibly for both very small and very large ranges. Overlapping (duplicated) indexes are expected output; deduplication is the caller's responsibility.

#### Scenario: Full coverage with overlaps
- **WHEN** a range `0..1000` is decomposed
- **THEN** the union of emitted chunks is exactly `0..1000` and every consecutive chunk pair overlaps by an amount within the configured overlap bounds

#### Scenario: Small range still valid
- **WHEN** a range spanning fewer indexes than the default chunk size is decomposed
- **THEN** a valid covering plan is still produced with the defaults clamped to fit

#### Scenario: No spill past the end
- **WHEN** any plan is generated
- **THEN** no chunk extends beyond the requested end index

### Requirement: NYM-REQ-00445 — Randomized execution order with pull and push styles

The chunk plan SHALL be executable in a uniformly random permutation of chunk order, in two styles: a pull-style iterator yielding `(start, end)` pairs until all chunks have been yielded, and a push-style async driver to which the caller hands an async closure over `(start, end)` and which owns execution — sequential or with bounded concurrency — until every chunk has been executed. The push driver SHALL optionally compose with the delay primitive to insert sampled delays between chunk executions. A results-yielding form of the concurrent driver SHALL also be provided: given an async closure returning a value, it yields each chunk's output as that chunk completes, so callers can collect or short-circuit without side-channel state.

#### Scenario: Pull iteration visits every chunk once
- **WHEN** the iterator is drained
- **THEN** every chunk in the plan is yielded exactly once, in randomly permuted (not index) order

#### Scenario: Concurrent push execution completes the plan
- **WHEN** the driver runs an async closure with concurrency limit `n`
- **THEN** at most `n` chunk executions are in flight at once and the driver resolves only after all chunks have executed

#### Scenario: Inter-chunk delay composition
- **WHEN** the driver is configured with a delay instance
- **THEN** a freshly sampled delay separates chunk executions

#### Scenario: Results driver yields every chunk's output
- **WHEN** the results-yielding driver runs an async closure returning a value, with bounded concurrency
- **THEN** the caller receives exactly one output per chunk, as each completes, and the outputs correspond one-to-one with the plan's chunks

### Requirement: NYM-REQ-00446 — Randomized start overlap (start-height obfuscation by noise)

The range primitive SHALL support extending the start of the requested range downward by a randomly sampled amount drawn from a configured distribution, clamped to a configurable floor (default 0), so the emitted start precedes the true resume point and previously held data is deliberately re-fetched. When no jitter distribution is configured, the default jitter magnitude SHALL be derived as a clamped percentage of the total range. This is the only sanctioned extension outside the caller's requested range; the end is never extended.

#### Scenario: Start moves down, never up
- **WHEN** start jitter is enabled for a range `1000..2000`
- **THEN** the plan's start is `1000 - j` for a sampled `j >= 0` and the plan's end remains `2000`

#### Scenario: Floor is respected
- **WHEN** the sampled jitter would move the start below the configured floor
- **THEN** the start is clamped to the floor

### Requirement: NYM-REQ-00447 — Checkpoint snapping (start-height obfuscation by collision)

The range primitive SHALL support deterministically rounding the plan's start down to a caller-supplied checkpoint grid, given either a fixed spacing or an explicit list of checkpoint indexes. Snapping MUST be a pure function of the true start and the grid: the random-number-generator state entering chunk planning MUST be identical whether or not snapping is enabled, so that independent clients resuming within the same checkpoint interval emit an identical start. When both jitter and snapping are enabled, the jitter magnitude is sampled in index units and snapping applies last (the emitted start is the greatest checkpoint not exceeding the jittered start), so the emitted start always lies on the grid; for fixed-spacing grids this is equivalent to jitter in whole checkpoint intervals. When the jittered start lies below the first checkpoint of an explicit list (or below the floor's grid cell), the smallest on-grid point within `[floor, true start]` SHALL be used, and if no such point exists the start remains unsnapped.

#### Scenario: Clients in the same interval collide
- **WHEN** two independent clients with true starts `1042` and `1097` snap to spacing `100`
- **THEN** both emit start `1000`

#### Scenario: Snapping consumes no randomness
- **WHEN** two identically seeded plans are generated over a range whose start is already on-grid, one with snapping enabled and one without
- **THEN** the plans are byte-identical (chunk sizes, overlaps, permutation), demonstrating that enabling snapping draws no samples; when snapping moves the start, the RNG state entering chunk planning is still unchanged, though the resulting plans legitimately differ in length

#### Scenario: Explicit checkpoint list
- **WHEN** an explicit checkpoint list is supplied instead of a fixed spacing
- **THEN** the start is rounded down to the greatest checkpoint not exceeding it, and a start below every checkpoint falls back to the smallest on-grid point within `[floor, true start]` or stays unsnapped

#### Scenario: Jitter composes in checkpoint units
- **WHEN** both start jitter and snapping (spacing `100`) are enabled for a true start of `1042`
- **THEN** the emitted start is `1000 - 100k` for a sampled integer `k >= 0`, never an off-grid value

### Requirement: NYM-REQ-00448 — Configurable and reproducible randomness

All sampling SHALL require an RNG satisfying `Rng + CryptoRng`. The default source MUST be `OsRng`. The crate SHALL additionally accept a fixed seed (via a seedable ChaCha CSPRNG) such that two runs with the same seed and configuration produce byte-identical chunk plans and identical delay sequences — including seeds derived externally from a VRF, which the crate treats as opaque seed material. The crate SHALL also accept a caller-supplied generic RNG instance.

#### Scenario: Same seed, same plan
- **WHEN** two range plans are generated with identical configuration and the same seed
- **THEN** their chunk lists, execution permutations, and any sampled delays are identical

#### Scenario: Different seed diverges
- **WHEN** the same configuration is run with a different seed
- **THEN** the resulting plan differs

#### Scenario: Default is non-deterministic and cryptographically sourced
- **WHEN** no seed or RNG is supplied
- **THEN** sampling uses `OsRng`

### Requirement: NYM-REQ-00449 — Wasm compilability as a hard dependency constraint

The crate MUST compile for `wasm32-unknown-unknown`, and every non-dev dependency MUST be wasm-compilable, so that a separate `wasm-pack` wrapper crate can distribute it with JavaScript conveniences without modification. Time-based waiting MUST be isolated behind a single cfg-gated internal abstraction: `tokio` time gated to non-wasm targets, `wasmtimer` gated to `wasm32` (the convention used by `common/http-api-client` and `common/client-core`). Randomness on wasm MUST route through `getrandom` such that a wrapper enabling its `js` feature makes `OsRng` functional in the browser. A `wasm32-unknown-unknown` check MUST be part of the crate's test deliverable. Dev-dependencies are exempt from the constraint.

#### Scenario: Wasm build
- **WHEN** `cargo check --target wasm32-unknown-unknown` runs against the crate
- **THEN** it compiles, with `tokio` absent from the resolved wasm dependency graph and `wasmtimer` providing the timer

#### Scenario: Wrappable by wasm-pack
- **WHEN** a separate wrapper crate depends on `nym-swizzle`, enables `getrandom/js`, and is built with `wasm-pack`
- **THEN** the delay and range primitives function in the wasm environment without any change to `nym-swizzle`

#### Scenario: Dependency regression is caught
- **WHEN** a newly added non-dev dependency does not compile for `wasm32-unknown-unknown`
- **THEN** the wasm check in the crate's test deliverable fails

### Requirement: NYM-REQ-00450 — Runnable examples covering the primary use cases

The crate SHALL ship runnable examples demonstrating: (1) delaying a broadcast by a sampled duration, (2) fetching an index range via overlapping shuffled chunks, (3) sampling delays from the Poisson-process distribution, and (4) seeded (VRF-style) deterministic sampling in which two identically seeded runs are shown to produce the same result.

#### Scenario: Examples build and run
- **WHEN** the crate's examples are executed
- **THEN** each of the four examples compiles and runs to completion, and the seeded example prints two identical plans

### Requirement: NYM-REQ-00451 — Development-time profiling harness with plot output

The crate SHALL include a development-time profiling harness (dev-dependencies only) that empirically validates, with rendered plots and backing numeric checks: (a) sampled delays follow each configured distribution within its bounds, with no boundary spike from resampling; (b) chunk sizes, overlaps, and start jitter follow their configured distributions, and generated plans satisfy the coverage invariant; (c) seeded runs are honoured — identically seeded runs produce identical output, rendered for visual confirmation and asserted for exact equality. Each plot MUST be paired with an automated tolerance check (e.g. sample moments vs theoretical moments) so the harness fails programmatically rather than only visually.

#### Scenario: Delay distribution plots
- **WHEN** the profiling harness runs the delay suite
- **THEN** it emits, per distribution, a histogram of sampled delays overlaid on the theoretical density restricted to the bounds, and fails if sample moments deviate beyond tolerance

#### Scenario: Chunk geometry plots
- **WHEN** the profiling harness runs the chunking suite
- **THEN** it emits chunk-size, overlap, and start-jitter histograms plus a coverage visualisation across many plans, and fails if any plan violates the coverage invariant or if geometry moments deviate beyond tolerance

#### Scenario: Determinism proof
- **WHEN** the profiling harness runs the seed suite
- **THEN** it renders two identically seeded plans overlaid (identical) and one differently seeded plan (diverging), and fails unless the identically seeded outputs are exactly equal
