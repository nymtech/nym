# Ship the Node Setup Roles as One Collection

## Why

The Ansible roles reach operators only as a `git pull` of `develop`. They have no version, and two of them (`tunnel`, `quic`) download a script from `develop` on every deploy and run it as root. `nym-node` and `nym-cli` are installed without a checksum, although each release publishes `hashes.json`. An operator with one node cannot use the roles without setting up an inventory and SSH to their own host, so `nym-node-cli.py` keeps a second copy of the setup logic.

This change gives the roles a version, a checksum and a way to run on the node itself. It changes no behaviour on a node: the `tunnel` and `quic` roles still run NTM and the bridge script. It is the base for `replace-ntm-with-nftables`, `replace-bridge-script-with-role` and `replace-node-cli-with-local-run`.

## What Changes

- `ansible/nym-node/` becomes the collection `nymtech.nym_node`: a `galaxy.yml`, a `meta/runtime.yml`, and two renames that collections require (`postinstall-auto` role to `postinstall_auto`, `auto-bond.yml` to `auto_bond.yml`, with the old playbook name kept as a one-line import).
- A release workflow builds the collection on a `nym-node-ansible-v*` tag and attaches the tarball, its SHA-256 and `nym-node-setup` to a release of the monorepo. Running from a checkout of `ansible/` works as before.
- The `tunnel` and `quic` roles take NTM and the bridge script from the collection itself. The variables `tunnel_manager_url` and `quic_bridge_deployment_url` are ignored, with a warning.
- The `nym` and `upgrade` roles check `nym-node` and `nym-cli` against `hashes.json` of the same release.
- A new `nym-node-setup` wrapper runs the `deploy` playbook on the local host with flags as variables.
- Every default moves from the shipped `group_vars/all.yml` into the roles' defaults. Required values that are missing are reported together, before any change.
- The package list is cut to what a node needs. The other packages become an optional list.
- **BREAKING** for operators who set `tunnel_manager_url` or `quic_bridge_deployment_url` to their own fork: the variables no longer have an effect.

## Non-goals

- No change to NTM, the bridge script or `nym-node-cli.py`.
- No publication on Ansible Galaxy. The release asset is the only published form.
- No change to what a deploy does on a node, apart from the checksum check and the shorter package list.
- No support for running the roles as a non-root user on the node.

## Capabilities

### New Capabilities

- `node-setup-artifacts`: what the setup tooling is published as, and what it verifies before it runs or installs code.

### Modified Capabilities

- `node-setup-paths`: adds the local run, the run from an installed collection, and the handling of defaults and missing values.

## Impact

- `ansible/nym-node/`: `galaxy.yml`, `meta/runtime.yml`, role and playbook renames, role defaults, `roles/tunnel/files/` and `roles/quic/files/` as links to `scripts/nym-node-setup/`.
- New `scripts/nym-node-setup/nym-node-setup` (or `ansible/nym-node/bin/`, decided in the design).
- New workflow `.github/workflows/publish-nym-node-ansible.yml`.
- Docs: `documentation/docs/content/operators/orchestration/ansible.mdx` and the changelog.
- Operators: one update of their playbook copy. Inventories and variable names stay.
