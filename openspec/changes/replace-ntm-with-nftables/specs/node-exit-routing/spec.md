# node-exit-routing Spec Delta

## ADDED Requirements

### Requirement: The exit policy is replaced in one step

On a node whose firewall is set to `nft`, a run that loads or changes the exit policy SHALL replace the loaded policy in one atomic step. At no moment during the run MAY traffic from a tunnel pass that the policy before the run and the policy after the run both reject.

#### Scenario: A port off the list during a run
- **WHEN** a client behind `nymwg` tries TCP port 6881 ten times a second while setup runs again
- **THEN** every attempt is rejected

#### Scenario: A file with an error
- **WHEN** the rendered ruleset has a syntax error
- **THEN** the run fails at the check step, and the loaded policy is the one from before the run

### Requirement: Only traffic from the tunnels is translated

On a node whose firewall is set to `nft`, the host SHALL translate the source address only of traffic that arrived on a tunnel interface and leaves through another interface. Traffic that the host itself sends MUST keep its source address.

#### Scenario: The host's own traffic from a second address
- **WHEN** the host has two public addresses and opens a connection from the second one
- **THEN** the server sees the second address

#### Scenario: Client traffic
- **WHEN** a client behind `nymwg` opens a connection to a server on the internet
- **THEN** the server sees the address that the host's route to that server uses

### Requirement: Routing works without a name for the uplink interface

On a node whose firewall is set to `nft`, forwarding, translation and the exit policy SHALL work without the operator or the tooling naming the uplink interface, whatever form the host's default routes have.

#### Scenario: A default route through a nexthop object
- **WHEN** the IPv4 default route is `default nhid 12` with `nexthop_compat_mode` set to `0`
- **THEN** client traffic from `nymwg` is forwarded and translated, with no override variable set

#### Scenario: IPv6 leaves through another interface than IPv4
- **WHEN** the IPv4 default route uses `eth0` and the IPv6 default route uses `eth1`
- **THEN** client traffic is translated for both families

#### Scenario: A multipath default route
- **WHEN** the default route has two nexthops on two interfaces
- **THEN** client traffic is translated on whichever interface the kernel picks

### Requirement: A failed download keeps the last good list of blocked ranges

On a node whose firewall is set to `nft`, when setup cannot download the published exit policy list, it SHALL load the blocked ranges of the last successful download. The built-in ranges are used only when there has been none.

#### Scenario: The download fails on a later run
- **WHEN** a run downloaded the list, and a later run cannot reach it
- **THEN** the loaded blocked ranges after the later run equal those after the first
