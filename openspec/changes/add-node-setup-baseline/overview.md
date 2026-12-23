# Nym node setup: from three script paths to one Ansible collection

Today three setup paths (A manual, B `nym-node-cli.py`, C Ansible) all end in the same shell scripts: 5,882 lines of shell and Python, with the nginx setup kept twice and code fetched from `develop` at run time.

Proposal: every path runs the roles of one Ansible collection. NTM becomes an nftables file loaded in one step, the bridge script a role, and `nym-node-cli.py` a local run of the same playbook. Six phases, one PR each, each behind a switch and tested against today's behaviour with real traffic.

## Now: three paths, one pile of scripts

```mermaid
%%{init: {"flowchart": {"wrappingWidth": 600}}}%%
flowchart TB
    A["<b>A · Manual</b><br/>Operator runs the NTM, bridge<br/>and nginx scripts by hand"]
    B["<b>B · nym-node-cli.py</b><br/>1,391 lines; downloads the scripts<br/>from develop and runs them"]
    C["<b>C · Ansible</b><br/>nginx role is native; tunnel and quic<br/>roles download and run the scripts"]
    S["<b>Shell scripts: to be removed</b><br/>NTM 2,245 lines · quic_bridge_deployment.sh 844<br/>setup-nginx-proxy-wss.sh 778 · five small scripts 624<br/>The nginx setup also exists as the Ansible nginx role (1,265 lines)"]
    A --> S
    B --> S
    C --> S
    classDef old fill:#ffe0c2,stroke:#d9730d,color:#1f2328
    class S old
```

## After: three entry points, one set of roles

```mermaid
%%{init: {"flowchart": {"wrappingWidth": 600}}}%%
flowchart TB
    A["<b>A · Manual + local run</b><br/>Runs only the parts needed:<br/>-t firewall, -t bridge"]
    B["<b>B · One node: nym-node-setup</b><br/>Flags, local run, lists missing values<br/>Replaces nym-node-cli.py"]
    C["<b>C · Orchestration</b><br/>Same roles from a control machine,<br/>no scripts"]
    R["<b>One Ansible collection: new</b><br/>nymtech.nym_node: code under ansible/, shipped with<br/>the monorepo's releases, with a checksum<br/>Roles: nym · nginx/TLS · firewall (nftables, replaces NTM;<br/>ufw elsewhere) · bridge · check"]
    A --> R
    B --> R
    C --> R
    classDef new fill:#d3f2dc,stroke:#1a7f37,color:#1f2328
    class R new
```

## Phases

One PR each. The old path stays the default until the new one has run on canary nodes.

```mermaid
%%{init: {"flowchart": {"wrappingWidth": 600}}}%%
flowchart TB
    P0["<b>0 · Baseline and tests</b><br/>27 requirements for what setup must keep; tests on today's scripts"]
    P1["<b>1 · Collection and release</b><br/>Release asset with checksum, nym-node-setup, nothing fetched from develop"]
    P2["<b>2 · Firewall on nftables</b><br/>One file, loaded in one step. Switch ntm or nft, with a way back"]
    P3["<b>3 · Bridge role</b><br/>Pinned release, same QUIC key. Switch script or role"]
    P4["<b>4 · One-node setup</b><br/>nym-node-setup takes over; new defaults for fresh hosts"]
    P5["<b>5 · Scripts retired</b><br/>Stubs for one release, then deleted. One setup page"]
    P0 --> P1 --> P2 --> P3 --> P4 --> P5
```

## What the review found, and what changes

| Today | After |
|---|---|
| Scripts that run as root are fetched from `develop` on every run | Roles ship in a versioned release with a checksum |
| `nym-node` and the bridge are installed without a checksum | `nym-node` checked against `hashes.json`; bridge pinned like lego |
| The exit policy is rebuilt rule by rule and is incomplete while it runs | One file, loaded in one atomic step |
| NAT needs the uplink's name, which is hard to detect on some hosts (#7546) | NAT on traffic from the tunnels; no uplink name |
| The same logic in a script, `nym-node-cli.py` and a role | One implementation behind all three paths |
| A deploy always reports changes; a dry run says nothing | A second run changes nothing; `--check --diff` works |

## Risks

- Lock-out at the firewall switch: SSH port detection, a stop on undeclared open ports, a timed revert
- Old playbook copies fetch the scripts from `develop`: they stay through phase 4, then fail with a clear message
- ufw and nftables on one host: one or the other by node mode; the role touches only its own table
- The exit policy must match today's: the same traffic tests run on the old and the new path

## Guardrails against code growth

- Supported OS releases and node modes written down
- Anything else: one clear stop message, no parsing
- Review findings outside that: out of scope for these roles
- Diagnostics in `check.yml`, not in the deploy
- A line budget per role, checked in CI
- Done = same traffic as today, a second run changes nothing, every OS and node mode passes in VMs

## How operators get Ansible

| Option | For | Against |
|---|---|---|
| **Collection + `nym-node-setup` (proposed)** | Standard; versioned; checksum | Older OS releases need a venv for ansible-core |
| One binary | A single file | Fragile: Ansible runs its modules as Python |
| Distro package of the roles | Nothing extra to install | No such package; version differs per OS |

## Decisions

**Made**

- [x] Firewall: nftables replaces NTM (exit gateways, WireGuard entry gateways); ufw stays on nodes without NTM
- [x] Collection: in the monorepo, ships with its releases; code for `git pull` stays under `ansible/`
- [x] OpenSpec folder: `openspec/` at the repo root, with the repo's own rules

**Open**

- [ ] Lowest ansible-core version we support?
- [ ] Which OS releases do we support?
- [ ] `nym-node-cli.py`: thin wrapper, or removed?
- [ ] Exit policy list: where it lives, who changes it?
- [ ] Reviewers: which operators do we invite?
- [ ] Inbound port 53 is open today. Does a node service need it?
- [ ] DNS and ping to a blocked range pass today. Keep?
- [ ] Names: release tag prefix (`nym-node-ansible-vX.Y.Z`?) and the one-node command (`nym-node-setup`?)
- [ ] Bridge releases: will they publish a SHA-256?

## The OpenSpec

Six change folders in `openspec/changes/`, 61 requirements:

1. `add-node-setup-baseline`
2. `add-node-setup-collection`
3. `replace-ntm-with-nftables`
4. `replace-bridge-script-with-role`
5. `replace-node-cli-with-local-run`
6. `retire-setup-scripts`
