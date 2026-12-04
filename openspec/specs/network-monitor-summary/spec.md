# network-monitor-summary Specification

## Purpose
How anyone can tell from outside whether a network monitor is running well: the orchestrator's unauthenticated build-information, health and summary routes, the verdict computed from five checks and published to the operator as a gauge, the figures and settings the summary carries, and the rule that nothing public moves in step with a single five-hop run.
## Requirements
### Requirement: Build information, health and the summary are served without authentication

The orchestrator SHALL serve three routes that require no token: `GET /v1/build-information`, returning the binary's build information as its `build-info` command prints it; `GET /v1/health`, returning the status, the uptime and whether the monitor is running behind; and `GET /v1/summary`, returning the summary this capability specifies inside an object whose summary is absent until the first telemetry pass completes. Each MUST be answered from memory, with no database read and no chain query made on behalf of the request. The health route MUST answer 200 for as long as the orchestrator is serving, whether or not it is running behind.

The orchestrator's tokens exist to keep callers from loading it with expensive reads, not to keep its state secret, so what costs nothing to serve needs no token. Whether a monitor is running fine can then be checked by anyone, including an uptime monitor and another operator, without the operator token or an audit token. The health route does not turn a monitor that is running behind into an error status, because a supervisor that restarts on a failed health check would then restart an orchestrator for being late, which makes it later.

#### Scenario: The three routes need no token
- **WHEN** a request without an `Authorization` header asks for the build information, the health or the summary
- **THEN** it is answered

#### Scenario: A monitor running behind is still healthy to a supervisor
- **WHEN** the verdict says the monitor is running behind
- **THEN** the health route answers 200, with the running-behind flag set

#### Scenario: A flood of summary requests reads no database
- **WHEN** the summary is requested many times between two telemetry passes
- **THEN** every response is the same stored snapshot and none of them causes a database read or a chain query

### Requirement: The summary is a snapshot rebuilt on every telemetry pass

The scheduling-telemetry task SHALL rebuild the summary on every pass, the first as the task starts, and the routes SHALL serve the latest one. A pass that fails leaves the previous summary in place. Until the first pass completes there is no summary: the summary route MUST answer 200 with no summary, and the health route MUST report the monitor as running behind. The summary MUST carry:

- when it was built, and when the process started;
- the verdict, as this capability specifies it, served as the summary's status;
- for every test kind, the testable population and the number of nodes never tested, and for every kind that is switched on also the number pending, the number in flight and the head lateness, each the figure the telemetry of `nym-network-monitor` publishes;
- the number of agents alive, as `nym-network-monitor` defines an alive agent;
- for every agent that returned a one-hop result in the last hour, named by the ipv4 mixnet address it announced, the number of those results and how many of them received nothing;
- the newest epoch with materialised aggregates;
- while submission to the performance contract is on, the newest epoch with nothing left to send and, per test kind, whether the coverage guard omitted it for that epoch, as `network-monitor-contract-submission` exposes them;
- while five-hop liveness is on, the sessions kept and discarded for the epoch whose five-hop liveness was materialised last, as `network-monitor-five-hop-liveness` counts them, once an epoch has been scored since the process started;
- the settings this capability lists.

A result received nothing when no packet came back on any interface its test kind measures. The per-agent figures exist so that an agent failing most of what it tests stands out against the others: one whose ipv6 path is broken, for example, fails about half of its tests of dual-stack nodes while its neighbours do not. Results stored before agents were recorded carry no agent and are counted for none.

The summary route answers the time before the first pass with a success rather than a 503, because a 503 is what a proxy in front of the orchestrator answers when the orchestrator is down, and the two have to stay distinguishable. The health route reports a monitor with no verdict yet as running behind, which a process that has just started is until its first materialisation pass anyway.

#### Scenario: A summary says when it was built
- **WHEN** the summary is requested while the telemetry task is running
- **THEN** it is the one the latest successful pass built, and says when; a pass that fails leaves the previous one in place

#### Scenario: No summary before the first pass
- **WHEN** the summary is requested before the first telemetry pass completes
- **THEN** it is answered with 200 and no summary
- **AND** the health route answers 200 with the running-behind flag set

