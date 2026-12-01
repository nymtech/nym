## MODIFIED Requirements

### Requirement: An epoch's route sessions can be exported as test messages

The orchestrator SHALL serve the route sessions of a given mixnet epoch at `GET /v1/results/five-hop-mixnet-sessions/epoch/{mixnet_epoch}`, on its results surface and behind the `metrics_and_results_token` or an audit token, as `network-monitor-audit-access` specifies. The epoch is the one the sessions ran in, which is the epoch before the one their five-hop liveness is filed under. A session is of the epoch its batch names. A session that failed is not stored, so it is not served, and a run whose sessions all failed is in no epoch's response.

The response SHALL list the sessions in the order their runs started, and the sessions of one run by the gateway's node id. For each session it MUST carry the route run it belonged to, the gateway's node id, whether the scoring keeps or discards it, and its test messages in the order sent: for each, the time it was sent, the node ids of the three mixnodes on its path in path order, and whether it came back. The test messages MUST be produced from the stored batch by the step that feeds the scoring, and whether the session is kept MUST be the verdict stored when its run was submitted. A discarded session's test messages are served like any other's.

The whole epoch SHALL be returned in one response. An epoch with no stored session, one whose sessions have been evicted included, returns an empty list.

An epoch's test messages and each node's one-hop runs, which the results surface already serves, are the whole input of a scoring strategy. Serving them lets a replacement strategy be tried on real data without access to the orchestrator's database.

#### Scenario: An epoch's sessions are exported
- **WHEN** a consumer requests the route sessions of an epoch in which two runs of two sessions each were stored
- **THEN** the response carries four sessions in the order their runs started, each run's two by gateway node id, each with its test messages in the order sent

#### Scenario: A discarded session is exported with its mark
- **WHEN** one session of the requested epoch is discarded by the discard rule
- **THEN** it is served with its test messages and marked as discarded, and the others are marked as kept

#### Scenario: The export is what was scored
- **WHEN** the test messages of the kept sessions in the response are merged in send order
- **THEN** they are the test messages the scoring of that epoch was given

#### Scenario: An epoch with no sessions is an empty list
- **WHEN** a consumer requests the route sessions of an epoch for which none is stored
- **THEN** the response is an empty list, not an error
