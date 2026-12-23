# Design: Replace NTM with an nftables Ruleset

## Context

What NTM's `complete_networking_configuration` does today, in order: `nym_tunnel_setup` (forwarding sysctls, NAT and forward rules for `nymtun0` and `nymwg`, inbound ping and port 53), `configure_network_firewall` (take-over from `ufw`, the node's inbound ports, default drop), `exit_policy_install` (chain `NYM-EXIT`: DNS and ping, 136 port entries for TCP and UDP, the port 465 rate limit, blocked ranges from the published list, final reject), then checks and tests. Rules are saved to `/etc/iptables/rules.v4` and `rules.v6`, and `iptables-persistent` loads them at boot.

A sketch ruleset (at the end of this file) was tested in network namespaces on IPv4, with a client behind a stand-in `nymwg`, a gateway and a server:

| Case | Result |
|---|---|
| Allowed port 80 | Connected; the server saw the gateway's address |
| Port 6881, off the list | Refused |
| Port 80 in a blocked range | Refused |
| Port 465 | Connected |
| Inbound port 5555 on the gateway | No answer |
| Second load of the same file | Same ruleset, one table |
| Uplink interface named in the file | Never |

IPv6 was not tested: the test environment has none. The VM tests of `add-node-setup-baseline` cover it.

## Decisions

### One table, one file, loaded atomically

The role renders `/etc/nym/firewall.nft` from one template. The file starts with `table inet nym` and `delete table inet nym`, then defines the table again, so `nft -f` replaces the table in one transaction and touches nothing else. The role runs `nft -c -f` on the new file first. `nym-firewall.service` runs `nft -f` on the file at boot.

The file is not `/etc/nftables.conf`. That file starts with `flush ruleset` on Debian and Ubuntu, which would remove Docker's and the operator's tables.

### No uplink name

The NAT rule is `iifname @tunnels oifname != @tunnels masquerade`: traffic that came in from a tunnel and leaves through any other interface. The forward rule sends the same traffic to the exit policy. The kernel's routing picks the interface. `detect_uplink_interface`, `NETWORK_DEVICE*`, `remove_rules_on_bogus_uplink` and `remove_duplicate_rules` have no counterpart.

The tunnel interfaces are matched by name, so the file loads before `nym-node` has created them.

### How today's rules map

| Today (`iptables`) | In `inet nym` |
|---|---|
| `nat POSTROUTING -o <uplink> -j MASQUERADE` | `postrouting`: `iifname @tunnels oifname != @tunnels masquerade` |
| `FORWARD -i <tunnel> -o <uplink> -j NYM-EXIT` | `forward`: `iifname @tunnels oifname != @tunnels jump exit_policy` |
| `FORWARD -i <uplink> -o <tunnel> --state RELATED,ESTABLISHED -j ACCEPT` | `forward`: `oifname @tunnels ct state established,related accept` |
| `NYM-EXIT`: DNS and ping accepts | `exit_policy`: same, first |
| `NYM-EXIT`: one rule for each range of the list | `exit_policy`: `ip daddr @blocked4 reject`, `ip6 daddr @blocked6 reject` |
| `NYM-EXIT`: 136 entries, four rules each | `exit_policy`: `meta l4proto { tcp, udp } th dport @exit_ports accept` |
| `NYM-EXIT`: port 465 with `hashlimit` by source | `exit_policy`: a meter by source address, 30 a minute, burst 60, then `reject with tcp reset` |
| `NYM-EXIT`: final `REJECT` | `exit_policy`: `reject with icmpx port-unreachable` |
| `INPUT` rules with the comment `NYM-NETWORK-FW`, policy `DROP` | `input`: `policy drop`, `tcp dport @host_tcp accept`, `udp dport @host_udp accept` |
| `INPUT -i nymwg` TCP 51830 | `input`: `iifname "nymwg" tcp dport 51830 accept` |
| ICMPv6 types for neighbour discovery and the rest | `input`: the same types, as one set |

The forward chain's policy is `accept`, and it acts only on tunnel traffic. Other forwarded traffic, such as Docker's, is left to its own tables. This matches today, where NTM leaves the forward policy as it finds it.

### Data

- `exit_ports`: the 136 entries of `PORT_MAPPINGS`, as a YAML file in the role with the service name as a comment. Overlapping ranges merge in the set.
- `blocked4`, `blocked6`: parsed from the published list (`ExitPolicy reject <range>:*` lines). The role downloads it to `/etc/nym/exit-policy.txt`, as today. A failed download keeps the file from the last run. The built-in ranges ship as a file in the role and are used when there is no earlier file.
- `host_tcp`, `host_udp`: the node's ports from one list, `nym_node_ports`, that the `ufw` tasks read too, plus the SSH ports and the operator's extra ports.

The SSH ports are found as NTM finds them: the `sshd -T` ports, the ports that `sshd` listens on, and the port of the connection that runs the play.

### Inbound policy and KEEP

`nym_firewall_input: drop` (default) renders the `input` chain. `keep` leaves it out: the role then manages forwarding, NAT and the exit policy only, and prints the ports the operator has to allow in their own firewall. This is `HOST_INPUT_POLICY=KEEP`.

### The operator's own ports are declared, not parsed

NTM copies an operator's `ufw` rules into `iptables` rule by rule (`migrate_ufw_rules`). The role does not. It lists the inbound ports that are open today and are neither node ports nor in `firewall_extra_tcp_ports` or `firewall_extra_udp_ports`, and stops with that list. The operator adds them to the inventory, or runs once with `firewall_close_undeclared=true`. This is a few lines in place of a rule translator, and the result is in the inventory, where the next host gets it too.