#### Scenario: A kind that is switched off is still described
- **WHEN** a test kind is switched off
- **THEN** the summary carries its population and never-tested count, and no pending, in-flight or lateness figure for it

#### Scenario: An agent failing its tests stands out
- **WHEN** one agent returned forty results in the last hour of which nineteen received nothing, and another returned forty of which one received nothing
- **THEN** the summary carries both pairs of figures under the two agents' announced addresses

#### Scenario: Submission health is absent while submission is off
- **WHEN** submission to the performance contract is off
- **THEN** the summary says submission is off, and carries no submitted epoch and no omitted kind

#### Scenario: Five-hop counts are absent until an epoch is scored
- **WHEN** the orchestrator restarts in the middle of an epoch it had already materialised
- **THEN** the summary carries no five-hop session counts until the next epoch is materialised

### Requirement: The verdict says whether the monitor is running behind, and reports every check it made

The orchestrator SHALL compute a verdict on every telemetry pass: the monitor is running behind when at least one of the following checks fails, and the verdict MUST report every check that applies, under a fixed name, with whether it passed. A check that does not apply to the orchestrator's configuration MUST be left out, neither passed nor failed.

1. **Agents.** At least one agent is alive.
2. **Cadence.** For every test kind that is switched on, the head lateness is no more than one test interval of that kind.
3. **Materialisation.** A materialisation pass has completed, filing the aggregates and the config scores of the epoch then in progress, within the last two epoch lengths, the epoch length being the one that pass read.
4. **Submission.** Only while submission to the performance contract is on: the newest epoch with nothing left to send is the epoch of the latest completed materialisation pass or the one before it.
5. **Five-hop sessions.** Only while five-hop liveness is on: the epoch whose five-hop liveness was materialised last kept at least one session. With no epoch scored since the process started, the check passes.

The limits are fixed in the build and MUST NOT be configurable, so that two monitors on the same version judge themselves by the same rule.

Each check looks at what a monitor that works has always done by now, which makes it lag by design. The materialisation and submission checks allow one epoch of slack, because an epoch is materialised and submitted as it begins and a pass that fails is retried for the rest of that epoch. The materialisation check is tied to passes completing rather than to an epoch number, so that a mixnet epoch whose transition stalls on chain, during which passes keep completing and nothing new can be filed, does not read as a monitor running behind. The five-hop check passes on a restart because the counts live in memory; a five-hop setup that is broken is caught as the next epoch is scored. A verdict is a statement about the monitor at that moment and nothing acts on it: no work is withheld and no result is discarded because of it.

#### Scenario: A monitor keeping up passes
- **WHEN** an agent is alive, every switched-on kind is within its cadence, the epoch in progress is materialised and submitted, and the last scored epoch kept five-hop sessions
- **THEN** the verdict says the monitor is not running behind and reports every check as passed

#### Scenario: No agent alive fails the agents check
- **WHEN** no agent has asked for work or held a lease within the last 30 seconds
- **THEN** the verdict says the monitor is running behind and reports the agents check as failed

#### Scenario: One late kind is enough
- **WHEN** the head lateness of gateway stress exceeds one stress test interval while every other kind is within its cadence
- **THEN** the verdict says the monitor is running behind and reports the cadence check as failed, and every other check as passed

#### Scenario: A missed materialisation fails its check an epoch later
- **WHEN** every materialisation pass has failed for longer than two epoch lengths
- **THEN** the verdict reports the materialisation check as failed

#### Scenario: A stalled epoch transition is not the monitor's fault
- **WHEN** the mixnet epoch in progress is overdue by several hours and the materialiser's passes keep completing against it
- **THEN** the materialisation check passes

#### Scenario: One unsent epoch is tolerated and a second is not
- **WHEN** submission is on and the epoch in progress has not been fully sent while the one before it was
- **THEN** the submission check passes
- **AND** once the next epoch is materialised with neither of them fully sent, the verdict reports the submission check as failed

#### Scenario: A check that does not apply is left out
- **WHEN** submission to the performance contract is off and five-hop liveness is off
- **THEN** the verdict is computed from the agents, cadence and materialisation checks alone, and reports those three and no other

