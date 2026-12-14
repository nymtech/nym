## MODIFIED Requirements

### Requirement: A run's gateways are drawn at random from the gateways fit to carry it

A route run SHALL carry up to the configured number of gateways, drawn uniformly at random and without repetition from the gateways that are fit to carry it.

A gateway is a candidate when all of these hold: it has a description reporting the entry-gateway role; that description says it does not enforce zk-nyms; and it has both a gateway liveness run and a gateway stress run. A gateway whose enforcement flag has not been read, or which lacks a run of either kind, is not a candidate.

The bar a candidate's most recent gateway liveness run and most recent gateway stress run must each reach SHALL be chosen at each draw, a run's score being the one its aggregates are built from. When at least the configured share of the candidates, 40% by default, scored at least the configured minimum, 1.0 by default, on both runs, the bar is that minimum. Otherwise the bar is the configured fallback minimum, 0.98 by default. Nothing about the choice is stored between draws, and tests in flight play no part in it.

A gateway is fit when it is a candidate, its most recent gateway liveness run and its most recent gateway stress run each reached the bar, and no test is in flight against it. The orchestrator MUST expose how many gateways were fit at the latest draw.

The share keeps the strict bar for as long as meeting it is a gateway's normal state, and widens the draw when it is not, so that the draw never narrows to a small and therefore predictable set of gateways. One minimum serves both runs, with no separate one for stress: a gateway stress run loses its perfect score to a single lost packet, so fewer gateways reach 1.0 on it, and the share and the fallback are what absorb that.

The draw MUST be random rather than by staleness, so that a mixnode cannot predict which gateways will carry test traffic next. When fewer gateways are fit than the configured number, the run carries all of them. When none is fit, no run is handed out and the run stays due.

For each gateway the run MUST carry its node id and its identity key, and nothing else: a session finds what it needs to reach the gateway in the topology it reads, as a client does.

A route run MUST NOT take an in-flight row for its gateways. A per-node test may therefore start on a gateway while a session runs through it.

#### Scenario: Most candidates meet the minimum
- **WHEN** 60% of the candidates scored 1.0 on both their most recent gateway liveness run and their most recent gateway stress run, with the defaults
- **THEN** the bar is 1.0, and a gateway whose most recent run of either kind scored 0.99 is not drawn

#### Scenario: Too few candidates meet the minimum
- **WHEN** 30% of the candidates scored 1.0 on both their most recent gateway liveness run and their most recent gateway stress run, with the defaults
- **THEN** the bar is 0.98, and a gateway whose most recent runs scored 0.99 may be drawn

#### Scenario: A gateway whose latest stress run is below the bar is not drawn
- **WHEN** the bar is 1.0 and a gateway's most recent gateway liveness run scored 1.0 while its most recent gateway stress run scored 0.99
- **THEN** it is not drawn, and it does not count towards the share of candidates at the minimum

#### Scenario: A gateway below the fallback is never drawn
- **WHEN** a gateway's most recent gateway liveness run scored 0.9
- **THEN** it is not among the gateways of any route run, whichever bar is in use

#### Scenario: An enforcing gateway is not drawn
- **WHEN** a gateway's description says it enforces zk-nyms
- **THEN** it is not among the gateways of any route run

#### Scenario: A gateway with no liveness run yet is not drawn
- **WHEN** a gateway has never had a gateway liveness run
- **THEN** it is not among the gateways of any route run

#### Scenario: A gateway with no stress run yet is not drawn
- **WHEN** a gateway has a gateway liveness run but has never had a gateway stress run
- **THEN** it is not among the gateways of any route run

#### Scenario: A gateway under test is not drawn
- **WHEN** a gateway has a test of any kind in flight
- **THEN** it is not among the gateways of a run handed out at that moment

#### Scenario: The draw does not follow staleness
- **WHEN** runs are handed out one after another while more gateways are fit than a run carries
- **THEN** a gateway used by one run may be drawn again by the next, and a gateway never used has no priority

#### Scenario: Few fit gateways still make a run
- **WHEN** one gateway is fit and a run carries up to two
- **THEN** the run carries that one

#### Scenario: No fit gateway means no run
- **WHEN** no gateway is fit
- **THEN** the request is answered as if no run were due, and the run stays due

### Requirement: Five-hop liveness is computed by a replaceable scoring strategy, initially the fail-sequence rule

Scoring SHALL sit behind one interface with two inputs and one output. The inputs are the test messages, ordered by the time they were sent, each with its send time, the nodes on its path in path order and whether it came back; and, for each node, the scores of its most recent one-hop liveness test and its most recent one-hop stress test, each when it has one. The output is each node's five-hop liveness, for the nodes on the test messages that the strategy can score. Anything a strategy counts on the way, such as the first strategy's samples, stays inside it.

