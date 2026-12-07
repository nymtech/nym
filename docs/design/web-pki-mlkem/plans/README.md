# Post-quantum TLS for gateways and clients: implementation plans

Design: [../2026-12-07-gateway-pq-tls-design.md](../2026-12-07-gateway-pq-tls-design.md). The design is approved. These plans implement it and do not re-open its decisions.

## Plans

| Plan | Scope |
|---|---|
| [phase-1-gateway-tls.md](phase-1-gateway-tls.md) | nginx ML-KEM tuples on OpenSSL 3.5, OpenSSL version detection, P-384 re-issue, visible certbot failures, upgrade message, docs and `scripts/nym-node-setup` |
| [phase-2-ip-certificates.md](phase-2-ip-certificates.md) | IP certificates on every supported distro through a pinned lego release binary, port 80 vhost, SAN fallback, renewal, new self-described fields, `wss://<ip>` in clients, monitor and nym-node-status-api, docs |
| [phase-3-client-aws-lc-rs.md](phase-3-client-aws-lc-rs.md) | Nym `CryptoProvider` with `X25519MLKEM768` then `SECP384R1`, removal of `tls-ring`, mobile and Windows build check, checklist for nym-vpn-client and nym-bridges |
| [phase-4-config-score.md](phase-4-config-score.md) | Two gateway penalties that start at zero, probes, capability cache, breakdown output, monitor agent sessions over `wss://`, forwarded client address in nym-node, ansible opt-in that binds `ws://` to localhost, docs |
| [phase-5-ws-deprecation.md](phase-5-ws-deprecation.md) | `ws://` fallback only on connection failure, deprecation warning, gateway selection preference, flip of the ansible default |

## Order and dependencies

Phase 3 is independent and can start at once. The client and monitor tasks of phase 2 (tasks 6 to 12) can start at once. The ansible tasks of phase 2 (tasks 1 to 5) need the P-384 key type variables from phase 1. In phase 4, tasks 9 and 10 come before task 6. Phase 4 needs phases 1 and 2. Phase 5 needs phase 3 and enough gateways that announce WSS.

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

### Self-described fields (phase 2 defines, phases 4 and 5 read)

Both new fields live in the nym-node `mixnet_websockets` section, struct `WebSockets` in `nym-node/nym-node-requests/src/api/v1/gateway/models.rs`. nym-api and the monitor orchestrator already fetch that section, so one section carries both.

| Layer | Name | Type | Old peer behaviour |
|---|---|---|---|
| nym-node HTTP API, `WebSockets` | `wss_covered_ips` | `Vec<IpAddr>`, `#[serde(default)]` | An old node omits it: empty list. An old reader ignores it (JSON, no `deny_unknown_fields`) |
| nym-node HTTP API, `WebSockets` | `https_port` | `Option<u16>`, `#[serde(default)]` | Same |
| nym-node config, `GatewayTasksConfig` | `announce_wss_covered_ips` | `Vec<IpAddr>`, `#[serde(default)]` | An old config file loads without a config migration |
| nym-node config, `GatewayTasksConfig` | `announce_https_port` | `Option<u16>`, `#[serde(default, deserialize_with = "de_maybe_port")]` | Same |
| nym-node CLI | `--announce-wss-covered-ips` (comma list), env `NYMNODE_ENTRY_ANNOUNCE_WSS_COVERED_IPS` | `Option<Vec<IpAddr>>` | |
| nym-node CLI | `--announce-https-port`, env `NYMNODE_ENTRY_ANNOUNCE_HTTPS_PORT` | `Option<u16>` | |
| nym-api cache, `nym_api_requests::models::described::v3` | `WebSocketsV3 { ws_port, wss_port, wss_covered_ips, https_port }` | A real struct in place of the alias to `WebSocketsV2` | `From<WebSocketsV3> for WebSocketsV2` drops the new fields for the v1 and v2 described routes |
| nym-api skimmed output | `BasicEntryInformationV2 { hostname, ws_port, wss_port, wss_covered_ips }` inside `SkimmedNodeV3` | New types | Served only on new `/v4/unstable/nym-nodes/skimmed` routes. `BasicEntryInformation`, `SkimmedNodeV1` and `SkimmedNodeV2` do not change |
| Topology, `nym_topology::EntryDetails` | `wss_covered_ips` | `Vec<IpAddr>`, `#[serde(default)]` | Empty when built from `SkimmedNodeV1` |

