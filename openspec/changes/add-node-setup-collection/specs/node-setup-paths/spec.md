# node-setup-paths Spec Delta

## ADDED Requirements

### Requirement: The playbooks give the same result from a checkout and from the installed collection

A playbook run from a checkout of `ansible/nym-node/playbooks` and the same playbook run from the installed collection of the same version SHALL run the same tasks on a host with the same variables.

#### Scenario: The task lists are equal
- **WHEN** `deploy` is listed with `--list-tasks` from the checkout and from the installed collection, for each node mode
- **THEN** the two lists name the same tasks in the same order

### Requirement: A node can set itself up with one command

`nym-node-setup` SHALL run the `deploy` playbook on the host it is started on, with its flags as the playbook's variables, without an inventory file and without an SSH connection to the host.

#### Scenario: A fresh mixnode
- **WHEN** `nym-node-setup` runs on a fresh host with the mode `mixnode` and the other required values
- **THEN** the node runs and passes the baseline tests for a mixnode

#### Scenario: The wrapper holds no setup logic
- **WHEN** the same values are given to `nym-node-setup` on one host and to `deploy` through an inventory on another
- **THEN** both hosts pass the same baseline tests

### Requirement: One part of setup can be run on its own on the local host

The `deploy` playbook SHALL run a single part of setup when it is started on the local host with that part's tag: the tunnel firewall, the bridge, or the web server.

#### Scenario: Only the tunnel firewall
- **WHEN** an operator who set up `nym-node` by hand runs `deploy` on the local host with the tunnel tag
- **THEN** the tunnel firewall and exit policy are set up, and the node's service and config are not changed

### Requirement: Missing required values are reported together before any change

When required values are missing, setup SHALL stop before any change to the host and list every missing value in one message.

#### Scenario: Two values are missing
- **WHEN** `deploy` runs for a gateway with no `email` and no `location`
- **THEN** the run stops at its first task with one message that names both, and the host is unchanged

### Requirement: New defaults reach operators who keep their own variable files

A default value that a new version adds SHALL apply to an operator who updates the playbooks and keeps their own inventory and variable files, without an edit of those files.

#### Scenario: A variable added by an update
- **WHEN** an update adds a variable with a default, and the operator's own `group_vars/all.yml` predates it
- **THEN** the play runs with the default, and reports no undefined variable
