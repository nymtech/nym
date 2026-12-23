# Design: Replace the Bridge Script with a Role

## Context

What `full_bridge_setup` does today: checks the host (`amd64`, glibc 2.34 or newer, required commands), finds the node's config, decides between a fresh setup and an upgrade, backs up `/etc/nym` and the binaries on an upgrade, finds and installs the release package with `apt-get`, creates the config with `bridge-cfg --gen` on a fresh host, adds the TLS and SSH transports and the extra listeners on 443 and 2222 when the ports are free, sets the bridge's address, refreshes the client parameters, checks that the QUIC key did not change, writes the service, restarts and verifies. A failed step on an upgrade restores the backup.

## Decisions

### A pin, like lego

`bridge_version` and `bridge_sha256` in the role's defaults name the release and the SHA-256 of its `amd64` package. A pull request moves both. The SHA-256 is taken from the release's published checksum when the bridges team publishes one, and computed from the release asset at pin time until then. The lookup of the newest release and of the old `nymtech/nym-bridges` repository has no counterpart.

### The role calls bridge-cfg; it does not edit TOML

Config and keys are created by `bridge-cfg`, as today. Task 1.1 settles, with the bridges team, the smallest set of `bridge-cfg` calls that is safe to repeat: one that creates a missing config, and one that applies the transports from variables. The role does not append to or rewrite `bridges.toml` with text edits.

Variables with today's defaults: QUIC on UDP 4443, TLS on TCP 4443, SSH on TCP 4422, extra TLS on 443 and extra SSH on 2222 when the port is free, and switches that match `--no-tls-ssh` and `--no-extra-ports`.

### Backup and restore as a block

On an upgrade, the tasks from the package install to the verification run in a `block`. Before it, the role copies `/etc/nym` and the two binaries to a dated backup folder, as the script does. The `rescue` restores both, starts the previous bridge and fails the play with the failed step's name. The QUIC key check is the last task of the block.

### The node's config comes from the nym role

The role reads `nym_node_config_file`. `resolve_nym_node_config` and the prompt have no counterpart.

### The switch

`nym_bridge_setup: script` runs the `quic` role as today. `role` runs the `bridge` role. No migration step is needed: both manage the same files.

### Size

The role stays under 200 lines. CI fails above that.

## Open questions

| Question | Default in this design |
|---|---|
| Will bridge releases publish a SHA-256? | The pin works either way |
| Does `bridge-cfg` have a call that applies transports without regenerating keys? | Task 1.1. Until it is answered, the role keeps the script's sequence |

## Risks

| Risk | Answer |
|---|---|
| The role's call sequence differs from the script's on an edge the script handles | The bridge VM cases run both paths and compare config, key and ports |
| A pin lags a bridge release that operators need | Moving the pin is one pull request; `bridge_version` and `bridge_sha256` can be set in the inventory |