The v4 routes exist because clients fetch skimmed nodes with bincode (`common/client-core/src/client/topology_control/nym_api_provider.rs:66`, `common/client-core/src/init/helpers.rs:156`). bincode is positional, so a new field in `BasicEntryInformation` breaks every released client. `nym-api/nym-api-requests/src/models/described/type_translation.rs:139-142` states the same rule for `WebSocketsV1`.

### Client connection types (phase 2 defines, phase 5 changes behaviour)

- `nym_gateway_client::client::GatewayListeners { primary: Url, fallback: Option<Url> }`, as before phase 2. Behind `wss://<covered ip>`, `fallback` is `wss://<hostname>` when the gateway has a hostname, otherwise `ws://<ip>` (changed on 2026-12-07; the `tls_fallback` slot was removed).
- `RoutingNode::wss_entry_addresses(&self, prefer_ipv6: bool) -> Vec<String>`: the ordered `wss://` candidates, covered IPs first, then the hostname.
- `RoutingNode::entry_listeners(&self, prefer_ipv6: bool, no_hostname: bool) -> Option<EntryListeners>` with `EntryListeners { primary: String, fallback: Option<String> }`.

### Config score (phase 4)

- `NodeConfigInputs::offers_plain_ws: Option<bool>` and `NodeConfigInputs::negotiates_mlkem: Option<bool>`. `None` means "not a gateway" or "no probe result yet" and carries no penalty.
- `ConfigScoreCalculator::with_gateway_tls_penalties(self, plain_ws_penalty: f64, no_mlkem_penalty: f64) -> Self`. Both default to `0.0`.
- `ConfigScoreBreakdown::offers_plain_ws: Option<bool>` and `ConfigScoreBreakdown::negotiates_mlkem: Option<bool>`.
- Orchestrator flags `--plain-ws-penalty` (env `NYM_NETWORK_MONITOR_PLAIN_WS_PENALTY`) and `--no-mlkem-penalty` (env `NYM_NETWORK_MONITOR_NO_MLKEM_PENALTY`), default `0.0`.
- nym-api config fields `plain_ws_penalty` and `no_mlkem_penalty` in `PerformanceProviderDebug`, default `0.0`.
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
| `wss_covered_ips` | fact (phase 2) | `[]` | IP addresses in the issued certificate |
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

- **Announced addresses.** A gateway's announced addresses must match what clients and monitors can connect on (decided 2026-12-07). A gateway must not announce an address that is unreachable over every transport it announces. With `ws://` bound to localhost, every announced address must therefore be covered by the WSS certificate: by the hostname certificate for a gateway with a hostname, or by an entry in `wss_covered_ips` for a gateway without one. The tooling refuses `ws_localhost_only` while an announced address is not covered, and names that address. For `wss://` sessions the network monitor uses only the hostname path or an address in `wss_covered_ips`. Phase 4, Tasks 6, 7 and 8 hold the checks, phase 2, Task 5 prints the early warning, and phase 5, Task 5 keeps the check under the new default.

### Monitor and forwarded-address names (phase 4)

- `GatewayProbeTarget::wss: Option<GatewayWssTarget>` with `GatewayWssTarget { port: u16, hostname: Option<String>, covered_ips: Vec<IpAddr> }`, `#[serde(default)]`.
- `forwarded_peer_address(tcp_peer: SocketAddr, header: Option<&str>) -> SocketAddr` and `FORWARDED_ADDRESS_HEADER` (`x-real-ip`) in `gateway/src/node/client_handling/websocket/listener.rs`.

## Values supplied during building

The design leaves these open. The plans mark each place with "SUPPLIED DURING BUILDING" and do not invent a value.

- The two penalty values and the dates they rise (phase 4, tasks 1, 4 and 5).
- Which monitor component runs the probes, how often, and from how many vantage points (phase 4, task 3).
- The WSS coverage level and the dates of the phase 5 steps (phase 5, tasks 4 and 5).
- The lego release to pin and its two SHA-256 values (phase 2, task 1).
