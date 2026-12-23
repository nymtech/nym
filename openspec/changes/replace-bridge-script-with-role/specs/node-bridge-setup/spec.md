# node-bridge-setup Spec Delta

## ADDED Requirements

### Requirement: The bridge is installed from a pinned release with a checked SHA-256

The `bridge` role SHALL install the bridge release that its defaults pin, and compare the SHA-256 of the downloaded package with the pinned value before it installs it. On a mismatch the run MUST stop, and the installed bridge MUST stay as it was.

#### Scenario: The package matches the pin
- **WHEN** the downloaded package has the pinned SHA-256
- **THEN** the pinned version is installed

#### Scenario: The package does not match
- **WHEN** the downloaded package has another SHA-256
- **THEN** the run fails with a checksum error for that host, and the bridge service still runs the earlier version

#### Scenario: Two hosts on different days
- **WHEN** the role with the same pin runs on one host today and on another next month
- **THEN** both hosts run the same bridge version

### Requirement: The role takes over a bridge that the script set up

On a host whose bridge was set up by `quic_bridge_deployment.sh`, the `bridge` role SHALL keep the bridge's config, keys and transports. It MUST NOT create new keys.

#### Scenario: First run of the role on a script-managed bridge
- **WHEN** the role runs on a host with a working bridge of the pinned version, set up by the script
- **THEN** the QUIC key, the config file and the listening ports are the same before and after, and the bridge is not restarted

### Requirement: A second run of the bridge role reports no change

On an unchanged host with unchanged variables, a run of the `bridge` role SHALL report no changed task and MUST NOT restart the bridge.

#### Scenario: Two runs
- **WHEN** the role runs twice in a row
- **THEN** the second run reports `changed=0` for its tasks, and the bridge service's start time is the same

### Requirement: Bridge setup runs without input

The `bridge` role SHALL take the node's config path and every other value from variables. It MUST NOT wait for input.

#### Scenario: A run with no terminal
- **WHEN** the role runs from a scheduled job with no terminal attached
- **THEN** it finishes without waiting, using the config of the node that the `nym` role manages
