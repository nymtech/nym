# Tasks: Add a Baseline for Node Setup

## 1. Inventory

- [ ] 1.1 Go through every function of `network-tunnel-manager.sh`, `quic_bridge_deployment.sh`, `nym-node-cli.py` and the five small scripts by name, and add each to the inventory in `design.md` with its outcome
- [ ] 1.2 Have two operators who run exit gateways review the inventory and the "left out on purpose" table

## 2. Traffic tests

- [ ] 2.1 Add `ansible/nym-node/tests/traffic/` with a namespace harness: client, gateway with stand-in `nymwg` and `nymtun0`, server. The setup command is a parameter
- [ ] 2.2 One case for each scenario of `node-exit-routing`: listed port, port off the list, blocked range, DNS, ping, port 465 under and over the limit, second run
- [ ] 2.3 One case for each scenario of `node-host-firewall` that needs no reboot: node port, other port, port 51830 inside and outside the tunnel, SSH on another port, `KEEP`
- [ ] 2.4 Run the cases against NTM as it is. Record every failure in `design.md` as a known defect with a decision

## 3. VM tests

- [ ] 3.1 Add cases to `ansible/nym-node/tests/vm`: rules after a reboot, `ufw` take-over with a backup, refusal when `ufw` denies outgoing, IPv6 forwarding and translation
- [ ] 3.2 Add bridge cases: fresh setup, upgrade with the same QUIC key, failed upgrade restores the backup, `arm64` or old glibc stops
- [ ] 3.3 Run the matrix of Ubuntu 22.04, 24.04, 26.04 and Debian 12, 13 with the four node modes, and record the results

## 4. CI

- [ ] 4.1 Add a workflow that runs the traffic tests, `node_id_guard.sh`, `node_config_lookup.sh` and `ntm_uplink.sh` on pull requests that touch `ansible/nym-node/` or `scripts/nym-node-setup/`
- [ ] 4.2 Run `openspec validate add-node-setup-baseline --strict` in the same workflow

## 5. Archive

- [ ] 5.1 Have an operator review each requirement
- [ ] 5.2 `openspec archive add-node-setup-baseline`, then `python3 openspec/scripts/check_ids.py assign`, and commit the specs and `ids.lock.json`
- [ ] 5.3 In the five later changes, replace each reference to a baseline requirement by its `NYM-REQ` number