A strategy MUST NOT know about batches, sessions, epochs or storage, and the orchestrator MUST depend on the interface and not on a particular strategy, so that once another strategy has been worked out it replaces the first without touching anything else. Test messages are ordered by sending time because not every one is received.

The one-hop scores are given so that a strategy can recognise a node that is down or malfunctioning and avoid blaming the other nodes on the path of a message it dropped. How they are to change the blame is not yet specified. The first strategy therefore receives them and MUST NOT let them change its result.

The first strategy is the fail-sequence rule of the performance monitor specification. It keeps, per node, a count of positive samples, a count of negative samples and a fail sequence, all starting at zero. For a test message that came back, every node on it gains one positive sample and its fail sequence returns to zero. For one that did not, the fail sequence of every node on it grows by one, and then the nodes on it with the highest fail sequence share one negative sample equally. A node's score is its positive samples divided by the sum of its positive and negative samples. A node with neither has no score.

#### Scenario: The specification's worked example
- **WHEN** the test messages are, in order: m1 m2 m3 back; m4 m5 m6 back; m1 m5 m6 lost; m4 m5 m3 lost; m1 m2 m6 back; m1 m5 m3 lost (the specification's example with its gateways left out)
- **THEN** the scores are m1 0.857, m2 1, m3 1, m4 1, m5 0.3 and m6 0.857, m5 holding 1 positive and 2.333 negative samples

#### Scenario: A first failure is shared by everyone on the path
- **WHEN** a test message is lost and none of its three mixnodes had failed since its last success
- **THEN** each of the three gains a third of a negative sample

#### Scenario: A repeat offender takes the whole sample
- **WHEN** a test message is lost and one of its mixnodes has a longer fail sequence than the others on it
- **THEN** that mixnode gains one whole negative sample and the others gain none

#### Scenario: The first strategy does not use the one-hop scores
- **WHEN** the same test messages are scored once with one-hop scores for their nodes and once with none
- **THEN** the two results are identical

### Requirement: Five-hop liveness is governed by configuration with defined defaults

The orchestrator SHALL be configured with: an enable flag for five-hop liveness, expressible as an explicit value and defaulting to on; the interval between route runs, 5 minutes; the number of gateways a run carries, 2; a run's timeout, 3 minutes; the minimum score a gateway's latest gateway liveness run and latest gateway stress run must each reach, 1.0; the share of candidate gateways that must reach that minimum for it to be the bar, 40%; and the fallback minimum that is the bar otherwise, 0.98. Nearly every mainnet gateway's liveness is 1.0, so the minimum starts there. The share and the fallback are for when that stops being true, which is expected now that gateway stress is part of the filter. It SHALL also be configured with the margin by which a session's loss rate may exceed that of the other session of its run before it is discarded, 5 percentage points; and the rate per epoch at which a carried value fades, 0.1. A decay rate that is zero, negative or not a finite number MUST be rejected: at zero a carried value would never fade, so it would be carried forever. Five-hop liveness enabled while liveness is disabled MUST be rejected too: a run's gateways are drawn among those with a gateway liveness run, and five-hop liveness only multiplies a liveness the node already has, so without liveness it would hand out nothing and change nothing. Five-hop liveness enabled while gateway stress is disabled MUST be rejected as well: a run's gateways also need a gateway stress run, so without gateway stress no gateway is a candidate once the retained stress runs age out, and runs would stop without a word.

The agent SHALL be configured with: the nym-api url its route sessions read the active set from, which is required; a sending duration for a route session, 40 seconds; a straggler wait, 10 seconds; a timeout for a whole route run, 2 minutes, which has to sit inside the orchestrator's run timeout and, as with the other timeouts, is not validated against it; and, for network experiments, the average delays of a client's main and cover streams, whose combined rate a session sends at, and the average per-hop delays of test packets and of their acks. Each of these four defaults to the client stack's own default, read from its configuration rather than copied, so that unchanged they send a default client's traffic. The packet size is the client stack's default and is not configurable.

Every knob MUST be overridable by CLI flag or environment variable.

#### Scenario: Five-hop liveness can be disabled without a new build
- **WHEN** the orchestrator's five-hop liveness flag is set to off
- **THEN** no route run is handed out, no five-hop liveness is materialised, and from the next epoch submitted liveness is the one-hop liveness alone

#### Scenario: Five-hop liveness without liveness is rejected
- **WHEN** the orchestrator is configured with liveness disabled and five-hop liveness enabled
- **THEN** the configuration is rejected and the orchestrator does not start

#### Scenario: Five-hop liveness without gateway stress is rejected
- **WHEN** the orchestrator is configured with gateway stress disabled and five-hop liveness enabled
- **THEN** the configuration is rejected and the orchestrator does not start

#### Scenario: An agent without a nym-api url does not start
- **WHEN** the agent is started without a nym-api url
- **THEN** configuration construction fails
