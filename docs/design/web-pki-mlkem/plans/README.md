# Post-quantum TLS for gateways and clients: implementation plans

Design: [../2026-12-07-gateway-pq-tls-design.md](../2026-12-07-gateway-pq-tls-design.md). The design is approved. These plans implement it and do not re-open its decisions.

## Plans

| Plan | Scope |
|---|---|
| [phase-1-gateway-tls.md](phase-1-gateway-tls.md) | nginx ML-KEM tuples on OpenSSL 3.5, OpenSSL version detection, P-384 re-issue, visible certbot failures, upgrade message, docs and `scripts/nym-node-setup` |
| [phase-2-ip-certificates.md](phase-2-ip-certificates.md) | IP certificates on every supported distro through a pinned lego release binary, port 80 vhost, SAN fallback, renewal, a check that the certificate covers every announced address, `wss://<ip>` in clients, monitor and nym-node-status-api, docs |
| [phase-3-client-aws-lc-rs.md](phase-3-client-aws-lc-rs.md) | Nym `CryptoProvider` with `X25519MLKEM768` then `SECP384R1`, removal of `tls-ring`, mobile and Windows build check, checklist for nym-vpn-client and nym-bridges |
| [phase-4-config-score.md](phase-4-config-score.md) | Three gateway penalties that start at zero (public `ws://`, no ML-KEM, an announced address that the certificate does not cover), probes, capability cache, breakdown output, monitor agent sessions over `wss://`, forwarded client address in nym-node, ansible opt-in that binds `ws://` to localhost, docs |
| [phase-5-ws-deprecation.md](phase-5-ws-deprecation.md) | `ws://` fallback only on connection failure, deprecation warning, gateway selection preference, flip of the ansible default |

## Order and dependencies

Phase 3 is independent and can start at once. The client and monitor tasks of phase 2 (tasks 9 to 12) can start at once; tasks 6 to 8 are removed (2026-12-08). The ansible tasks of phase 2 (tasks 1 to 5) need the P-384 key type variables from phase 1. In phase 4, tasks 9 and 10 come before task 6. Phase 4 needs phases 1 and 2. Phase 5 needs phase 3 and enough gateways that announce WSS.

Task 1 of phase 5 (fall back to `ws://` only on a connection failure) has no dependency on WSS coverage. The design says this rule holds "until this phase", so ship that task with the phase 2 client release.

```mermaid
flowchart LR
    P1["Phase 1<br/>gateway ML-KEM tuples<br/>P-384 certificate"]
    P2a["Phase 2 (ansible)<br/>IP certificate via pinned lego binary"]
    P2b["Phase 2 (clients, monitor)<br/>wss://ip, then wss://hostname"]
    P3["Phase 3<br/>clients on aws-lc-rs<br/>X25519MLKEM768, then P-384"]
    OS["Operators upgrade distro<br/>Ubuntu 26.04 / Debian 13"]
    COV{"Enough gateways<br/>announce WSS?"}
    P4["Phase 4<br/>config score penalties<br/>ws:// offered, no ML-KEM"]
    P5["Phase 5<br/>deprecate, then remove ws://"]

    P1 -- "P-384 key type" --> P2a
    OS -. "ML-KEM on gateway" .-> P1
    P2a --> COV
    P2b --> COV
    P1 --> P4
    P2a --> P4
    P2b -- "enough clients updated:<br/>ws:// penalty above zero" --> P4
    P4 -- "operators move to wss:// only" --> COV
    P3 --> P5
    COV -- yes --> P5
```

## Shared interfaces

Every plan uses these names. Change a name here first, then in each plan.

### Self-described fields (no change)

Changed on 2026-12-08: phase 2 adds no self-described field. The first version of this table named `wss_covered_ips` and `https_port` on the nym-node `WebSockets` struct, the config keys `announce_wss_covered_ips` and `announce_https_port`, the flags `--announce-wss-covered-ips` and `--announce-https-port` with their `NYMNODE_ENTRY_ANNOUNCE_*` environment variables, a nym-api `WebSocketsV3`, `BasicEntryInformationV2` inside `SkimmedNodeV3` on new `/v4/unstable/nym-nodes/skimmed` routes, and `nym_topology::EntryDetails::wss_covered_ips`. All of them are removed, and so is the reason for the v4 routes (bincode clients of the skimmed types).

