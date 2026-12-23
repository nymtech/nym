# Tasks: Ship the Node Setup Roles as One Collection

## 1. Collection

- [ ] 1.1 Add `galaxy.yml`, `meta/runtime.yml` and `README.md` to `ansible/nym-node/`
- [ ] 1.2 Rename the role `postinstall-auto` to `postinstall_auto` and the playbook `auto-bond.yml` to `auto_bond.yml`; keep the old names as a link and a one-line import
- [ ] 1.3 Add a test that builds the collection, installs it into a temporary folder and compares `--list-tasks` of each playbook with the checkout, for each node mode

## 2. No code from a branch

- [ ] 2.1 Link NTM and the bridge script into `roles/tunnel/files/` and `roles/quic/files/`, and replace the `curl` tasks by `copy`
- [ ] 2.2 Make `tunnel_manager_url` and `quic_bridge_deployment_url` empty defaults, with a warning when they are set
- [ ] 2.3 Add a test that greps the built collection for `refs/heads/` and `raw.githubusercontent.com` and fails on a match in a task

## 3. Checksums and defaults

- [ ] 3.1 Read `hashes.json` and pass `checksum` to the `get_url` tasks for `nym-node` and `nym-cli`, in one task file used by the `nym` and `upgrade` roles
- [ ] 3.2 Add a test with a wrong checksum: the run fails and the installed binary is unchanged
- [ ] 3.3 Move every default from `playbooks/group_vars/all.yml` into role defaults; leave commented examples
- [ ] 3.4 Replace the separate required-value checks by one `assert` that lists all missing values
- [ ] 3.5 Cut `packages` to the required set and add `extra_packages`

## 4. Wrapper

- [ ] 4.1 Write `nym-node-setup` (at most 60 lines, shellcheck clean)
- [ ] 4.2 Record the `ansible-core` version that each supported OS release packages, set the minimum, and implement the virtual-environment path for releases below it
- [ ] 4.3 VM test: `nym-node-setup` on a fresh host for each node mode passes the baseline tests of `add-node-setup-baseline`
- [ ] 4.4 Test: a tarball with a wrong SHA-256 installs nothing

## 5. Release

- [ ] 5.1 Add `.github/workflows/publish-nym-node-ansible.yml`: tag check, build, SHA-256, release assets
- [ ] 5.2 Cut the first release from the merged state and install it on the test fleet

## 6. Docs

- [ ] 6.1 `operators/orchestration/ansible.mdx`: installing a release, running from a checkout, the wrapper, the breaking note on the URL variables
- [ ] 6.2 Changelog entry with update steps for operators who keep their own playbook copy
