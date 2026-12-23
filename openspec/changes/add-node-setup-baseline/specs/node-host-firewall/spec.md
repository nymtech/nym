# node-host-firewall Spec Delta

## ADDED Requirements

### Requirement: Gateways with tunnels drop inbound traffic except the node's ports

On an exit gateway and on an entry gateway with WireGuard, setup SHALL drop inbound traffic to the host except: the SSH port, TCP 80, 443, 1789, 1790, 2222, 4422, 4443, 8080, 8443, 9000, 9001 and 41264, UDP 4443, 51822 and 51264, and TCP 51830 on `nymwg` only. This holds for IPv4 and IPv6.

#### Scenario: A port of the node
- **WHEN** a host on the internet connects to TCP port 1789 of the gateway
- **THEN** the connection reaches the node

#### Scenario: Any other port
- **WHEN** a host on the internet connects to TCP port 5555 of the gateway
- **THEN** it gets no answer

#### Scenario: The bandwidth port is reachable only inside the WireGuard tunnel
- **WHEN** a host on the internet connects to TCP port 51830
- **THEN** it gets no answer, while a client behind `nymwg` can connect

### Requirement: The SSH port in use stays open

Setup SHALL keep open every port that the host's SSH daemon is configured for or listens on, and the port of the session that runs setup.

#### Scenario: SSH on another port
- **WHEN** the SSH daemon listens on port 2200 and setup runs over that port
- **THEN** port 2200 accepts new connections after setup

### Requirement: Replies and basic network control traffic are accepted

Setup SHALL accept inbound traffic of established connections, loopback traffic, ICMP echo requests, DHCP answers to the host, and the ICMPv6 messages that IPv6 needs to work (neighbour discovery, router advertisements, packet-too-big).

#### Scenario: IPv6 stays up
- **WHEN** setup has run on a host with an IPv6 address from router advertisements
- **THEN** the host still has its IPv6 address and default route an hour later

### Requirement: An operator can keep their own inbound policy

When the operator sets the host inbound policy to `KEEP`, setup SHALL add the node's ports and MUST NOT change the default inbound policy or disable the operator's firewall.

#### Scenario: KEEP with ufw active
- **WHEN** setup runs with the inbound policy set to `KEEP` on a host with `ufw` active
- **THEN** `ufw` stays active, and setup lists the ports the operator has to allow in it

### Requirement: Taking over from ufw keeps a backup and refuses an unsafe start

When setup takes over the inbound policy from an active `ufw`, it SHALL first save the `ufw` state to a dated backup folder. When `ufw` denies outgoing traffic, setup MUST stop before any change.

#### Scenario: ufw is active
- **WHEN** setup runs on a gateway with `ufw` active and outgoing traffic allowed
- **THEN** a backup folder with the `ufw` state exists, and `ufw` is disabled

#### Scenario: ufw denies outgoing traffic
- **WHEN** setup runs on a gateway whose `ufw` default denies outgoing traffic
- **THEN** setup stops, says so, and changes nothing

### Requirement: Nodes without tunnels use ufw with the node's ports

On a mixnode and on an entry gateway without WireGuard, setup SHALL allow in `ufw`: TCP 22, 80, 8443, 1789, 1790, 8080, 9000, 9001 and 41264, and UDP 51822 and 51264.

#### Scenario: A mixnode
- **WHEN** setup has run on a mixnode
- **THEN** `ufw status` lists these ports as allowed, and no tunnel firewall is installed

### Requirement: The inbound rules stay in place across reboots

The inbound rules SHALL be loaded again at boot without operator action.

#### Scenario: After a reboot
- **WHEN** a gateway reboots after setup
- **THEN** TCP port 1789 is reachable and TCP port 5555 is not
