# node-host-firewall Spec Delta

## ADDED Requirements

### Requirement: The tunnel firewall changes only its own table

On a gateway with tunnels whose firewall is set to `nft`, the `firewall` role SHALL add, replace and remove only the nftables table `inet nym`. It MUST NOT flush the whole ruleset, and MUST NOT change tables or `iptables` rules that it did not write.

#### Scenario: Docker on the same host
- **WHEN** the role runs on a host where Docker has its own tables and published ports
- **THEN** Docker's tables are the same before and after, and a published container port still answers

#### Scenario: The operator's own iptables rule
- **WHEN** the host has an `iptables` rule that NTM did not write, and the switch to `nft` runs
- **THEN** that rule is still there after the switch

### Requirement: An operator declares their own inbound ports in variables

On a gateway with tunnels whose firewall is set to `nft`, the `firewall` role SHALL open the inbound TCP and UDP ports that the operator lists in its extra-ports variables, in addition to the node's ports.

#### Scenario: A metrics exporter
- **WHEN** the operator lists TCP port 9100 as an extra port
- **THEN** port 9100 accepts connections after the run

### Requirement: The switch from NTM stops on open inbound ports that are not declared

Before the switch to `nft` changes anything, the role SHALL list the inbound ports that the host accepts today and that are neither a node port nor a declared extra port. When the list is not empty, the run MUST stop and print it.

#### Scenario: A port opened by hand
- **WHEN** the host accepts TCP port 9100 through a rule that the operator added, and the extra-ports variables are empty
- **THEN** the run stops, the message names port 9100 and the variable to set, and no rule has changed

#### Scenario: The operator confirms that the ports close
- **WHEN** the same run is started with the option that accepts closing undeclared ports
- **THEN** the switch runs, and port 9100 is closed

### Requirement: A new inbound ruleset is reverted unless the run confirms the node is still reachable

After the `firewall` role loads an nftables inbound ruleset that differs from the loaded one, it SHALL confirm that it can still reach the node. Without that confirmation within the revert time, the node MUST go back to the rules from before the run by itself.

#### Scenario: The new rules cut off the controller
- **WHEN** the new ruleset drops the SSH connection that runs the play
- **THEN** after the revert time the earlier rules are loaded again, and SSH answers

#### Scenario: The node stays reachable
- **WHEN** the controller can still reach the node after the load
- **THEN** the new ruleset stays, and no revert is pending

### Requirement: Setting the firewall back to NTM restores the saved rules

When the firewall of a switched node is set back to `ntm`, the role SHALL restore the `iptables` rules that it saved at the switch and remove the table `inet nym`.

#### Scenario: Switch and switch back
- **WHEN** a gateway is switched to `nft` and then back to `ntm`
- **THEN** the `iptables` rule listing equals the listing saved before the switch, and no table `inet nym` exists

### Requirement: The firewall is loaded at boot by a unit of its own

On a gateway with tunnels whose firewall is set to `nft`, the rules SHALL be loaded at boot by a systemd unit that the `firewall` role installs. Loading MUST NOT depend on the package `iptables-persistent`.

#### Scenario: ufw is installed later
- **WHEN** an operator installs the `ufw` package on a switched gateway, which removes `iptables-persistent`, and reboots
- **THEN** the table `inet nym` is loaded after the reboot

### Requirement: A second run of the firewall role reports no change

On an unchanged host with unchanged variables, a run of the `firewall` role SHALL report no changed task. This holds for nodes on `nft` and for nodes on `ufw`.

#### Scenario: Two runs
- **WHEN** the role runs twice in a row
- **THEN** the second run reports `changed=0` for its tasks

#### Scenario: A dry run shows the difference
- **WHEN** an extra port is added to the variables and the play runs with `--check --diff`
- **THEN** the output shows the added line of the ruleset, and the loaded rules are unchanged
