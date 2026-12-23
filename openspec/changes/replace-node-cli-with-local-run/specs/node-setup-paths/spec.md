# node-setup-paths Spec Delta

## ADDED Requirements

### Requirement: The single-node command covers every node mode from a fresh host to a running node

`nym-node-setup` SHALL set up a node of each mode on a fresh supported host, with no other setup command, and print the node's bonding details at the end.

#### Scenario: A fresh exit gateway with WireGuard
- **WHEN** `nym-node-setup` runs on a fresh host with mode `exit-gateway`, WireGuard on, and the required values
- **THEN** the node, the web server, the tunnel firewall and the bridge pass the baseline tests, and the output ends with the identity key and the other bonding details

#### Scenario: Each mode
- **WHEN** `nym-node-setup` runs on four fresh hosts, one for each node mode
- **THEN** each host passes the baseline tests for its mode

### Requirement: The values of a run are kept and reused

`nym-node-setup` SHALL save the values of a run on the host and use them on a later run that does not give them again. A value given on a later run MUST replace the saved one.

#### Scenario: A later run with one flag
- **WHEN** a node was set up with a full set of values, and `nym-node-setup` runs again with only a new moniker
- **THEN** the run uses the saved values with the new moniker, and saves it

#### Scenario: A node set up by nym-node-cli.py
- **WHEN** `nym-node-setup` runs with no flags on a host that has the `env.sh` of `nym-node-cli.py` and no saved values
- **THEN** it takes the values from `env.sh`, and the node keeps its identity

### Requirement: nym-node-cli.py names its replacement and still works

At its start, `nym-node-cli.py` SHALL print a notice with the `nym-node-setup` command that matches the values it was given. It SHALL then run as before.

#### Scenario: An operator follows an old guide
- **WHEN** an operator runs `nym-node-cli.py` with a mode, a hostname and an email
- **THEN** the first lines of output show the `nym-node-setup` command with the same mode, hostname and email, and the installation then runs

### Requirement: A gateway set up by NTM keeps NTM until its operator switches it

When the default firewall is `nft`, a run on a gateway that has NTM's rules and no firewall setting in the operator's variables SHALL keep NTM and print how to switch. It MUST NOT switch the firewall.

#### Scenario: An existing exit gateway after the default changed
- **WHEN** the playbook of the new version runs on an exit gateway set up by NTM, with `nym_firewall` not set by the operator
- **THEN** NTM's rules stay, no table `inet nym` is loaded, and the output names the variable to set

#### Scenario: A fresh exit gateway
- **WHEN** the same playbook runs on a fresh host
- **THEN** the table `inet nym` is loaded and no `iptables` rule of NTM exists
