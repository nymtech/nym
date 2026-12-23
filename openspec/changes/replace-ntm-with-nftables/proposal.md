# Replace NTM with an nftables Ruleset

## Why

`network-tunnel-manager.sh` (NTM) is 2,245 lines, with 72 functions and more than 200 `iptables` and `ip6tables` call sites. It builds the firewall rule by rule: on each run it empties the exit chain and adds several hundred rules one at a time, with the final reject last, so the policy is incomplete while it runs. Ansible runs it on every deploy. Its NAT rule names the uplink interface, and finding that name needed four rounds of fixes in #7546 (nexthop objects, multipath routes, probe routes, wrong names in old rules). A sketch nftables ruleset of about 50 lines does the same job with no uplink name, and loads in one atomic step.

Operators asked for this directly: nftables is on every supported release, and one of them already runs Nym nodes on a ruleset file.

## What Changes

- A new `firewall` role. On exit gateways and on entry gateways with WireGuard it renders one file, `/etc/nym/firewall.nft`, with one table `inet nym`: NAT for tunnel traffic, the exit policy, and the inbound policy. It checks the file with `nft -c` and loads it with `nft -f`.
- On mixnodes and entry gateways without WireGuard the role keeps `ufw`, as today. Both read the node's ports from one list.
- A unit `nym-firewall.service` loads the file at boot. `iptables-persistent` is no longer needed on these nodes.
- A switch, `nym_firewall`, with the values `ntm` (default in this change) and `nft`. The switch to `nft` saves the current rules, loads the table, removes NTM's `iptables` rules, and can be undone.
- The operator's own inbound ports are declared in variables. The switch stops when it finds open inbound ports that are not declared.
- A read-only `check` playbook replaces NTM's status and test commands.
- The uplink detection, the `NETWORK_DEVICE*` overrides, the cleanup commands and NTM's log file have no counterpart.
- NTM itself is not changed or removed here. `retire-setup-scripts` removes it.

## Non-goals

- No change to the exit policy's content: the same ports, the same blocked ranges, the same rate limit.
- No nftables on mixnodes and entry gateways without WireGuard.
- No management of rules outside the `inet nym` table. Docker's tables and the operator's own tables and `iptables` rules stay as they are.
- No option without P2P ports in this change. The design leaves room for it as a second port set.

## Capabilities

### New Capabilities

- `node-setup-checks`: a read-only report on the state of a node's setup.

### Modified Capabilities

- `node-exit-routing`: adds the atomic load, translation limited to tunnel traffic, independence from the uplink's name, and the last good list of blocked ranges.
- `node-host-firewall`: adds declared extra ports, the stop on undeclared open ports, the timed revert, the switch back, the boot unit and the second-run behaviour.

## Impact

- New `ansible/nym-node/roles/firewall/` and `ansible/nym-node/playbooks/check.yml`. The `tunnel` role stays for `nym_firewall: ntm`.
- The `ufw` tasks move from the `nym` role to the `firewall` role, unchanged in effect.
- The traffic tests of `add-node-setup-baseline` run against both values of the switch.
- Docs: routing configuration, the Ansible page, the changelog.
- Operators: nothing changes until they set `nym_firewall: nft`, or until `replace-node-cli-with-local-run` flips the default.