Clients and monitors read what gateways already announce: `ip_addresses`, `hostname`, `ws_port` and `wss_port`. The operator rule replaces the list of covered addresses: a gateway announces its addresses and has no certificate, or announces them and has a certificate for all of them. A certificate for only some of them is the operator's error. The tooling fails the setup where it can check this (phase 2, Task 5), and the network monitor penalises it (phase 4, `uncovered_wss_address`).

### Client connection types (phase 2 defines, phase 5 changes behaviour)

- `nym_gateway_client::client::GatewayListeners { primary: Url, fallback: Option<Url> }`, as before phase 2. When the gateway announces `wss_port`, `primary` is `wss://<announced ip>:<wss_port>` (one announced address, picked with the same IPv4 or IPv6 preference as `ws://`, IPv6 in brackets), and `fallback` is `wss://<hostname>:<wss_port>` when the gateway has a hostname, otherwise `ws://<ip>:<ws_port>`. With `must_use_tls` the fallback is `wss://` only; with `no_hostname` as well, the IP only. A gateway that announces no `wss_port` keeps the listeners of today (changed on 2026-12-07, when the `tls_fallback` slot was removed, and on 2026-12-08, when the covered-address list was removed).
- `RoutingNode::ws_entry_address_with_fallback(&self, prefer_ipv6: bool, no_hostname: bool) -> (Option<String>, Option<String>)` in `common/topology/src/node.rs`: `(primary, fallback)` for normal clients, with the rules of the first bullet.
- `RoutingNode::wss_entry_address_with_fallback(&self, prefer_ipv6: bool, no_hostname: bool) -> (Option<String>, Option<String>)` in the same file: `(primary, fallback)` for `must_use_tls`, `wss://` only. `primary` is `None` when the gateway announces no `wss_port`.
- The announced address for `wss://<ip>`: the first IPv6 address when `prefer_ipv6` and one exists, otherwise the first announced address.

### Config score (phase 4)

- `NodeConfigInputs::offers_plain_ws: Option<bool>`, `NodeConfigInputs::negotiates_mlkem: Option<bool>` and `NodeConfigInputs::uncovered_wss_address: Option<bool>`. `None` means "not a gateway" or "no probe result yet" and carries no penalty.
- `ConfigScoreCalculator::with_gateway_tls_penalties(self, plain_ws_penalty: f64, no_mlkem_penalty: f64, uncovered_wss_penalty: f64) -> Self`. All three default to `0.0`.
- `ConfigScoreBreakdown::offers_plain_ws: Option<bool>`, `ConfigScoreBreakdown::negotiates_mlkem: Option<bool>` and `ConfigScoreBreakdown::uncovered_wss_address: Option<bool>`.
- Orchestrator flags `--plain-ws-penalty` (env `NYM_NETWORK_MONITOR_PLAIN_WS_PENALTY`), `--no-mlkem-penalty` (env `NYM_NETWORK_MONITOR_NO_MLKEM_PENALTY`) and `--uncovered-wss-penalty` (env `NYM_NETWORK_MONITOR_UNCOVERED_WSS_PENALTY`), default `0.0`.
- nym-api config fields `plain_ws_penalty`, `no_mlkem_penalty` and `uncovered_wss_penalty` in `PerformanceProviderDebug`, default `0.0`.
- Orchestrator table `node_gateway_tls_capability`.

### Rust TLS functions (phase 3)

All in `nym_http_api_client::tls` (`common/http-api-client/src/tls.rs`):

- `pub fn nym_crypto_provider() -> Arc<CryptoProvider>`: the aws-lc-rs default provider with `kx_groups` set to `X25519MLKEM768`, then `SECP384R1`.
- `pub fn rustls_client_config() -> Arc<ClientConfig>`: existing name, now built on `nym_crypto_provider()`. Used for gateway WSS.
- `pub fn rustls_http_client_config() -> ClientConfig`: the same configuration with ALPN `h2` and `http/1.1`, for `reqwest::ClientBuilder::tls_backend_preconfigured`.
- `pub fn install_default_crypto_provider()`: existing name, now always installs the unrestricted aws-lc-rs provider.

