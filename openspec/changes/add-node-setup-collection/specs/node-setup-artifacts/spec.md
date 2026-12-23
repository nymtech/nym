# node-setup-artifacts Spec Delta

## ADDED Requirements

### Requirement: The setup roles are published as a versioned collection with a checksum

Each release of the node setup tooling SHALL attach to a release of the nym repository: the collection tarball `nymtech-nym_node-<version>.tar.gz`, a file with its SHA-256, and the `nym-node-setup` wrapper. The version in the collection's manifest MUST equal the version in the release tag.

#### Scenario: A release tag
- **WHEN** a tag `nym-node-ansible-v1.2.0` is pushed
- **THEN** the release holds the tarball for version `1.2.0`, its SHA-256 file and `nym-node-setup`

#### Scenario: The manifest and the tag disagree
- **WHEN** the tag says `1.2.0` and `galaxy.yml` says `1.1.0`
- **THEN** the release workflow fails and publishes nothing

### Requirement: Setup runs no code that it downloads from a branch

The roles and the wrapper SHALL NOT download a script, a template or a playbook from a branch of a repository at run time. Scripts that a role runs MUST come from the installed version of the roles.

#### Scenario: A deploy of an exit gateway
- **WHEN** the `deploy` playbook runs from collection version `1.2.0`
- **THEN** the tunnel and bridge steps run the script files of version `1.2.0`, and the run makes no request to `raw.githubusercontent.com`

#### Scenario: An old URL variable is still set
- **WHEN** the operator's variables set `tunnel_manager_url`
- **THEN** the run ignores it and prints a warning that names the variable

### Requirement: The node binaries are checked against the release's published hashes

Before `nym-node` or `nym-cli` is installed or replaced, the roles SHALL compare the SHA-256 of the downloaded file with the value for that binary in `hashes.json` of the same release. On a mismatch the run MUST stop, and the installed binary MUST stay as it was.

#### Scenario: The download matches
- **WHEN** the downloaded `nym-node` has the SHA-256 that `hashes.json` lists
- **THEN** it is installed

#### Scenario: The download does not match
- **WHEN** the downloaded `nym-node` has another SHA-256
- **THEN** the run fails with a checksum error for that host, and `nym-node --version` still prints the old version

### Requirement: The wrapper installs only a collection whose checksum matches

`nym-node-setup` SHALL compare the SHA-256 of the collection tarball with the published value for that version before it installs or runs it. On a mismatch it MUST stop before any change to the host.

#### Scenario: A tampered tarball
- **WHEN** the tarball's SHA-256 differs from the published value
- **THEN** `nym-node-setup` stops with a checksum error, and no collection is installed