#### Scenario: An epoch with no kept session fails the five-hop check
- **WHEN** five-hop liveness is on and the epoch scored last kept no session
- **THEN** the verdict reports the five-hop sessions check as failed

#### Scenario: A fresh process reports behind until its first materialisation pass completes
- **WHEN** the orchestrator has just started and its first materialisation pass has not completed
- **THEN** the verdict reports the materialisation check as failed, and as passed from the first telemetry pass after that materialisation pass completes

### Requirement: The summary carries the settings that decide what the monitor measures and submits

The summary SHALL carry, as the orchestrator was configured at start-up, each beside what it governs (a test's settings with that test's figures, the submission settings with the submission figures):

- for each of the four test kinds, whether it is switched on and its test interval;
- for five-hop liveness, whether it is switched on and its run interval;
- whether submission to the performance contract is on;
- the stress and the liveness aggregation windows;
- the submission coverage threshold;
- the config score's minimum node balance and its chain-interactions penalty;
- the five-hop scoring settings: the gateways per run, the minimum gateway score, the share of gateways that must reach it, the fallback minimum gateway score, the session loss margin and the decay per epoch.

It MUST NOT carry settings that only affect the monitor's capacity or operation, such as wave sizes, lease budgets, timeouts, batch sizes, refresh rates, retention periods, endpoints and paths.

The first three items are needed to read the rest of the summary: lateness is judged against a test interval, a kind with no figures is either switched off or broken, and the submission check applies only while submission is on. The others change the values a monitor submits, so they are what explains two monitors disagreeing about the same node. This does not reverse the rule of `nym-network-monitor` that configuration is not republished as telemetry: the settings are served to readers who cannot read the operator's configuration, on the summary and nowhere in the Prometheus exposition.

The list is incomplete by construction. Every test profile (the stress rates and durations, the liveness packet count, the five-hop session timings) is set on each agent, and the orchestrator never learns it.

#### Scenario: A reader can tell switched off from broken
- **WHEN** the summary carries no pending figure for mixnode stress
- **THEN** the mixnode stress entry says whether it is switched off

#### Scenario: Two monitors' settings can be compared
- **WHEN** two orchestrators run with different liveness aggregation windows
- **THEN** each one's summary carries its own window

#### Scenario: Operational settings are not published
- **WHEN** the summary is read
- **THEN** it carries no wave size, lease budget, timeout, batch size, refresh rate, retention period, endpoint or path

### Requirement: Nothing public moves in step with a single five-hop run

No unauthenticated route SHALL serve a figure that changes when one five-hop mixnet run is drawn, handed out, submitted or timed out. What the summary says about five-hop liveness MUST change at most once per epoch, as that epoch is scored. In particular the orchestrator MUST NOT publicly serve when a run last started or was last submitted, a count of runs or sessions over a rolling window, or the number of gateways fit to carry a run, which is recomputed at every draw.

A five-hop run is worth something because a node cannot tell when it is being measured: the run's traffic is a client's. The run interval is public in the summary, so the moment of any one run would give away every later one. The same reasoning is one more reason the runs of an individual node stay behind a token: a node's last test time and the public test interval give its next.

#### Scenario: The five-hop counts change once an epoch
- **WHEN** five-hop runs are handed out and submitted throughout an epoch
- **THEN** the summary's five-hop session counts are the same in every snapshot of that epoch

#### Scenario: The fit-gateway count is not public
- **WHEN** the summary is read
- **THEN** it does not carry the number of gateways fit to carry a five-hop run

### Requirement: The verdict is published to the operator as a gauge

The orchestrator SHALL publish, in its Prometheus exposition, one gauge that is 1 while the latest verdict says the monitor is running behind and 0 otherwise, set on every telemetry pass.

An operator can then alert on one series rather than reproducing the checks in alert rules, and sees the same answer the public health route gives.

#### Scenario: The gauge follows the verdict
- **WHEN** a telemetry pass computes a verdict in which a check failed
- **THEN** the gauge reads 1 until a later pass computes a verdict in which none did
