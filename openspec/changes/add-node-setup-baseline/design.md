# Design: Add a Baseline for Node Setup

The plan for all six changes, with diagrams, is in the wiki document "Nym node setup simplification: review and proposal". This file records what the baseline covers, what it leaves out, and how it is tested.

## Context

Figures from the head of #7546 (`e7b61c17e`, merged as `053a6e54c`):

| File | Lines | Role today |
|---|---|---|
| `scripts/nym-node-setup/network-tunnel-manager.sh` | 2,245 | Forwarding, NAT, host firewall, exit policy, 20 commands |
| `scripts/nym-node-setup/nym-node-cli.py` | 1,391 | Runs the other scripts in order for one node |
| `scripts/nym-node-setup/quic_bridge_deployment.sh` | 844 | Bridge install and upgrade |
| `scripts/nym-node-setup/setup-nginx-proxy-wss.sh` | 778 | The same job as the Ansible `nginx` role |
| Five small scripts | 624 | Packages, node download and init, environment file, service file, start |
| `ansible/nym-node` roles and playbooks | about 4,600 | The `tunnel` and `quic` roles download and run NTM and the bridge script |

The supported hosts for these requirements are Ubuntu 22.04, 24.04 and 26.04 and Debian 12 and 13, in the four node modes: mixnode, entry gateway, entry gateway with WireGuard, exit gateway.

## Decisions

### Requirements state behaviour that a test can see on a node

A requirement says what a client, a host on the internet or the operator observes. It names no script, chain or rule. The same requirement then holds for `iptables` and for nftables, and the same test runs before and after each later change.

### Inventory of today's functions

"Kept" functions have a requirement in this change. The other outcomes are decided in the change named in the last column.

| Function today | Source | Outcome | Decided in |
|---|---|---|---|
| IP forwarding, persistent | NTM `adjust_ip_forwarding` | Kept | this change |
| NAT and forwarding for `nymtun0` and `nymwg` | NTM `apply_iptables_rules`, `setup_nat_rules` | Kept | this change |
| Exit policy: port list (136 entries), blocked ranges, DNS and ping, 465 rate limit, final reject | NTM `exit_policy_install` | Kept | this change |
| Built-in ranges when the list cannot be downloaded | NTM `apply_spamhaus_blocklist` | Kept as "never empty" | this change |
| Host firewall: inbound dropped except the node's ports | NTM `configure_network_firewall` | Kept | this change |
| SSH port detection | NTM `detect_ssh_ports` | Kept | this change |
| `HOST_INPUT_POLICY=KEEP` | NTM | Kept | this change |
| Take-over from `ufw` with a backup, refusal when `ufw` denies outgoing | NTM `migrate_from_ufw`, `ufw_takeover_preflight` | Kept; the rule migration changes | `replace-ntm-with-nftables` |
| Rules loaded at boot | NTM, `iptables-persistent` | Kept; the loader changes | `replace-ntm-with-nftables` |
| Uplink detection, `NETWORK_DEVICE*` overrides | NTM `detect_uplink_interface` | Dropped | `replace-ntm-with-nftables` |
| Cleanup of duplicate rules and of rules on wrong uplink names | NTM `remove_duplicate_rules`, `remove_rules_on_bogus_uplink` | Dropped | `replace-ntm-with-nftables` |
| Status, check and test commands (8), "joke" fetches (2) | NTM | Moved to a check playbook | `replace-ntm-with-nftables` |
| `exit_policy_clear` | NTM | Kept as a role variable | `replace-ntm-with-nftables` |
| Log file `/var/log/nym/network_tunnel_manager.log` | NTM | Dropped | `replace-ntm-with-nftables` |
| Host checks: `amd64`, glibc 2.34 | Bridge script | Kept | this change |
| Config and keys once, QUIC key kept, backup and restore | Bridge script | Kept | this change |
| Default and extra transports | Bridge script | Kept | this change |
| Release lookup, also in `nymtech/nym-bridges` | Bridge script | Changed to a pin with a checksum | `replace-bridge-script-with-role` |
| Prompt for the node's config path | Bridge script | Dropped | `replace-bridge-script-with-role` |
| Certificates, vhosts, WSS announcement, landing page | nginx script and role | Kept | `add-gateway-pq-tls`, `add-gateway-ip-certificates` |
| Packages, time sync | Small scripts, `base` role | Kept, shorter list | `add-node-setup-collection` |
| Node download and first init | Install script, `nym` role | Kept, with a checksum | `add-node-setup-collection` |
| `env.sh`, prompts, `--dev` | `nym-node-cli.py` | Changed or dropped | `replace-node-cli-with-local-run` |
| Bonding details and signing | `nym-node-cli.py`, bond playbooks | Kept | `replace-node-cli-with-local-run` |
| Node identity checks | `nym` role, two scripts | Kept | this change |

Task 1.1 completes this table function by function. A function that is not in the table when a later change removes its code is a defect of that change.

### Behaviour that is left out on purpose

These are true of today's code and are not requirements. A later change may keep or change them, and says so in its own design.

| Behaviour today | Why it is not a requirement |
|---|---|
| NAT applies to all traffic that leaves the uplink, also the host's own | Only tunnel traffic needs it |
| The exit chain is emptied and refilled rule by rule on each run, with the final reject last | A side effect of `iptables`. While it refills, traffic falls through to the host's forward policy |
| DNS and ping from a tunnel also pass to a blocked range, because their rules come first | Rule order, not a stated intent. `replace-ntm-with-nftables` decides it |
| Inbound port 53 (TCP and UDP) is accepted on every interface (`configure_dns_and_icmp_wg`) | No node service is known to listen there. Open question for `replace-ntm-with-nftables` |
| The built-in list has exactly four ranges | The requirement is that the set is never empty |
| NTM and the bridge script are downloaded from `develop` on every deploy | A supply-chain risk, removed by `add-node-setup-collection` |
| `nym-node`, `nym-cli` and the bridge package are installed without a checksum | Same |
| Build tools and editor packages are installed on every node | Not needed by the node |

### Tests

| Area | Test | Runs |
|---|---|---|
| Exit routing and exit policy | Traffic tests in network namespaces: a client behind a stand-in `nymwg`, a gateway, a server. Each scenario of `node-exit-routing` is one case | Locally and in CI, as root, no VM |
| Host firewall | The same harness, with connections from the server side to the gateway | Locally and in CI |
| Reboot persistence, `ufw` take-over, IPv6 | The VM harness in `ansible/nym-node/tests/vm`, one VM for each OS | On demand and before a release |
| Node identity | `ansible/nym-node/tests/node_id_guard.sh`, `scripts/nym-node-setup/tests/node_config_lookup.sh` | Locally and in CI |
| Bridge | VM cases: fresh setup, upgrade with the same key, failed upgrade | On demand and before a release |
| Setup paths | The VM matrix: each OS with each mode, set up with the playbook | Before a release |

A test takes the setup command as a parameter. Today that is NTM or the playbook with the `tunnel` role. After `replace-ntm-with-nftables` it is the `firewall` role. The cases do not change.

A scenario that fails on today's code is recorded as a known defect in this file, with the decision to fix it now or in the change that replaces the code. It is not removed from the specification.

## Risks

| Risk | Answer |
|---|---|
| The sandbox for the namespace tests has no IPv6 | IPv6 scenarios run in the VM harness |
| A requirement pins something operators do not rely on | Each requirement is reviewed by an operator before the archive |
| The inventory misses a function | Task 1.1 goes through every function by name; the later changes check their removals against it |
