# node-identity Spec Delta

## ADDED Requirements

### Requirement: Setup never initialises a second node on a host that has one

The setup tooling SHALL NOT initialise a node, or write a node's configuration, for an id other than the one the host's node runs with. When the id it is given differs from the id of the existing node, it MUST stop before any change and name the id it found.

#### Scenario: The service runs with its own id and the inventory has the default
- **WHEN** the `nym-node` service runs with `--id custom` and the play runs with `nym_node_id` unset
- **THEN** the play stops before any task changes the host, and the message names `custom` and the variable `nym_node_id`

#### Scenario: A wrong id is given to a script
- **WHEN** a setup script runs with `NYM_NODE_ID=typo` on a host whose only node folder is `other`
- **THEN** the script reports that the config of `typo` does not exist and exits with an error, it does not touch `other`, and no folder `typo` exists afterwards

#### Scenario: A fresh host
- **WHEN** the host has no node folder and no `nym-node` service
- **THEN** setup initialises one node with the given id, or with `default-nym-node` when none is given

### Requirement: The id of the running service decides which node a host has

The setup tooling SHALL read the node of a host from its `nym-node` service: the `--id` or `--config-file` argument, else `NYMNODE_ID` or `NYMNODE_CONFIG` in the service environment, else `default-nym-node`. It MUST NOT pick a node by the order in which node folders are listed.

#### Scenario: A custom node next to an old default folder
- **WHEN** the service runs with `--id custom` and the host also has an unused `default-nym-node` folder
- **THEN** setup reads and writes only `custom/config/config.toml`

#### Scenario: The service runs with a config file
- **WHEN** the service runs with `--config-file` pointing at the config of node `custom`
- **THEN** setup treats the host's node as `custom`

### Requirement: Setup stops on a node it cannot manage without changing its identity

The Ansible roles SHALL stop before any change on a host whose `nym-node` service runs as a non-root user with node data in that user's home, or with a config file outside the node folders of the root user. The message MUST say why and what the operator can do.

#### Scenario: A node set up by hand as a non-root user
- **WHEN** the service has `User=nymuser` and `/home/nymuser/.nym/nym-nodes` exists
- **THEN** the play stops and names the user and the folder, and the service file is unchanged

#### Scenario: A config file outside the node folders
- **WHEN** the service runs with `--config-file /etc/nym/node.toml`
- **THEN** the play stops and names that path
