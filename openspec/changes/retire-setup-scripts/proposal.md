# Retire the Setup Scripts

## Why

After `replace-node-cli-with-local-run`, nothing in the roles or the docs needs `network-tunnel-manager.sh`, `quic_bridge_deployment.sh`, `setup-nginx-proxy-wss.sh`, `nym-node-cli.py` or the five small scripts. While they stay, every fix has two places to land again, and operators keep finding the old paths.

Old copies of the playbook and of `nym-node-cli.py` download these scripts from `develop` at run time. Deleting the files would make those copies fail with a download error that explains nothing.

## What Changes

- Each script is replaced by a stub for one release of the collection. The stub prints the command that replaces it and exits with an error. It changes nothing on the host.
- After that release the stubs are deleted, together with the `tunnel` and `quic` roles, the `nym_firewall: ntm` and `nym_bridge_setup: script` values, and the tests that hold the scripts' copies equal.
- A run on a gateway that still has NTM's rules stops with the switch steps.
- The operator docs describe setup once: one page with the three entry commands, and the reference pages behind it.
- The requirements of `gateway-ip-certificates` and `gateway-web-tls` that name `setup-nginx-proxy-wss.sh` are reworded to name the role only.
- **BREAKING** for operators who still run the scripts, an old playbook copy, or NTM on a gateway.

## Non-goals

- No change to what the roles do on a node.
- No removal of the upgrade, OS upgrade, maintenance or CVE playbooks.
- No rewrite of the changelog's history: old entries keep their script names.

## Capabilities

### Modified Capabilities

- `node-setup-paths`: adds the stubs, the stop on gateways that are still on NTM, and the single setup page.

## Impact

- Deleted: `scripts/nym-node-setup/` except the stubs and `landing-page.html` for one release, then all of it; `ansible/nym-node/roles/tunnel`, `roles/quic`; `scripts/nym-node-setup/tests/`; `ansible/nym-node/tests/lego_pin_matches.sh`.
- `MODIFIED` deltas for the requirements that name `setup-nginx-proxy-wss.sh`, written with their `NYM-REQ` numbers once `add-gateway-pq-tls` and `add-gateway-ip-certificates` are archived.
- Docs: the 16 operator pages and snippets that name a script.
- Operators: announced on the operator channels and in the changelog before the stubs merge.