### Ansible variables

| Variable | Defined in | Default | Meaning |
|---|---|---|---|
| `nginx_pq_groups` | `roles/nginx/defaults/main.yml` (phase 1) | The design's tuple list | Value of `ssl_ecdh_curve` on OpenSSL 3.5 or later |
| `nginx_cert_key_type`, `nginx_cert_curve` | `roles/nginx/defaults/main.yml` (phase 1) | `ecdsa`, `secp384r1` | certbot key type |
| `nginx_openssl_version`, `nginx_openssl_pq` | facts set by `roles/nginx/tasks/openssl.yml` (phase 1) | | OpenSSL version nginx runs with, and whether it is 3.5 or later |
| `certbot_result` | fact registered by the nginx role (phase 1) | | Read by the `post_tasks` of `deploy.yml` |
| `public_ipv6` | inventory (phase 2) | `""` | Public IPv6 address to announce and to put in the IP certificate |
| `lego_version`, `lego_sha256` | `roles/nginx/defaults/main.yml` (phase 2) | Supplied during building | Pinned lego release and the SHA-256 of its `amd64` and `arm64` tarballs, from the release's published checksums file |
| `lego_bin` | `roles/nginx/defaults/main.yml` (phase 2) | `/usr/local/bin/lego` | Where the verified binary is installed |
| `nginx_sites`, `nginx_ip_site`, `nginx_hostname_site` | facts (phase 2) | | One entry per site: the IP site (`nym-ip`, `default_server`, lego certificate) on every node, and the hostname site (certbot certificate) on a node with a hostname. The vhost templates read `nginx_site.server_name`, `web_root`, `fullchain`, `privkey` and `default_server` in place of `hostname` paths |
| `nginx_tls_sites` | fact (phase 2) | | The sites whose certificate exists, so their HTTPS and WSS vhosts are enabled |
| `ip_cert_addresses` | fact (phase 2) | | `public_ip`, then `public_ipv6` when set: the addresses the IP certificate requests |
| `lego_server`, `lego_path` | `roles/nginx/defaults/main.yml` (phase 2) | Let's Encrypt production, `/var/lib/lego` | ACME directory and lego data directory |
| `ip_cert_covered` | fact (phase 2) | `[]` | The entries of `ip_cert_addresses` that the issued certificate covers; the `-d` list of the lego renewal. Named `wss_covered_ips` before 2026-12-08 |
| `ip_cert_uncovered_error` | fact (phase 2) | | Set when the certificate does not cover every entry of `ip_cert_addresses`. The node then does not announce `wss_port`, and the `post_tasks` of `deploy.yml` fail the host with this message |
| `ws_localhost_only` | `roles/nym/defaults/main.yml` (phase 4) | `false`, phase 5 sets `true` | Bind `ws_bind_address` to `127.0.0.1:9000` |

## Operator documentation

Every phase ships operator-facing documentation: an explanation page that says what changes and what will happen, and MDX snippets in `documentation/docs/components/operators/snippets/` that `documentation/docs/content/operators/changelog.mdx` imports. Phases 1, 2, 4 and 5 change gateways, so they also ship an upgrade guide in the format of the bridges guide (`changelog.mdx:38`, `bridge-upgrade-manual.mdx`, `bridge-upgrade-ansible.mdx`): a changelog section with a Callout and a Changes list, then "Manual steps" and "Ansible" tabs, each ending in a Validate step with exact commands and expected output. Phase 3 needs no operator action, so it ships an explanation and a changelog entry only. The same phases change the manual scripts in `scripts/nym-node-setup/` (`setup-nginx-proxy-wss.sh`, `nym-node-install.sh`, `nym-node-cli.py`, and where ports change `network-tunnel-manager.sh` and `quic_bridge_deployment.sh`), not only ansible.

Step headings in the snippets follow the docs' runbook form (`documentation/README.md`, "Runbook form"): one level below their section, so `#### Title [#anchor]` under `### Steps to ...`. The bridges guide still uses the older `######` form.

