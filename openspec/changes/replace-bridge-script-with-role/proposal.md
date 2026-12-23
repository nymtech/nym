# Replace the Bridge Script with a Role

## Why

The Ansible `quic` role downloads `quic_bridge_deployment.sh` (844 lines) and runs it on every deploy. The script looks up the newest bridge release at run time and installs its package without a checksum. Every deploy therefore reports a change, a dry run cannot say what would happen, and what gets installed depends on the day. The script's own care for operators is worth keeping: it refuses hosts that cannot run the bridge, keeps the QUIC key across upgrades, and restores a backup when an upgrade fails.

## What Changes

- A new `bridge` role does what the script does, as Ansible tasks: host checks, install of a pinned bridge release with a checked SHA-256, config and keys on a first run, transports from variables, the service, and a backup that is restored when a step fails.
- The role takes over a bridge that the script set up, with the same key and config.
- A switch, `nym_bridge_setup`, with the values `script` (default in this change) and `role`.
- The role reads the node's config path from the `nym` role's variables. It has no prompt and no lookup of its own.
- The bridge script is not changed or removed here. `retire-setup-scripts` removes it.

## Non-goals

- No change to the bridge, its config format or its transports' defaults.
- No firewall change by the role. The `firewall` role opens the bridge's ports.
- No `arm64` support. The bridge package is `amd64` only.

## Capabilities

### Modified Capabilities

- `node-bridge-setup`: adds the pinned and checked release, the take-over from the script, and the second-run behaviour.

## Impact

- New `ansible/nym-node/roles/bridge/`. The `quic` role stays for `nym_bridge_setup: script`.
- The bridge VM cases of `add-node-setup-baseline` run against both values of the switch.
- Each bridge release needs one pull request that moves the pin, as lego does today.
- Docs: the bridge section of the node configuration page, the Ansible page, the changelog.
