# Replace nym-node-cli.py with a Local Run of the Playbook

## Why

`nym-node-cli.py` (1,391 lines) sets up one node by downloading the setup scripts from a branch, `develop` by default, and running them in order. It keeps its own copy of what the Ansible playbook knows: which parts run for which mode, which ports to open, which values are required. It stops to ask questions, and it keeps its values in an `env.sh` file that the scripts source.

After `add-node-setup-collection`, `replace-ntm-with-nftables` and `replace-bridge-script-with-role`, the playbook does everything the scripts do, and `nym-node-setup` runs it on the local host. `nym-node-cli.py` then has nothing of its own left.

## What Changes

- `nym-node-setup` becomes the documented way to set up one node. It covers every node mode from a fresh host to a running node, and prints the bonding details at the end, as the bond playbook does.
- It keeps the values of a run in `/etc/nym/setup-vars.yml` and reuses them on the next run. It reads an existing `env.sh` once, to take over a node that `nym-node-cli.py` set up.
- `nym-node-cli.py` prints a notice with the matching `nym-node-setup` command at its start, and still works.
- The defaults change for fresh hosts: `nym_firewall: nft` and `nym_bridge_setup: role`. A gateway that NTM set up keeps NTM until its operator sets the switch.
- The docs lead with `nym-node-setup` for one node and with the playbook for many.

## Non-goals

- No removal of `nym-node-cli.py` or of any script. `retire-setup-scripts` does that.
- No interactive mode. A missing value is listed, and the run stops.
- No run of the scripts from another branch. Developers run the playbook from a checkout.
- No automatic switch of an existing gateway's firewall.

## Capabilities

### Modified Capabilities

- `node-setup-paths`: adds the full single-node flow, the kept values, the notice in `nym-node-cli.py`, and the rule for the changed defaults.

## Impact

- `nym-node-setup` in `ansible/nym-node/`, role defaults of `firewall` and `bridge`, a notice in `scripts/nym-node-setup/nym-node-cli.py`.
- Docs: the node setup pages, the tools page, the changelog.
- Operators: new nodes get nftables and the bridge role. Existing nodes change only when their operator sets the switches.
