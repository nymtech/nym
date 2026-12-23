# node-setup-checks Spec Delta

## ADDED Requirements

### Requirement: A check playbook reports a node's setup without changing it

The `check` playbook SHALL report, for each host: whether IP forwarding is on, whether the firewall for the node's mode is loaded and enabled at boot, whether the tunnel interfaces exist, and whether the `nym-node` service is active. It MUST NOT change the host.

#### Scenario: A healthy exit gateway
- **WHEN** `check` runs on a working exit gateway
- **THEN** every item is reported as passed, and the run reports `changed=0`

#### Scenario: Forwarding is off
- **WHEN** `net.ipv4.ip_forward` is `0` on an exit gateway
- **THEN** `check` fails for that host and names the setting

### Requirement: The check fails when the loaded firewall differs from the rendered one

On a node whose firewall is set to `nft`, the `check` playbook SHALL compare the loaded table `inet nym` with the ruleset that the role renders for the host's variables, and fail when they differ.

#### Scenario: A rule removed by hand
- **WHEN** someone deletes the final reject of the exit policy with `nft delete rule`
- **THEN** `check` fails for that host and shows the missing rule

### Requirement: The check can probe each tunnel interface

When the probe option is set, the `check` playbook SHALL fetch a page from the internet through each tunnel interface that exists, and report the result for each.

#### Scenario: Both tunnels work
- **WHEN** `check` runs with the probe option on a gateway with `nymtun0` and `nymwg`
- **THEN** it reports a successful fetch through each

#### Scenario: The probe is off by default
- **WHEN** `check` runs without the probe option
- **THEN** it makes no request to the internet
