# Post-quantum TLS for gateways and clients: implementation plans

Design: [../2026-12-07-gateway-pq-tls-design.md](../2026-12-07-gateway-pq-tls-design.md). The design is approved. These plans implement it and do not re-open its decisions.

## Plans

| Plan | Scope |
|---|---|
| [phase-1-gateway-tls.md](phase-1-gateway-tls.md) | nginx ML-KEM tuples on OpenSSL 3.5, OpenSSL version detection, P-384 re-issue, visible certbot failures, upgrade message, the node HTTPS site on 8443 for all nodes, docs and `scripts/nym-node-setup` |
| [phase-2-ip-certificates.md](phase-2-ip-certificates.md) | IP certificates on every supported distro through a pinned lego release binary, port 80 vhost, SAN fallback, renewal, a check that the certificate covers every announced address, the ordered listener list and the `address family` setting in clients, nym-node-status-api on 8443 then 443, docs |
| [phase-3-client-aws-lc-rs.md](phase-3-client-aws-lc-rs.md) | Nym `CryptoProvider` with `X25519MLKEM768` then `SECP384R1`, removal of `tls-ring`, mobile and Windows build check, checklist for nym-vpn-client and nym-bridges |
| [phase-4-config-score.md](phase-4-config-score.md) | TLS checks in the network-monitor-v3 orchestrator, a main penalty (no valid IP address certificate on an announced IP address, no WSS port, an address that does not answer) and three smaller ones (public `ws://`, no ML-KEM, key type below P-384) with announced steps, the coverage share, breakdown output, monitor agent sessions over `wss://`, forwarded client address in nym-node, ansible opt-in that binds `ws://` to localhost, docs |
| [phase-5-ws-deprecation.md](phase-5-ws-deprecation.md) | Deprecation warning, gateway selection preference, clients drop the `ws://` entries, WSS required for entry gateways, flip of the ansible default, NymVPN minimum network version |

## Order and dependencies

Phase 3 is independent and can start at once. The client tasks of phase 2 (tasks 9 to 12) can start at once; tasks 6 to 8 are removed (2026-12-08). The ansible tasks of phase 2 (tasks 1 to 5) need the P-384 key type variables from phase 1. In phase 4, tasks 9 and 10 come before task 6. Phase 4 needs phases 1 and 2. Phase 5 needs phase 3 and the coverage condition: 80% or more of entry gateways pass the IP address certificate check of phase 4 on every announced IP address, for 4 weeks in a row (decided 2026-12-08).

Until phase 5 the phase 2 client goes to the next entry of its listener list after any error, TLS or TCP. Phase 5 removes the `ws://` entries. There is no stage in which `ws://` is used only after a TCP failure, so phase 5 has no such task (Task 1 is removed, 2026-12-08).

```mermaid
flowchart LR
    P1["Phase 1<br/>gateway ML-KEM tuples<br/>P-384 certificate"]
    P2a["Phase 2 (ansible)<br/>IP certificate via pinned lego binary"]
    P2b["Phase 2 (clients)<br/>ordered listener list:<br/>wss://ip, then wss://hostname"]
    P3["Phase 3<br/>clients on aws-lc-rs<br/>X25519MLKEM768, then P-384"]
    OS["Operators upgrade distro<br/>Ubuntu 26.04 / Debian 13"]
    COV{"80% of entry gateways<br/>pass the IP certificate check<br/>for 4 weeks?"}
    P4["Phase 4<br/>TLS checks and config score penalties"]
    P5["Phase 5<br/>remove ws://"]

    P1 -- "P-384 key type" --> P2a
    OS -. "ML-KEM on gateway" .-> P1
    P2a --> P4
    P2b --> P4
    P1 --> P4
    P4 -- "coverage share" --> COV
    P4 -- "penalty moves operators<br/>to IP certificates" --> COV
    P3 --> P5
    COV -- yes --> P5
```

## Shared interfaces

Every plan uses these names. Change a name here first, then in each plan.

### Self-described fields (no change)

Changed on 2026-12-08: phase 2 adds no self-described field. The first version of this table named `wss_covered_ips` and `https_port` on the nym-node `WebSockets` struct, the config keys `announce_wss_covered_ips` and `announce_https_port`, the flags `--announce-wss-covered-ips` and `--announce-https-port` with their `NYMNODE_ENTRY_ANNOUNCE_*` environment variables, a nym-api `WebSocketsV3`, `BasicEntryInformationV2` inside `SkimmedNodeV3` on new `/v4/unstable/nym-nodes/skimmed` routes, and `nym_topology::EntryDetails::wss_covered_ips`. All of them are removed, and so is the reason for the v4 routes (bincode clients of the skimmed types).

