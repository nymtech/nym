# node-setup-paths Spec Delta

## ADDED Requirements

### Requirement: A retired script fails with the command that replaces it

For one release after its retirement, each setup script's path SHALL hold a stub that prints the command that replaces it and exits with an error. The stub MUST NOT change the host.

#### Scenario: An old playbook copy downloads NTM
- **WHEN** an old copy of the `tunnel` role downloads `network-tunnel-manager.sh` from `develop` and runs it
- **THEN** the task fails, its output names the playbook update and the firewall switch, and the node's rules are unchanged

#### Scenario: An operator runs the old single-node tool
- **WHEN** an operator runs `nym-node-cli.py` from `develop`
- **THEN** it prints the `nym-node-setup` command and exits with an error, and nothing is installed

### Requirement: A run on a gateway that is still on NTM stops with the switch steps

Once the roles no longer contain NTM, a run on a gateway that has NTM's rules and no nftables table of the roles SHALL stop before any change and print the steps to switch.

#### Scenario: A gateway that was never switched
- **WHEN** the playbook runs on an exit gateway with the chain `NYM-EXIT` and no table `inet nym`, with no firewall setting in the operator's variables
- **THEN** the run stops for that host, the message gives the variable to set and links the switch guide, and NTM's rules are unchanged

### Requirement: The operator docs describe setup once

The operator documentation SHALL describe node setup on one page with the three entry commands: one part on the local host, one node, and many nodes. No operator page other than the changelog MAY name a retired script.

#### Scenario: A search of the docs
- **WHEN** the docs check searches the operator pages and snippets, except the changelog, for the names of the retired scripts
- **THEN** it finds none
