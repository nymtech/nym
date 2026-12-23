# Design: Replace nym-node-cli.py with a Local Run of the Playbook

## Context

What `nym-node-cli.py` does today, in order: collects values (flags, prompts, `env.sh`), installs packages, downloads and initialises `nym-node`, writes the service file, sets up `ufw` on nodes without tunnels, runs the nginx script on gateways, starts the node, prints the bonding prompt, runs NTM on exit gateways and WireGuard entry gateways, and runs the bridge script when WireGuard is on. Each of these steps has a role after the three earlier changes.

## Decisions

### Flags map to variables one to one

| `nym-node-cli.py` | `nym-node-setup` | Playbook variable |
|---|---|---|
| `--mode` | `--mode` | `mode` |
| `--wireguard-enabled` | `--wireguard` | `wireguard_enabled` |
| `--hostname`, `--email`, `--location`, `--moniker`, `--description` | same | same names |
| `--public-ip`, `--public-ipv6` | same | `public_ip`, `public_ipv6` |
| `--https-port` | `--set nginx_https_port=...` | `nginx_https_port` |
| `--host-ssh-port` | `--set` | the `firewall` role's SSH port variable |
| `--nym-node-binary` | `--set` | a download URL variable in the `nym` role, with a SHA-256 that the operator gives |
| `--env` | none | the saved values file |
| `--uplink-dev`, `--uplink-dev-v4`, `--uplink-dev-v6` | none | not needed with nftables |
| `--dev <branch>` | none | developers run from a checkout |

Task 1.1 completes the table from the script's argument parser.

### Saved values

`/etc/nym/setup-vars.yml`, mode `0600`, written by the wrapper before each run: the saved values, overlaid by the flags of this run. When the file does not exist and an `env.sh` of `nym-node-cli.py` does, the wrapper converts its `export NAME=value` lines once, by the same table.

### Bonding details

The last play of the local run is the `postinstall` role, which prints the bonding details and the signing step as `bond.yml` does today. `nym-node-setup --bond` runs only that.

### Changed defaults, without a surprise switch

The `firewall` role's default becomes `nft`. One task decides the effective value when the operator has not set `nym_firewall`: a host with the chain `NYM-EXIT` in `iptables` and no table `inet nym` counts as `ntm`, and the role prints the switch instructions. A fresh host counts as `nft`. An explicit value always wins.

`nym_bridge_setup` needs no such rule: both values manage the same files, so the default changes for every host.

### The notice in nym-node-cli.py

About ten lines at the start of `main`: build the `nym-node-setup` command from the parsed arguments and print it with a link to the docs. No other change to the script.

## Risks

| Risk | Answer |
|---|---|
| A value of `env.sh` has no variable | Task 1.1 lists every name the scripts read; an unknown name is printed and skipped |
| Operators read the notice as an error | It is printed as information and says that the installation continues |
