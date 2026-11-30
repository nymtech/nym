## MODIFIED Requirements

### Requirement: A mixnode's submitted liveness is its one-hop liveness times its five-hop liveness

The orchestrator SHALL multiply the liveness it is about to submit for a node by that node's five-hop liveness filed under the epoch being submitted, before converting it to a percent. A node's five-hop liveness filed under an epoch is:

- the value measured for it, when there is one;
- otherwise, when a value is filed for the node under the epoch before, measured or carried forward, that value faded by one epoch, `1 - e^(-r) * (1 - value)`, where `r` is the configured decay rate, 0.1 by default, unless the result is within half a percent of 1, 0.995 or more;
- otherwise none, and its liveness is submitted as it is, as if its five-hop liveness were 1.

The second case carries a mixnode's last measured value forward and lets it fade, so that a mixnode that routes badly while active does not return to full weight the moment it leaves the active set. Carried through every epoch since, a value measured `d` epochs before has become `1 - e^(-r * d) * (1 - value)`: with the default rate its distance from 1 is about half after 7 epochs and a tenth after 24. A carried value is no longer filed once it is within half a percent of 1, where it no longer moves a liveness rounded to a whole percent: with the default rate that is 53 epochs after a measured 0, 44 after 0.6 and 30 after 0.9. Nothing is tested outside the active set. A node the route test has never measured, which includes every gateway-only node, has none.

The value belongs to the node, not to the role it holds. A node measured as a mixnode keeps its carried-forward value in a later epoch in which it serves as a gateway, and the liveness submitted for it in that epoch is multiplied by it. Leaving the mixnode role is one way of leaving the active set, and it must not restore full weight any faster than the others.

While five-hop liveness is disabled nothing is filed under the epochs that begin, so from the next epoch no node's liveness is multiplied. The values filed under the epoch in progress when it was disabled apply until that epoch ends. A value is carried only from the epoch before, so once an epoch has begun with five-hop liveness disabled, the values filed before it are not resumed when it is enabled again.

#### Scenario: A measured mixnode
- **WHEN** a mixnode has a one-hop liveness of 1.0 and a five-hop liveness of 0.9 measured and filed under the epoch being submitted
- **THEN** its submitted liveness is 90%

#### Scenario: A mixnode that left the active set
- **WHEN** a mixnode has no value measured for the epoch being submitted, and its newest measured value, 0.6, was filed 7 epochs before and carried through every epoch since, with the default rate
- **THEN** its five-hop liveness is about 0.80

#### Scenario: A carried value follows a node into a gateway role
- **WHEN** a node's newest measured value, 0.6, was filed 3 epochs before the epoch being submitted and carried through every epoch since, with the default rate, and in that epoch it serves as a gateway with a liveness of 1.0
- **THEN** its five-hop liveness is about 0.70 and its submitted liveness is 70%

#### Scenario: An old value no longer counts
- **WHEN** a mixnode's newest measured value, 0.6, was filed 44 epochs before the epoch being submitted, with the default rate
- **THEN** its carried value has reached 0.995 and is no longer filed, so it has no five-hop liveness and its submitted liveness is its one-hop liveness

#### Scenario: A node never measured
- **WHEN** a node has no measured five-hop liveness at all
- **THEN** it has no five-hop liveness and its submitted liveness is its one-hop liveness

#### Scenario: Disabling removes it from the next epoch
- **WHEN** five-hop liveness is disabled while values are stored
- **THEN** from the next epoch every node's submitted liveness is its one-hop liveness