### The switch

`nym_firewall: ntm` runs the `tunnel` role as today. `nym_firewall: nft` on a host that still has NTM's rules:

1. List undeclared open inbound ports; stop when there are any.
2. Save `iptables-save` and `ip6tables-save` output to `/etc/nym/firewall-backup/<date>/`. On a host with an active `ufw`, save its state too and disable it, as NTM does.
3. Render and check the file.
4. Start a transient timer that restores the backup after `firewall_revert_seconds` (default 120).
5. Load the table. Both rule sets now enforce the same policy.
6. Remove NTM's rules: the `NYM-EXIT` chain and its jumps, the `MASQUERADE` and forward rules for the tunnels, the `INPUT` rules with the comment `NYM-NETWORK-FW`, and set the `INPUT` policy to `ACCEPT` when no other rule is left in it.
7. Reconnect to the node. On success, stop the timer.
8. Enable `nym-firewall.service`. Save the remaining `iptables` rules when there are any, and disable `netfilter-persistent` when there are none.

Later runs skip 1, 2 and 6. Steps 4 and 7 run whenever the `input` chain changes.

Back to `ntm`: restore the backup with `iptables-restore`, delete the table, disable the unit.

### Second run and dry run

The file is a `template` task and the load is a handler, so an unchanged host reports no change, and `--check --diff` shows the diff of the file. The `ufw` tasks stop using `command`.

### The check playbook

`check.yml` reads: the two forwarding sysctls, `nft list table inet nym` against a check-mode render of the template, the unit's state, the tunnel interfaces, the node service. With `check_probe=true` it fetches a page through each tunnel interface. This replaces NTM's `check_*`, `exit_policy_status`, `exit_policy_tests`, `exit_policy_test_connectivity`, `perform_pings` and the two `joke_*` commands.

### Size

The role, with its template and data loader, stays under 300 lines, not counting the port list. CI fails above that.

## Open questions

| Question | Default in this design |
|---|---|
| DNS and ping from a tunnel to a blocked range pass today, because their rules come first. Keep? | Keep the order, for parity. A change is one moved line |
| Inbound port 53 is open on every interface today (`configure_dns_and_icmp_wg`). Does a node service listen there? | Not rendered. Add it to `nym_node_ports` when a service needs it |
| Traffic between two clients inside `nymwg` follows the host's forward policy today | Same: no rule for it |
| The planned option without P2P ports | A second port file and a variable that picks the set. Not in this change |
| The ruleset an operator already runs (nympod, `ansible/roles/firewall`) | Task 1.2 compares it with the sketch before the role is written |

## Risks

| Risk | Answer |
|---|---|
| The switch locks the operator out | Timed revert, SSH port detection, and the stop on undeclared ports |
| NTM's rule shapes on old nodes differ from what step 6 removes | Step 6 removes by chain and comment, and the check playbook then looks for leftover rules that name a tunnel |
| An old kernel lacks a feature of the ruleset | The VM matrix runs Ubuntu 22.04 and Debian 12; `nft -c` fails before the load |
| `ufw` and nftables on one host both filter | The role uses one or the other by node mode, and disables `ufw` on gateways with tunnels as NTM does |
| IPv6 behaviour differs from the IPv4 tests | VM tests with IPv6 before the default flips |

## Sketch ruleset

Ports and ranges are shortened. This is the file that was tested, not the final template.

```
table inet nym
delete table inet nym

table inet nym {
  set tunnels { type ifname; elements = { "nymtun0", "nymwg" } }
  set exit_ports { type inet_service; flags interval; elements = { 22, 53, 80, 443, 1080-2080, 12000-65535 } }
  set blocked4 { type ipv4_addr; flags interval; elements = { 5.188.10.0/23, 198.51.100.0/24 } }
  set blocked6 { type ipv6_addr; flags interval; elements = { 2001:db8:bad::/48 } }
  set host_tcp { type inet_service; elements = { 22, 80, 443, 1789, 1790, 2222, 4422, 4443, 8080, 8443, 9000, 9001, 41264 } }
  set host_udp { type inet_service; elements = { 4443, 51822, 51264 } }

  chain input {
    type filter hook input priority filter; policy drop;
    ct state established,related accept
    iif "lo" accept
    icmp type echo-request accept
    meta l4proto ipv6-icmp accept
    udp sport 67 udp dport 68 accept
    udp sport 547 udp dport 546 accept
    tcp dport @host_tcp accept
    udp dport @host_udp accept
    iifname "nymwg" tcp dport 51830 accept
  }

  chain forward {
    type filter hook forward priority filter; policy accept;
    iifname @tunnels oifname != @tunnels jump exit_policy
    oifname @tunnels ct state established,related accept
  }

  chain exit_policy {
    meta l4proto { tcp, udp } th dport 53 accept
    icmp type { echo-request, echo-reply } accept
    meta l4proto ipv6-icmp accept
    ip daddr @blocked4 reject with icmp port-unreachable
    ip6 daddr @blocked6 reject with icmpv6 port-unreachable
    meta l4proto { tcp, udp } th dport @exit_ports accept
    tcp dport 465 ct state established,related accept
    tcp dport 465 ct state new meter smtps { ip saddr limit rate 30/minute burst 60 packets } accept
    tcp dport 465 reject with tcp reset
    reject with icmpx port-unreachable
  }

  chain postrouting {
    type nat hook postrouting priority srcnat; policy accept;
    iifname @tunnels oifname != @tunnels masquerade
  }
}
```

The final template narrows `meta l4proto ipv6-icmp accept` in `input` to the types NTM accepts today, and adds an IPv6 meter for port 465.