| Phase | Tasks | Explanation | Changelog snippets |
|---|---|---|---|
| 1 | 5, 6, 7 | `content/operators/nodes/nym-node/configuration/post-quantum-tls.mdx` | `pq-tls-changelog.mdx`, `pq-tls-upgrade-manual.mdx`, `pq-tls-upgrade-ansible.mdx` |
| 2 | 13, 14 | `content/operators/nodes/nym-node/configuration/ip-certificates.mdx` | `ip-certificate-changelog.mdx`, `ip-certificate-upgrade-manual.mdx`, `ip-certificate-upgrade-ansible.mdx` |
| 3 | 7, 8, 9, 10 | `content/operators/nodes/nym-node/configuration/client-tls-key-exchange.mdx`, plus a Rust SDK note (`tls-provider.mdx`) | `client-tls-changes.mdx` (upgrade-step snippets only if the builder finds that operators must act) |
| 4 | 7, 8, 11, 12, 13 | `gateway-tls-penalties.mdx`, imported into the rewards and performance pages | `wss-only-changelog-entry.mdx`, `wss-only-upgrade-manual.mdx`, `wss-only-upgrade-ansible.mdx`, `wss-only-penalty-announcement.mdx` |
| 5 | 6, 7, 8, 9, 10 | `content/operators/nodes/nym-node/configuration/ws-removal.mdx`, `ws-removal-timeline.mdx`, port 9000 pages | `ws-removal-changelog.mdx`, `ws-removal-upgrade-manual.mdx`, `ws-removal-upgrade-ansible.mdx`, `ws-removal-advance-notice.mdx` |

Dates, penalty values and versions in these docs stay as marked placeholders until they are supplied during building.

## Resolved after planning

Two questions were open when the plans were first written. Both are decided (2026-12-07).

- **ACME source.** The ACME client for IP certificates may come from official upstream sources. Phase 2 installs a pinned lego release binary, verified against the release's published SHA-256 checksums, on every supported distro. The detection of a distro ACME client and the skip path are gone. nginx and OpenSSL stay distro packages, so ML-KEM still needs Ubuntu 26.04 or Debian 13.
- **Monitor liveness.** The network-monitor-v3 agent connects to gateways over `wss://` through nginx, and nym-node takes the client address from `X-Real-IP` when the TCP peer is a loopback address. Phase 4, Tasks 9 and 10 implement it and come before Task 6.

- **Announced addresses.** A gateway's announced addresses must match what clients and monitors can connect on (decided 2026-12-07). Changed on 2026-12-08: a gateway that announces `wss_port` must have a certificate that covers every address it announces. A node announces its addresses and has no certificate, or announces them and has a certificate for all of them; a certificate for only some of them is the operator's error. Phase 2, Task 5 and `setup-nginx-proxy-wss.sh` fail the setup and do not announce `wss_port` when they find an uncovered address. Phase 4 scores the error (`uncovered_wss_address`), refuses `ws_localhost_only` while an address is uncovered (Tasks 6, 7 and 8), and the monitor agent uses `wss://` at every announced address of a gateway that announces WSS (Task 10). Phase 5, Task 5 keeps the check under the new default.

### Monitor and forwarded-address names (phase 4)

- `GatewayProbeTarget::wss: Option<GatewayWssTarget>` with `GatewayWssTarget { port: u16, hostname: Option<String> }`, `#[serde(default)]`.
- `forwarded_peer_address(tcp_peer: SocketAddr, header: Option<&str>) -> SocketAddr` and `FORWARDED_ADDRESS_HEADER` (`x-real-ip`) in `gateway/src/node/client_handling/websocket/listener.rs`.

## Values supplied during building

The design leaves these open. The plans mark each place with "SUPPLIED DURING BUILDING" and do not invent a value.

- The three penalty values and the dates they rise (phase 4, tasks 1, 4 and 5).
- Which monitor component runs the probes, how often, and from how many vantage points (phase 4, task 3).
- The WSS coverage level and the dates of the phase 5 steps (phase 5, tasks 4 and 5).
- The lego release to pin and its two SHA-256 values (phase 2, task 1).
