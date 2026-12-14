## Why

Mixnodes are tested for liveness and under load; gateways are tested for liveness only. A gateway that passes fifty packets can still fall over under sustained client traffic, and nothing in its score shows it: the performance contract scores a gateway on liveness alone, with the stress share renormalised away. The contract's `stress` measurement is already role-blind, so gateways can start reporting stress there without touching the contract. nym-api, which still scores in legacy mode from the runs the orchestrator posts, takes gateway stress behind a switch of its own.

## What Changes

- A fourth test kind, `gateway_stress`: the gateway liveness test (one client session, the ingress phase then the egress phase) run under a stress profile of its own, one target per assignment.
- Both gateway kinds: a phase stops sending when its profile's send window ends, even while a write is blocked, and the packets the gateway did not take count as lost. A phase cut short (by the window, a failed send or the run's deadline) still counts what arrived, against the full expected count. This changes gateway liveness under back-pressure and on a mid-phase failure, where today a phase is unbounded and reports zero received.
- Agent: five `--gateway-stress-*` knobs (target rate, sending duration, batch size, straggler wait, per-target timeout) with matching environment variables, and a manual `test-gateway-stress` command. The initial values are deliberately lenient (200 packets/second for 30 seconds per phase) and are meant to be raised progressively. The existing stress knobs and their environment variables are renamed `mixnode-stress-*`, without aliases.
- Orchestrator: `gateway_stress` is scheduled on the stress interval and lease it shares with `mixnode_stress`, behind its own `--gateway-stress-enabled` switch (on by default). Mixnode stress gains a switch of its own on the same terms, `--mixnode-stress-enabled`. One migration adds the kind and its results table.
- Aggregation and submission: both stress kinds share the stress window and are reported as one stress figure, combined by sample count as the liveness kinds are. The coverage guard measures gateway stress on its own. A gateway's stress reaches the performance contract as the existing `stress` measurement.
- nym-api result stream: gateway stress runs are posted to the stress endpoint on a stream of their own, with `is_mixnode` false.
- nym-api: the stress endpoint stores a gateway's result instead of dropping it, and `[performance_provider.scoring.stress_testing] include_gateways` (off by default) puts gateways in stress scope. The stress availability threshold is measured over that scope on both sides of its ratio.
- Five-hop liveness: a route run's gateways need a gateway stress run that reaches the bar as well as a gateway liveness run, and the scoring strategy receives each mixnode's latest stress score beside its liveness score.
- **BREAKING** (agent and orchestrator wire types): an agent built before this change cannot parse a gateway stress assignment, so the two are deployed together.
- **BREAKING** (agent configuration): the five mixnode stress flags and environment variables are renamed, so the agents' deployment scripts change in the same redeploy.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `nym-network-monitor`: the set of kinds and which role each assigns; the new gateway stress test, its profile, switch and results table; a switch for mixnode stress; the send window and partial-credit rules of a gateway phase; gateway stress on the nym-api result stream; nym-api storing gateways' stress results and counting them behind `include_gateways`.
- `network-monitor-epoch-performance`: the two stress kinds share one aggregation window and are reported as one stress figure.
- `network-monitor-contract-submission`: coverage is measured per test kind over four kinds, and a node's submitted stress combines the stress kinds the guard kept.
- `network-monitor-five-hop-liveness`: the gateway filter requires a gateway stress run as well, and the scoring strategy's one-hop scores include stress.

## Impact

- `nym-network-monitor-v3`: the agent (gateway probe, profiles, CLI), the orchestrator requests crate (assignment and result variants, read types), the orchestrator (storage and migration, scheduling, HTTP state, aggregation, submission plan, nym-api result stream, five-hop gateway filter, metrics labels) and the route records crate (the scoring strategy's input).
- nym-api: the stress batch endpoint, the scoring configuration (`include_gateways`) and the stress scope of its own figure. No change to the performance contract or nym-node.
- Scoring: once gateway stress clears the coverage guard, every gateway's committed score carries the stress weight, so this is reward-affecting. The lenient initial profile keeps that step small for a healthy gateway. nym-api's own legacy figure is unchanged until `include_gateways` is turned on, and reward-affecting in the same way after.
- Deployment: nym-api first, then the orchestrator and agents together. The new kind takes every agent request until each gateway has been tested once.