Clients and monitors read what gateways already announce: `ip_addresses`, `hostname`, `ws_port` and `wss_port`. The operator rule replaces the list of covered addresses: a gateway announces its addresses and has no certificate, or announces them and has a certificate for all of them. A certificate for only some of them is the operator's error. The tooling fails the setup where it can check this (phase 2, Task 5), and the network monitor penalises it (phase 4, `uncovered_wss_address`).

### Client connection types (phase 2 defines, phase 5 removes the `ws://` entries)

Decided on 2026-12-08 (the design's "Client connection order across the phases"). #7503 (`feature/nginx-mlkem-phase-2-rust`) builds these types. They replace the two slots and the functions `ws_entry_address_with_fallback` and `wss_entry_address_with_fallback` of the first build.

- `nym_gateway_client::client::GatewayListeners`: an ordered list of listener URLs, in place of `{ primary: Url, fallback: Option<Url> }`. The list builder gives at most six. Built in `common/client-libs/gateway-client/src/client/listeners.rs`, as the first listener and the others.
- The `address family` client setting with three values, `IPv4 only` (default), `IPv4 and IPv6` and `IPv6 only`, in the client configuration types, the SDK builder, the native client arguments, the wasm client options and `nym-registration-client/src/builder/config.rs`. It replaces the constant `prefer_ipv6 = false` in `common/client-core/src/init/types.rs`. Built as `AddressFamily` in `nym-client-core-config-types`, in the client configuration as `address_family`. The wasm client options do not expose it yet: the wasm client uses `IPv4 only`, and the option comes in a follow-up change.
- One function in `nym-client-core` builds the list from the setting, `no_hostname` and a flag for the `ws://` entries. It selects the first announced address of each family. Built as `entry_listeners(&RoutingNode, ListenerOptions)` in `common/client-core/src/init/types.rs`; `ListenerOptions { address_family, no_hostname, plain_ws }` sets `plain_ws` from `must_use_tls`. `nym-topology` keeps only the gateway data. Phase 5 adds a client setting for the `ws://` entries, or changes the default of `force_tls` (changed on 2026-12-10: the first build had the constant `PLAIN_WS_LISTENERS_PERMITTED` in `nym-topology`).
- The list for each setting, during the transition (after phase 5 the `ws://` entries go):
  - `IPv4 only`: `wss://<IPv4>`, `wss://<hostname>`, `ws://<IPv4>`, `ws://<hostname>`.
  - `IPv4 and IPv6`: `wss://[<IPv6>]`, `wss://<IPv4>`, `wss://<hostname>`, `ws://[<IPv6>]`, `ws://<IPv4>`, `ws://<hostname>`.
  - `IPv6 only`: `wss://[<IPv6>]`, `wss://<hostname>`, `ws://[<IPv6>]`, `ws://<hostname>`.
- `no_hostname` drops the hostname entries. `must_use_tls` drops the `ws://` entries. The wasm client on an HTTPS page drops the `ws://` entries. An entry the gateway does not announce is left out. Any error on an entry moves to the next one. Each entry has the same connect limit, 2 seconds by default, for every address family.
- Storage: `gateway_listener` holds the first entry and `fallback_listener` holds all other entries, separated by single spaces (native store, wasm store, `InitResults`). A row from an older client has one URL there and reads as a list of one. There is no new column and no migration (changed on 2026-12-10: the first build added the column `additional_listeners` so that an older binary could read the store; the owner dropped downgrade support).
- At connect time, the client builds the list from the gateway's current topology entry and the current settings. A stored list without a `ws://` entry means that the client registered with TLS required. Key refresh fetches the gateway list from nym-api and builds the list from the gateway's current entry in the same way (decided 2026-12-14). When the list cannot be fetched or no longer has the gateway, key refresh logs a warning and dials the stored list as stored, without its `ws://` entries when TLS is required and without its hostname entries when `no_hostname` is set; a changed address family setting does not apply to that fallback.

### Config score (phase 4)

- `NodeConfigInputs::offers_plain_ws: Option<bool>`, `NodeConfigInputs::negotiates_mlkem: Option<bool>`, `NodeConfigInputs::uncovered_wss_address: Option<bool>` and `NodeConfigInputs::weak_certificate_key: Option<bool>`. `uncovered_wss_address` is true when an announced IP address does not serve a valid, unexpired IP address certificate, when that address does not answer, or when the gateway announces no WSS port. `weak_certificate_key` is true when a served certificate has a key type below P-384. `None` means "not a gateway" or "no probe result yet" and carries no penalty.
- `ConfigScoreCalculator::with_gateway_tls_penalties(self, plain_ws_penalty: f64, no_mlkem_penalty: f64, uncovered_wss_penalty: f64, weak_key_penalty: f64) -> Self`. All four default to `0.0`.
- `ConfigScoreBreakdown::offers_plain_ws`, `negotiates_mlkem`, `uncovered_wss_address`, `weak_certificate_key` and `hostname_certificate_valid`, each `Option<bool>`. The hostname certificate result has no penalty of its own in the starting values.
- Orchestrator flags `--plain-ws-penalty` (env `NYM_NETWORK_MONITOR_PLAIN_WS_PENALTY`), `--no-mlkem-penalty` (env `NYM_NETWORK_MONITOR_NO_MLKEM_PENALTY`), `--uncovered-wss-penalty` (env `NYM_NETWORK_MONITOR_UNCOVERED_WSS_PENALTY`) and `--weak-key-penalty` (env `NYM_NETWORK_MONITOR_WEAK_KEY_PENALTY`), default `0.0`.
- nym-api config fields `plain_ws_penalty`, `no_mlkem_penalty`, `uncovered_wss_penalty` and `weak_key_penalty` in `PerformanceProviderDebug`, default `0.0`.
- Starting values (decided 2026-12-08; the changelog announces each step before it applies): `uncovered_wss_penalty` 0.0 (warning only), then 0.10 after 4 weeks, then 0.25 after 8 weeks. `no_mlkem_penalty` and `weak_key_penalty` one quarter of that at each step: 0.0, 0.025, 0.0625. `plain_ws_penalty` stays 0.0 until a later client release that the changelog names is in wide use; its value is not set.
- The network-monitor-v3 orchestrator runs the TLS checks for every node that announces the entry gateway role (no binary gate) and sends the results to nym-api. Orchestrator table `node_gateway_tls_capability`. The orchestrator also reports the coverage share: the share of all current entry gateways whose latest IP address certificate check passes on every announced IP address; a gateway without a result counts as not passing.

### Rust TLS functions (phase 3)

All in `nym_http_api_client::tls` (`common/http-api-client/src/tls.rs`):

- `pub fn nym_crypto_provider() -> Arc<CryptoProvider>`: the aws-lc-rs default provider with `kx_groups` set to `X25519MLKEM768`, then `SECP384R1`.
- `pub fn rustls_client_config() -> Arc<ClientConfig>`: existing name, now built on `nym_crypto_provider()`. Used for gateway WSS.
- `pub fn rustls_http_client_config() -> ClientConfig`: the same configuration with ALPN `h2` and `http/1.1`, for `reqwest::ClientBuilder::tls_backend_preconfigured`.
- `pub fn install_default_crypto_provider()`: existing name. It installs the unrestricted aws-lc-rs provider when no process-wide default is set, and leaves an existing default in place (`common/http-api-client/src/tls.rs:43-47`).

### Ansible variables

| Variable | Defined in | Default | Meaning |
|---|---|---|---|
| `nginx_pq_groups` | `roles/nginx/defaults/main.yml` (phase 1) | The design's tuple list | Value of `ssl_ecdh_curve` on OpenSSL 3.5 or later |
| `nginx_cert_key_type`, `nginx_cert_curve` | `roles/nginx/defaults/main.yml` (phase 1) | `ecdsa`, `secp384r1` | certbot key type |
| `nginx_openssl_version`, `nginx_openssl_pq` | facts set by `roles/nginx/tasks/openssl.yml` (phase 1) | | OpenSSL version nginx runs with, and whether it is 3.5 or later |
| `certbot_result` | fact registered by the nginx role (phase 1) | | Read by the `post_tasks` of `deploy.yml` |
| `public_ipv6` | inventory (phase 2) | `""` | Public IPv6 address to announce and to put in the IP certificate |
| `nginx_https_port` | `roles/nginx/defaults/main.yml` (phase 1) | `8443` on every node | HTTPS port of the landing page and the node API. No 443 opt-out (decided 2026-12-08) |
| `lego_version`, `lego_sha256` | `roles/nginx/defaults/main.yml` (phase 2) | `5.9.0`; `amd64`: `996d191bd3684e812df703d8dd72cf4f8afe8965f41c5bf49da1f2df9904a793`, `arm64`: `3bce4a80ae89416ce3f31dc661e2a6e3c1e98e2c96217091f20bee46a9647dcc` | Pinned lego release and the SHA-256 of its `linux_amd64` and `linux_arm64` tarballs, from the release's published checksums file (decided 2026-12-08) |
| `lego_bin` | `roles/nginx/defaults/main.yml` (phase 2) | `/usr/local/bin/lego` | Where the verified binary is installed |
| `nginx_sites`, `nginx_ip_site`, `nginx_hostname_site` | facts (phase 2) | | One entry per site: the IP site (`nym-ip`, `default_server`, lego certificate) on every node, and the hostname site (certbot certificate) on a node with a hostname. The vhost templates read `nginx_site.server_name`, `web_root`, `fullchain`, `privkey` and `default_server` in place of `hostname` paths |
| `nginx_tls_sites` | fact (phase 2) | | The sites whose certificate exists, so their HTTPS and WSS vhosts are enabled |
| `ip_cert_addresses` | fact (phase 2) | | `public_ip`, then `public_ipv6` when set: the addresses the IP certificate requests |
| `lego_server`, `lego_path` | `roles/nginx/defaults/main.yml` (phase 2) | Let's Encrypt production, `/var/lib/lego` | ACME directory and lego data directory |
| `ip_cert_covered` | fact (phase 2) | `[]` | The entries of `ip_cert_addresses` that the issued certificate covers; the `-d` list of the lego renewal. Named `wss_covered_ips` before 2026-12-08 |
| `ip_cert_uncovered_error` | fact (phase 2) | | Set when the certificate does not cover every entry of `ip_cert_addresses`. The role then writes the covered addresses back with `--public-ips`, does not announce `wss_port` in this run, and the `post_tasks` of `deploy.yml` fail the host with this message |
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

Penalty values and the coverage thresholds are decided (see "Values decided on 2026-12-08"). Dates of the penalty steps and of the `ws://` removal are not set: the docs say "not set; the changelog announces it". A client release that is not known yet is "a later client release that the changelog names".

## Resolved after planning

Two questions were open when the plans were first written. Both are decided (2026-12-07).

- **ACME source.** The ACME client for IP certificates may come from official upstream sources. Phase 2 installs a pinned lego release binary, verified against the release's published SHA-256 checksums, on every supported distro. The detection of a distro ACME client and the skip path are gone. nginx and OpenSSL stay distro packages, so ML-KEM still needs Ubuntu 26.04 or Debian 13.
- **Monitor liveness.** The network-monitor-v3 agent connects to gateways over `wss://` through nginx, and nym-node takes the client address from `X-Real-IP` when the TCP peer is a loopback address. Phase 4, Tasks 9 and 10 implement it and come before Task 6.

- **Announced addresses.** A gateway's announced addresses must match what clients and monitors can connect on (decided 2026-12-07). Changed on 2026-12-08: a gateway that announces `wss_port` must have a certificate that covers every address it announces. A node announces its addresses and has no certificate, or announces them and has a certificate for all of them; a certificate for only some of them is the operator's error. Phase 2, Task 5 and `setup-nginx-proxy-wss.sh` fail the setup and do not announce `wss_port` when they find an uncovered address. Phase 4 scores the error (`uncovered_wss_address`), refuses `ws_localhost_only` while an address is uncovered (Tasks 6, 7 and 8), and the monitor agent uses `wss://` at every announced address of a gateway that announces WSS (Task 10). Phase 5, Task 5 keeps the check under the new default.

### Monitor and forwarded-address names (phase 4)

- `GatewayProbeTarget::wss: Option<GatewayWssTarget>` with `GatewayWssTarget { port: u16, hostname: Option<String> }`, `#[serde(default)]`.
- `forwarded_peer_address(tcp_peer: SocketAddr, header: Option<&str>) -> SocketAddr` and `FORWARDED_ADDRESS_HEADER` (`x-real-ip`) in `gateway/src/node/client_handling/websocket/listener.rs`.

## Values decided on 2026-12-08

These were marked "SUPPLIED DURING BUILDING" in the first version of the plans.

- Penalty values: the starting values in "Config score (phase 4)" above. The changelog announces each step before it applies.
- The network-monitor-v3 orchestrator runs the probes and sends the results to nym-api (phase 4, task 3). How often and from how many vantage points is not decided; phase 4 keeps that one marker.
- Coverage thresholds (phase 5): above 50% of entry gateways passing the IP address certificate check, NymVPN mixnet mode can rely on `wss://<ip>`; at 80% or more for 4 weeks in a row, phase 5 starts. The dates of the phase 5 steps are not set; the changelog announces them.
- The lego pin: 5.9.0 with the two SHA-256 values in the ansible variables table (phase 2, task 1).
- Page dates of the pages written for phases 1 and 2: `2026-12-07`.
