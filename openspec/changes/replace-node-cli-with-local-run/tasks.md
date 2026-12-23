# Tasks: Replace nym-node-cli.py with a Local Run of the Playbook

Starts after `replace-ntm-with-nftables` and `replace-bridge-script-with-role` have passed their canary steps.

## 1. Wrapper

- [ ] 1.1 Complete the flag and `env.sh` tables of `design.md` from `nym-node-cli.py`'s argument parser and the scripts' variables
- [ ] 1.2 Saved values in `/etc/nym/setup-vars.yml`; one-time conversion of `env.sh`
- [ ] 1.3 Bonding details at the end of the local run, and `--bond`
- [ ] 1.4 Keep the wrapper within its 60 lines; anything more belongs in a role

## 2. Defaults

- [ ] 2.1 `nym_firewall` default `nft`, with the rule that a gateway with NTM's rules stays on NTM until the operator sets the switch
- [ ] 2.2 `nym_bridge_setup` default `role`

## 3. nym-node-cli.py

- [ ] 3.1 Print the matching `nym-node-setup` command at the start

## 4. Tests

- [ ] 4.1 VM matrix: `nym-node-setup` on a fresh host for each OS and node mode passes the baseline tests
- [ ] 4.2 A second run with one changed flag; take-over of a node set up by `nym-node-cli.py`, with the same identity
- [ ] 4.3 An existing NTM gateway under the new default keeps NTM; a fresh one gets nftables

## 5. Docs

- [ ] 5.1 Node setup pages and the tools page lead with `nym-node-setup`; the manual pages show the single-part runs with tags
- [ ] 5.2 Changelog entry and an announcement on the operator channels
