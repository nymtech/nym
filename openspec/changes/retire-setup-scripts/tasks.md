# Tasks: Retire the Setup Scripts

Starts when the test fleet and the canary operators run `nym_firewall: nft` and `nym_bridge_setup: role`, and after an announcement on the operator channels.

## 1. Stubs

- [ ] 1.1 Replace `network-tunnel-manager.sh`, `quic_bridge_deployment.sh`, `setup-nginx-proxy-wss.sh`, `nym-node-cli.py` and the five small scripts by stubs that print the replacing command and exit with an error
- [ ] 1.2 Test: each stub exits non-zero, prints its command, and runs no other command

## 2. Roles

- [ ] 2.1 Remove the `tunnel` and `quic` roles and the values `ntm` and `script` of the two switches
- [ ] 2.2 Add the stop for gateways that still have NTM's rules
- [ ] 2.3 Remove `scripts/nym-node-setup/tests/` and `ansible/nym-node/tests/lego_pin_matches.sh`; keep `lego_pin.yml`

## 3. Specs

- [ ] 3.1 Add `MODIFIED` deltas for the requirements of `gateway-ip-certificates` and `gateway-web-tls` that name `setup-nginx-proxy-wss.sh`, with their `NYM-REQ` numbers
- [ ] 3.2 Add `MODIFIED` or `REMOVED` deltas, with their `NYM-REQ` numbers, for the requirements whose wording no longer fits: "nym-node-cli.py names its replacement and still works", "A gateway set up by NTM keeps NTM until its operator switches it", and any baseline scenario that names a script

## 4. Docs

- [ ] 4.1 One setup page with the three entry commands; update the 16 operator pages and snippets that name a script
- [ ] 4.2 Add the script names to the docs check, with the changelog excluded
- [ ] 4.3 Changelog entry marked as breaking, with the switch guide

## 5. One release later

- [ ] 5.1 Delete the stubs and `scripts/nym-node-setup/`
