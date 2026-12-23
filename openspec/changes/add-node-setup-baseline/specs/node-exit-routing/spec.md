# node-exit-routing Spec Delta

## ADDED Requirements

### Requirement: Client traffic from the tunnels leaves with the node's address

On an exit gateway and on an entry gateway with WireGuard, setup SHALL make the host forward traffic that arrives on a tunnel interface (`nymtun0` for the mixnet, `nymwg` for WireGuard) and translate its source to the node's own address, for IPv4, and for IPv6 when the host has an IPv6 route to the internet.

#### Scenario: IPv4 from the WireGuard tunnel
- **WHEN** a client behind `nymwg` opens a TCP connection to an allowed port of a server on the internet
- **THEN** the connection succeeds and the server sees the node's public IPv4 address as the source

#### Scenario: A host with no IPv6 route
- **WHEN** setup runs on a host with no IPv6 default route
- **THEN** IPv4 forwarding and translation work, and setup reports that IPv6 was skipped

### Requirement: IP forwarding stays on across reboots

On an exit gateway and on an entry gateway with WireGuard, setup SHALL switch on IPv4 and IPv6 forwarding and make the setting persistent.

#### Scenario: After a reboot
- **WHEN** the host reboots after setup
- **THEN** `net.ipv4.ip_forward` and `net.ipv6.conf.all.forwarding` are both `1`

### Requirement: The exit policy allows only the listed ports

Traffic from a tunnel interface to the internet SHALL pass only when its destination port is on the exit policy's port list, for TCP and for UDP. Traffic to any other port MUST be rejected with an ICMP port-unreachable answer.

#### Scenario: A listed port
- **WHEN** a client behind `nymwg` connects to TCP port 443 of a server on the internet
- **THEN** the connection succeeds

#### Scenario: A port off the list
- **WHEN** a client behind `nymwg` connects to TCP port 6881
- **THEN** the connection is refused at once, and no packet reaches the server

#### Scenario: The mixnet tunnel follows the same policy
- **WHEN** traffic from `nymtun0` goes to a port off the list
- **THEN** it is rejected in the same way

### Requirement: The exit policy rejects the published blocked ranges

Traffic from a tunnel interface to an address in a range of the published exit policy list SHALL be rejected, also when the port is on the port list.

#### Scenario: A blocked range on an allowed port
- **WHEN** a client behind `nymwg` connects to TCP port 443 of an address inside a blocked range
- **THEN** the connection is refused

### Requirement: A failed download of the blocked ranges does not leave the node without any

When setup cannot download the published exit policy list, it SHALL still install a set of blocked ranges that is not empty, and MUST report the failed download.

#### Scenario: The list cannot be downloaded
- **WHEN** setup runs while the list's address does not answer
- **THEN** setup completes, the node rejects traffic to at least the built-in ranges, and the output reports the failed download

### Requirement: DNS and ping pass from the tunnels

DNS queries (port 53, UDP and TCP) and ICMP echo from a tunnel interface to the internet SHALL pass.

#### Scenario: A client resolves a name
- **WHEN** a client behind `nymwg` sends a DNS query over UDP to a resolver on the internet
- **THEN** it gets the answer

### Requirement: New connections to port 465 are rate limited for each client

New TCP connections from a tunnel interface to port 465 SHALL be limited to 30 a minute with a burst of 60 for each source address. Connections over the limit MUST be rejected with a TCP reset. Established connections are not limited.

#### Scenario: A client stays under the limit
- **WHEN** a client opens 10 connections to port 465 in a minute
- **THEN** all 10 succeed

#### Scenario: A client goes over the limit
- **WHEN** a client opens 200 connections to port 465 in a minute
- **THEN** connections over the limit get a TCP reset, and another client's connections still succeed

### Requirement: The routing and exit policy rules stay in place across reboots

The forwarding, translation and exit policy rules SHALL be loaded again at boot without operator action.

#### Scenario: After a reboot
- **WHEN** the host reboots after setup
- **THEN** a listed port passes and a port off the list is rejected, before anyone runs setup again

### Requirement: Running setup again leaves one copy of every rule

A second run of setup on an unchanged host SHALL leave the same rules as the first, with no rule twice.

#### Scenario: Two runs
- **WHEN** setup runs twice in a row
- **THEN** the rule listing after the second run equals the listing after the first
