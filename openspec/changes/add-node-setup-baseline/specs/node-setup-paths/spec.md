# node-setup-paths Spec Delta

## ADDED Requirements

### Requirement: The node mode decides which parts of setup run

Setup SHALL run these parts for each node mode, on every setup path:

| Part | Mixnode | Entry gateway | Entry gateway with WireGuard | Exit gateway |
|---|---|---|---|---|
| Node install and service | yes | yes | yes | yes |
| Web server, certificates, WSS | no | yes | yes | yes |
| Tunnel routing, exit policy, tunnel host firewall | no | no | yes | yes |
| `ufw` with the node's ports | yes | yes | no | no |
| Bridge | no | no | yes | yes, when WireGuard is on |

#### Scenario: A mixnode
- **WHEN** setup runs with mode `mixnode`
- **THEN** no web server, tunnel firewall or bridge is installed, and `ufw` allows the node's ports

#### Scenario: An exit gateway with WireGuard
- **WHEN** setup runs with mode `exit-gateway` and WireGuard on
- **THEN** the web server, the tunnel firewall, the exit policy and the bridge are set up, and `ufw` is not

### Requirement: Every setup path gives a node that passes the same checks

A node set up by hand with the documented steps, with the single-node tool or with the Ansible playbook SHALL pass the same baseline tests for its mode.

#### Scenario: Three exit gateways
- **WHEN** three hosts are set up as exit gateways, one by each path, with the same values
- **THEN** the traffic tests and the inbound tests give the same results on all three

### Requirement: An update of the tooling does not change the operator's own values

Updating the playbooks and roles SHALL NOT modify the operator's inventory or the operator's own variable files.

#### Scenario: A pull of a new version
- **WHEN** an operator with their own inventory and variable files updates the playbooks
- **THEN** those files are byte for byte the same
