# Add a Baseline for Node Setup

## Why

A Nym node is set up in three ways: by hand with the scripts in `scripts/nym-node-setup/`, with `nym-node-cli.py`, and with the Ansible roles in `ansible/nym-node/`. All three end in the same shell scripts: `network-tunnel-manager.sh` (NTM, 2,245 lines), `quic_bridge_deployment.sh` (844), `setup-nginx-proxy-wss.sh` (778) and five small ones. The same logic is kept in up to three places, and code that runs as root is downloaded from the `develop` branch at run time.

The changes `add-node-setup-collection`, `replace-ntm-with-nftables`, `replace-bridge-script-with-role`, `replace-node-cli-with-local-run` and `retire-setup-scripts` replace the scripts with one set of Ansible roles. None of them may lose a function that operators rely on. Today no specification says what those functions are. They exist only as code.

This change writes them down as requirements, and adds tests that check them on today's code. The later changes are then measured against the same requirements and the same tests.

## What Changes

- New specifications for what node setup does today and must keep doing: node identity, exit routing and the exit policy, the host firewall, the bridge, and the setup paths.
- Tests for these requirements that run against today's scripts and roles: traffic tests in network namespaces, the VM matrix in `ansible/nym-node/tests/vm`, and the identity tests that exist.
- A complete inventory of the functions of NTM, the bridge script, `nym-node-cli.py` and the small scripts, with the outcome of each: kept, changed, moved to a check playbook, or dropped. The first version is in the design.
- No change to any script, role or node.

## Non-goals

- No requirement for TLS, certificates or the WSS announcement. `add-gateway-pq-tls` and `add-gateway-ip-certificates` own those.
- No requirement that pins an accident of today's code. The design lists the behaviours that are left out on purpose, with the reason.
- No change to the exit policy's content. The allowed ports and the blocked ranges stay as they are.
- No requirement about how the code is structured. Requirements state behaviour that a test can observe on a node.

## Capabilities

### New Capabilities

- `node-identity`: setup never creates or starts a second node on a host that has one.
- `node-exit-routing`: forwarding, NAT and the exit policy on exit gateways and WireGuard entry gateways.
- `node-host-firewall`: inbound traffic to the host, on nodes with and without tunnels.
- `node-bridge-setup`: install and upgrade of the bridge.
- `node-setup-paths`: which parts of setup run for which node mode, on every path.

## Impact

- New files under `openspec/changes/add-node-setup-baseline/`.
- New tests under `ansible/nym-node/tests/` and `scripts/nym-node-setup/tests/`, and a CI job that runs the ones that need no VM.
- After the archive, the five specifications appear under `openspec/specs/` and their requirements get `NYM-REQ` numbers.
