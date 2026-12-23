# Tasks: Replace NTM with an nftables Ruleset

Starts after `add-node-setup-baseline` is archived and `add-node-setup-collection` is merged.

## 1. Before the role

- [ ] 1.1 Settle the open questions of `design.md` with the node team and two operators, and record the answers there
- [ ] 1.2 Compare the sketch ruleset with the nftables setup an operator runs today (nympod), and take what is better
- [ ] 1.3 Convert `PORT_MAPPINGS` to a YAML file, with a test that the set of ports equals NTM's

## 2. Role

- [ ] 2.1 `roles/firewall`: template for `/etc/nym/firewall.nft`, `nft -c` check, load handler, `nym-firewall.service`
- [ ] 2.2 Blocked ranges: download, keep the last good file, built-in ranges, parse into the two sets
- [ ] 2.3 Node ports from one list `nym_node_ports`; SSH port detection; `firewall_extra_tcp_ports` and `firewall_extra_udp_ports`; `nym_firewall_input: drop|keep`
- [ ] 2.4 Move the `ufw` tasks from the `nym` role into the `firewall` role, reading `nym_node_ports`, with no `command` task
- [ ] 2.5 Tags: `firewall`, with `tunnel`, `ntm` and `network_tunnel_manager` as aliases

## 3. Switch

- [ ] 3.1 `nym_firewall: ntm|nft`, default `ntm`; `ntm` runs the `tunnel` role unchanged
- [ ] 3.2 Preflight: list undeclared open inbound ports and stop; `firewall_close_undeclared`
- [ ] 3.3 Backup, timed revert, load, removal of NTM's rules, reconnect, cancel of the revert
- [ ] 3.4 Switch back to `ntm`

## 4. Check playbook

- [ ] 4.1 `playbooks/check.yml` with the items of `node-setup-checks`, and `check_probe`
- [ ] 4.2 Compare the loaded table with a check-mode render

## 5. Tests

- [ ] 5.1 Run the traffic tests of `add-node-setup-baseline` with `nym_firewall: nft`; every case passes that passes with `ntm`
- [ ] 5.2 New cases: probe during a reload, the host's own traffic from a second address, nexthop-object and multipath default routes, a failed list download on a second run
- [ ] 5.3 VM cases: switch on a node set up by NTM, switch back, lock-out with revert, undeclared port, Docker next to the role, `ufw` installed later and a reboot, IPv6
- [ ] 5.4 Second run reports `changed=0`; `--check --diff` shows a changed port
- [ ] 5.5 Line budget check in CI

## 6. Canary and docs

- [ ] 6.1 Switch the test fleet's exit gateways and WireGuard entry gateways to `nft`; run `check.yml` and the gateway probe on each
- [ ] 6.2 Docs: routing configuration, the Ansible page, a changelog entry with the switch steps and the way back
- [ ] 6.3 Invite operators to switch canary nodes, and collect results before `replace-node-cli-with-local-run` changes the default; the node team sets how long
