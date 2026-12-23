# node-bridge-setup Spec Delta

## ADDED Requirements

### Requirement: The bridge is set up only on a host that can run it

Bridge setup SHALL stop before any change on a host that is not `amd64` or whose glibc is older than 2.34, and MUST name the reason.

#### Scenario: An arm64 host
- **WHEN** bridge setup runs on an `arm64` host
- **THEN** it stops with a message that names the architecture, and installs nothing

### Requirement: A first setup creates the bridge with its default transports

On a host with no bridge config, setup SHALL install the bridge, create its config and keys from the node's config, write and start its service, and enable QUIC on UDP 4443, TLS on TCP 4443 and SSH on TCP 4422. When TCP 443 and TCP 2222 are free, it SHALL also enable TLS on 443 and SSH on 2222.

#### Scenario: A fresh WireGuard gateway
- **WHEN** bridge setup runs on a gateway with no `/etc/nym` bridge config
- **THEN** the bridge service is active and listens on UDP 4443

#### Scenario: Port 443 is taken
- **WHEN** another process holds TCP 443
- **THEN** setup does not add the TLS transport on 443, and says which process holds the port

### Requirement: An upgrade keeps the bridge's QUIC key

An upgrade of an existing bridge SHALL leave its QUIC key unchanged, and MUST check that after the upgrade. When setup cannot read the current key, it MUST stop before any change.

#### Scenario: Upgrade
- **WHEN** bridge setup runs on a host with a working bridge
- **THEN** the QUIC key in the client parameters is the same before and after

#### Scenario: The current key cannot be read
- **WHEN** the client parameters file is missing on a host with a bridge config
- **THEN** setup stops and changes nothing

### Requirement: A failed upgrade restores the previous bridge

Before an upgrade, setup SHALL back up the bridge's config folder and binaries. When a later step fails, it MUST restore both and start the previous bridge.

#### Scenario: A step fails after the new package is installed
- **WHEN** the config step fails during an upgrade
- **THEN** the config folder and the binaries equal the backup, and the bridge service runs the previous version

### Requirement: Bridge setup does not change the firewall

Bridge setup SHALL NOT add, change or remove firewall rules. The host firewall opens the bridge's ports.

#### Scenario: Rules before and after
- **WHEN** bridge setup runs
- **THEN** the firewall rule listing is the same before and after
