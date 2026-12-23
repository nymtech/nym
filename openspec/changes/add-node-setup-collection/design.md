# Design: Ship the Node Setup Roles as One Collection

## Context

Checked at the head of #7546 (`e7b61c17e`, merged as `053a6e54c`) with ansible-core 2.22:

- `ansible-galaxy collection build` on `ansible/nym-node` with a six-line `galaxy.yml` gives a 72 KB tarball. `ansible-playbook nymtech.nym_node.deploy --list-tasks` from the installed collection lists 158 tasks, with every role found.
- `nymtech.nym_node.auto-bond` is not found. Collection playbook and role names must be valid Python identifiers, so names with a hyphen have to change.
- A link in `roles/tunnel/files/` that points to `scripts/nym-node-setup/network-tunnel-manager.sh` is built into the tarball as a regular file. The same file is therefore used from a checkout and from the collection.
- `hashes.json` of a `nym-binaries` release has `assets.<binary>.sha256` for `nym-node` and `nym-cli`.

Nodes that report their OS (733, from `add-gateway-pq-tls`): Ubuntu 24.04 460, Ubuntu 22.04 106, Ubuntu 26.04 90, Debian 13 37, Debian 12 32. Debian 13 packages ansible-core 2.19 and Debian 12 packages 2.14.

## Decisions

### The collection is the existing folder

`ansible/nym-node/` gets `galaxy.yml` (namespace `nymtech`, name `nym_node`), `meta/runtime.yml` and a README. No file moves. `ansible.cfg` keeps `roles_path = ../roles`, so a run from the checkout finds the roles as it does today.

Renames: role `postinstall-auto` to `postinstall_auto`, playbook `auto-bond.yml` to `auto_bond.yml`. `playbooks/auto-bond.yml` stays as a one-line `import_playbook`, so documented commands keep working from a checkout.

### Published with the monorepo's releases, under its own tag

A tag `nym-node-ansible-vX.Y.Z` starts the workflow. It checks that the tag equals `version` in `galaxy.yml`, builds the tarball, writes `<tarball>.sha256`, and attaches both and `nym-node-setup` to a GitHub release of `nymtech/nym`. This follows `nym-bridges-vX.Y.Z`. The tag prefix and the wrapper's name are open (see below).

The collection has its own version line. It does not follow the `nym-binaries` version, because the roles change between node releases.

### Scripts come from the collection

`roles/tunnel/files/network-tunnel-manager.sh` and `roles/quic/files/quic_bridge_deployment.sh` are links to the files in `scripts/nym-node-setup/`. The roles `copy` them to the node instead of running `curl`. The two URL variables stay defined as empty defaults; a non-empty value prints a warning and is not used.

The nginx script's download of `landing-page.html` from `develop` is not touched here. `retire-setup-scripts` removes that script.

### Checksums for the node binaries

`get_url` gets `checksum: sha256:<value>`, with the value read from `hashes.json` of the release that `nym_version` names (or of the latest release when it is `latest`). `get_url` downloads to a temporary file and replaces the destination only after the check, so a mismatch leaves the installed binary in place. The `upgrade` role uses the same task file.

### Defaults live in the roles

Every variable that the shipped `group_vars/all.yml` sets gets a default in the role that uses it. The shipped file becomes commented examples. Operators' own files then hold only their values, and a new version cannot leave a variable undefined for them. The `00-nym-defaults.yml` link from the update guide is no longer needed.

One `assert` at the start of the `nym` role lists all missing required values together. It replaces the separate checks.

### The wrapper

`nym-node-setup` is a shell script of at most 60 lines:

1. Take flags (`--mode`, `--hostname`, `--email`, `--location`, `--moniker`, `--description`, `--wireguard`, `--version`, and `--set name=value` for any other variable).
2. Install `ansible-core` (see the next decision).
3. Download the collection tarball and its SHA-256 for `--version` (default: the version the wrapper was released with), compare, and install it with `ansible-galaxy collection install` into `/opt/nym/ansible`.
4. Write the values to `/etc/nym/setup-vars.yml` and run `ansible-playbook nymtech.nym_node.deploy -i localhost, -c local -e @/etc/nym/setup-vars.yml`, passing through `-t`, `--check` and `--diff`.

It contains no task of its own. A value that is missing is reported by the playbook's `assert`.

### Where ansible-core comes from on the node

| Option | For | Against |
|---|---|---|
| The distro's `ansible-core` package (recommended where it is new enough) | Signed by the distro, one `apt-get install`, nothing to pin | Old on Ubuntu 22.04 |
| A virtual environment with a pinned `ansible-core`, installed with `pip --require-hashes` | Same version everywhere | Needs `python3-venv`, and a pinned hash list to maintain |
| A single-file bundle of Ansible | One download | Ansible runs its modules as Python on the target; bundles break on this |

The wrapper uses the distro package when its version is at least the minimum, and the virtual environment otherwise. Task 4.2 measures which releases need the second path.

### Fewer packages

The `base` role installs what the roles and the node need. The rest of today's `packages` list (`tmux`, `speedtest-cli`, `htop`, `git`, `zip`, `nala`, `neovim`, `nano`) moves to `extra_packages`, empty by default.

## Open questions

| Question | Recommendation |
|---|---|
| Tag prefix and wrapper name | `nym-node-ansible-vX.Y.Z` and `nym-node-setup` |
| Lowest supported ansible-core | 2.14 (Debian 12). CI runs the oldest and the newest |
| Where the wrapper's source lives | `ansible/nym-node/bin/nym-node-setup`, so that it is versioned with the roles |
| Does a collection playbook load a `group_vars` folder next to it? | Not relied on: defaults are in the roles |

## Risks

| Risk | Answer |
|---|---|
| An operator's fork URL in `tunnel_manager_url` stops working silently | The warning names the variable; the changelog marks it as breaking |
| A `get_url` checksum fails for a correct file because `hashes.json` lags the release | The task retries once and then stops; no install without a match |
| The rename breaks operators' own playbooks that name `postinstall-auto` | `roles/postinstall-auto` stays in the checkout as a link for one release |
