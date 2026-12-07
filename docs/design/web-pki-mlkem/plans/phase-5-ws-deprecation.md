# Phase 5: Deprecate and Remove `ws://` Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A client falls back to `ws://` only when it cannot open a TCP connection, warns when it uses `ws://`, prefers gateways that announce WSS, and later stops using `ws://`; ansible and the setup scripts then bind `ws://` to localhost by default.

**Architecture:** The gateway client splits a connection attempt into a TCP stage and a stage after TCP. Only a failure in the TCP stage lets it try the next listener. A configuration value, `allow_plain_ws`, decides whether `ws://` listeners are used at all; its default flips in a later, separately released task. Gateway selection filters to WSS gateways when any exist.

**Tech Stack:** Rust (tokio, tokio-tungstenite, tokio-rustls and rcgen in tests), Ansible, bash, Python.

**Spec:** `docs/design/web-pki-mlkem/2026-12-07-gateway-pq-tls-design.md`, section "Phase 5", the flowchart "Client connection order across the phases", and the decision "Until phase 5, a client falls back to `ws://` with a warning only when it cannot connect to the WSS port". Shared names: `docs/design/web-pki-mlkem/plans/README.md`.

## Global Constraints

- Fallback to the next listener happens only when the client cannot open a TCP connection (DNS failure, no address, connection refused, unreachable, timed out). A TLS failure, a certificate validation failure, or a failed WebSocket upgrade ends the attempt for that gateway. This holds between every pair of listeners: `wss://<ip>` to `wss://<hostname>`, and `wss://` to `ws://`.
- nginx still reaches nym-node on `127.0.0.1:9000` after `ws://` is closed to the public.
- SUPPLIED DURING BUILDING, not in this plan: the WSS coverage level and the dates of Tasks 4 and 5. Do not release those two tasks without them.
- Task 1 ships with the phase 2 client release (see the README). Tasks 2 and 3 need phase 3. Tasks 4 to 6 wait for the coverage decision.
- Every Rust task ends with `cargo fmt`, `cargo clippy --all-targets` on the touched crates, the tests, then a commit. Plain commit messages, no trailers, never push.

## Review Focus

1. A server that accepts TCP and then sends bytes that are not TLS (a middlebox, or an attacker). Expected: no fallback. Test in Task 1 (`tls_garbage_does_not_fall_back`).
2. A valid TLS server with a certificate the client does not trust. Expected: no fallback, and the error names the certificate. Test in Task 1 (`untrusted_certificate_does_not_fall_back`).
3. A gateway registration stored before Task 4, with a `ws://` primary listener. Expected after Task 4: the client refuses it with a clear error and does not connect in plain text. Test in Task 4 (`stored_ws_listener_is_refused_when_plain_ws_is_off`).
4. A local or test network that has only `ws://` gateways. Expected: an explicit setting keeps it working after Task 4. Test in Task 4 (`plain_ws_can_be_enabled_explicitly`).
5. A network where no gateway announces WSS. Expected: selection still returns a gateway while `allow_plain_ws` is true. Test in Task 3 (`selection_falls_back_to_all_gateways_without_any_wss`).

## File Structure

- `common/client-libs/gateway-client/src/client/websockets.rs`: connection stages and the fallback rule. Tests in `client/tests.rs`.
- `common/client-libs/gateway-client/src/client/config.rs`, `common/client-libs/gateway-client/src/error.rs`: `allow_plain_ws`, the new error.
- `common/client-core/config-types/src/lib.rs:512-525`: the user-facing setting.
- `common/client-core/src/init/helpers.rs:316-343`: selection preference. `common/client-core/src/init/types.rs:39-89`: listener choice.
- `ansible/nym-node/roles/nym/defaults/main.yml`, `scripts/nym-node-setup/*`, operator docs and the changelog guide.

---

### Task 1: Fall back only when TCP cannot connect

**Files:**
- Modify: `common/client-libs/gateway-client/src/client/websockets.rs:23-166`
- Modify: `common/client-libs/gateway-client/Cargo.toml` (`[dev-dependencies]`: `tokio-rustls = { workspace = true }`, `rcgen = "0.13"`)
- Test: `common/client-libs/gateway-client/src/client/tests.rs`

**Interfaces:**
- Consumes: `GatewayListeners { primary, tls_fallback, fallback }` (phase 2).
- Produces, private to `websockets.rs`:
  - `enum ConnectFailure { NoTcp(GatewayClientError), AfterTcp(GatewayClientError) }`
  - `async fn connect_async_inner(...) -> Result<(WebSocketStream<MaybeTlsStream<TcpStream>>, Response), ConnectFailure>`
- `connect_async_with_fallback` keeps its signature. It walks `primary`, `tls_fallback`, `fallback`; on `NoTcp` it logs and tries the next; on `AfterTcp` it returns that error at once; after the last listener it returns the last error.

Both code paths must open the TCP connection themselves. Today the path without the hickory resolver calls `tokio_tungstenite::connect_async_tls_with_config`, which hides the stage (`websockets.rs:114-120`). Replace it with: resolve with `tokio::net::lookup_host`, connect a `TcpStream`, then `client_async_tls_with_config`, as the hickory path does at `:88-93`. Keep the `connection_fd_callback` call on the socket before `connect` in both paths.

- [ ] **Step 1: Write the failing tests** in `tests.rs`. Helpers: `closed_port() -> u16`; `counting_fake_gateway() -> (Url, Arc<AtomicUsize>)` (the existing `spawn_fake_gateway` plus a counter of accepted TCP connections); `garbage_server() -> u16` (accepts, writes `b"HTTP/1.1 400 Bad Request\r\n\r\n"`, closes); `self_signed_tls_server() -> u16` (`tokio_rustls::TlsAcceptor` with an `rcgen` certificate for `127.0.0.1` that no root store trusts).

| Test | primary | tls_fallback | fallback | Assert |
|---|---|---|---|---|
| `refused_tcp_falls_back_to_ws` | `wss://127.0.0.1:<closed>` | none | counting gateway | `Ok`, counter 1 |
| `refused_tcp_tries_the_tls_fallback_first` | `wss://127.0.0.1:<closed>` | `ws://` counting gateway A | counting gateway B | `Ok`, A 1, B 0 |
| `tls_garbage_does_not_fall_back` | `wss://127.0.0.1:<garbage>` | none | counting gateway | `Err(NetworkConnectionFailed { .. })`, counter 0 |
| `untrusted_certificate_does_not_fall_back` | `wss://127.0.0.1:<self-signed>` | none | counting gateway | `Err(NetworkConnectionFailed { source, .. })` where `source` is `tungstenite::Error::Tls(_)`, counter 0 |
| `tls_failure_on_ip_does_not_try_the_hostname` | `wss://127.0.0.1:<garbage>` | counting gateway | none | `Err`, counter 0 |
| `rejected_upgrade_does_not_fall_back` | `ws://127.0.0.1:<garbage>` | none | counting gateway | `Err`, counter 0 |
| `unresolvable_host_falls_back` | `wss://gateway.invalid:9001` | none | counting gateway | `Ok`, counter 1 |

Run each case with `use_hickory_dns` false, and the first, third and fourth also with it true. Replace the phase 2 test `connection_falls_through_to_the_third_candidate` only if it now fails; its closed ports are `NoTcp`, so it should still pass.

- [ ] **Step 2: Run them.** `cargo test -p nym-gateway-client -- fall_back falls_back tls_fallback hostname`. Expected: the three "does not" cases FAIL (the counter is 1), the others pass.

- [ ] **Step 3: Implement** the enum, the restructured `connect_async_inner` and the loop.

- [ ] **Step 4: Run the tests.** `cargo test -p nym-gateway-client`. Expected: all pass.

- [ ] **Step 5: fmt, clippy, commit**

```bash
cargo fmt -p nym-gateway-client
cargo clippy -p nym-gateway-client --all-targets -- -D warnings
git add common/client-libs/gateway-client Cargo.lock
git commit -m "gateway-client: fall back to the next listener only when TCP cannot connect"
```

### Task 2: Deprecation warning for `ws://`

**Files:**
- Modify: `common/client-libs/gateway-client/src/client/websockets.rs`

**Interfaces:**
- Produces: `fn plain_ws_warning(url: &Url) -> Option<String>`, private. For scheme `ws` it returns: `connecting to the gateway at {url} over ws://, without TLS. ws:// is deprecated and a later release removes it. Choose a gateway that announces wss://.` For any other scheme, `None`.

- [ ] **Step 1: Write the failing tests:** `plain_ws_warning_for_ws_scheme` (`ws://1.2.3.4:9000` gives `Some` text that contains `deprecated` and the URL) and `no_warning_for_wss_scheme` (`wss://1.2.3.4:9001` gives `None`).

- [ ] **Step 2: Run them.** `cargo test -p nym-gateway-client plain_ws_warning no_warning`. Expected: compile error.

- [ ] **Step 3: Implement.** In the loop of `connect_async_with_fallback`, before each attempt, `if let Some(message) = plain_ws_warning(url) { tracing::warn!("{message}") }`. This covers a fallback to `ws://` and a gateway whose only listener is `ws://`.

- [ ] **Step 4: Run the tests, fmt, clippy, commit**

```bash
cargo test -p nym-gateway-client
cargo fmt -p nym-gateway-client && cargo clippy -p nym-gateway-client --all-targets -- -D warnings
git add common/client-libs/gateway-client
git commit -m "gateway-client: warn when a connection uses ws://"
```

### Task 3: Gateway selection prefers gateways that announce WSS

**Files:**
- Modify: `common/client-core/src/init/helpers.rs:316-343` (`filter_by_tls`), tests in the same file from `:426`

**Interfaces:**
- Consumes: `ConnectableGateway::is_wss` (phase 2: true when the gateway has a `wss://` candidate).
- Produces: `filter_by_tls` rule. With `must_use_tls`: as today. Without it: when at least one gateway `is_wss()`, return only those; otherwise return all. `choose_gateway_by_latency` and `uniformly_random_gateway` both call it and need no other change. `get_specified_gateway` is not filtered: a gateway the user names is used as named.

- [ ] **Step 1: Write the failing tests** with a test type `struct G { id: u8, wss: bool }` implementing `ConnectableGateway`:

- `selection_prefers_wss_gateways`: `[wss, plain, wss]`, `must_use_tls = false`; assert the result holds the two WSS gateways only.
- `selection_falls_back_to_all_gateways_without_any_wss`: `[plain, plain]`; assert both returned.
- `must_use_tls_still_errors_without_wss`: `[plain]`, `must_use_tls = true`; assert `Err(ClientCoreError::NoWssGateways)`.

- [ ] **Step 2: Run them.** `cargo test -p nym-client-core init::helpers`. Expected: the first FAILS with three gateways returned.

- [ ] **Step 3: Implement** the rule in `filter_by_tls`.

- [ ] **Step 4: Run the tests, fmt, clippy, commit**

```bash
cargo test -p nym-client-core init::helpers
cargo fmt -p nym-client-core && cargo clippy -p nym-client-core --all-targets -- -D warnings
git add common/client-core
git commit -m "client-core: prefer gateways that announce WSS"
```

### Task 4: Clients stop using `ws://`

**Files:**
- Modify: `common/client-libs/gateway-client/src/client/config.rs:10-60`, `common/client-libs/gateway-client/src/error.rs:44-53`, `common/client-libs/gateway-client/src/client/websockets.rs`, `common/client-libs/gateway-client/src/client/mod.rs:200-212`
- Modify: `common/client-core/config-types/src/lib.rs:512-525`, `common/client-core/src/client/base_client/mod.rs:575`, `common/client-core/src/init/types.rs:39-89`, `common/client-core/src/init/helpers.rs:316-343`

**Interfaces:**
- Produces:
  - `pub const DEFAULT_ALLOW_PLAIN_WS: bool` in `nym_gateway_client::client::config`. This task adds it as `true` and the last step sets it to `false`.
  - `Connection::allow_plain_ws: bool` on `GatewayClientConfig`, and `pub fn with_plain_ws(mut self, allow_plain_ws: bool) -> Self`.
  - `GatewayClientError::PlainWsDisabled { address: String }`, message `the only listener of this gateway is ws:// ({address}), and ws:// is disabled. Choose a gateway that announces wss://`.
  - `GatewayConnection::allow_plain_ws: bool` in `nym-client-core-config-types` (`#[serde(default = ...)]` returning `DEFAULT_ALLOW_PLAIN_WS`), passed to `with_plain_ws` at `base_client/mod.rs:575`.
  - `connect_async_with_fallback` gains `allow_plain_ws: bool`. When false it skips listeners with scheme `ws`; if none is left it returns `PlainWsDisabled`.
  - `SelectedGateway::from_topology_node` gains `allow_plain_ws: bool`; when false it acts as `must_use_tls = true`. `filter_by_tls` does the same.

- [ ] **Step 1: SUPPLIED DURING BUILDING: the coverage level and the date.** The design says clients stop using `ws://` "once the network monitor shows that enough gateways announce WSS", and that the level and dates are decided when phase 2 is live. Get both before the last step of this task. Steps 2 to 5 can merge earlier: they add the setting with the default still `true`.

- [ ] **Step 2: Write the failing tests.**

`gateway-client/src/client/tests.rs`:
- `stored_ws_listener_is_refused_when_plain_ws_is_off`: `primary` is a `ws://` counting gateway, config `.with_plain_ws(false)`; assert `Err(GatewayClientError::PlainWsDisabled { .. })` and counter 0.
- `ws_fallback_is_skipped_when_plain_ws_is_off`: `primary` `wss://127.0.0.1:<closed>`, `fallback` counting gateway, `.with_plain_ws(false)`; assert `Err(NetworkConnectionFailed { .. })` and counter 0.
- `plain_ws_can_be_enabled_explicitly`: `primary` `ws://` fake gateway, `.with_plain_ws(true)`; assert `Ok`.

`client-core/src/init/types.rs`:
- `no_plain_ws_drops_the_ws_fallback`: hostless covered gateway, `from_topology_node(node, false, false, false)`; assert `fallback == None` and `primary` is `wss://1.2.3.4:9001/`.
- `no_plain_ws_rejects_a_ws_only_gateway`: assert `Err(ClientCoreError::UnsupportedWssProtocol { .. })`.

`client-core/config-types/src/lib.rs`: `gateway_connection_without_allow_plain_ws_uses_the_default` (a TOML section with only `gateway_response_timeout` parses, and the field equals `DEFAULT_ALLOW_PLAIN_WS`).

- [ ] **Step 3: Run them.** `cargo test -p nym-gateway-client plain_ws && cargo test -p nym-client-core no_plain_ws && cargo test -p nym-client-core-config-types allow_plain_ws`. Expected: compile errors.

- [ ] **Step 4: Implement** with `DEFAULT_ALLOW_PLAIN_WS = true`. Update every caller of `from_topology_node` and `connect_async_with_fallback` the compiler reports (among them `nym-network-monitor-v3/nym-network-monitor-route-client/src/session.rs:70`, which passes the value from its own config).

- [ ] **Step 5: Run the tests, fmt, clippy, commit**

```bash
cargo test -p nym-gateway-client -p nym-client-core -p nym-client-core-config-types
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings
git add common nym-network-monitor-v3 sdk
git commit -m "clients: a setting that turns ws:// listeners off, on by default for now"
```

- [ ] **Step 6: Flip the default,** on the supplied date. Set `DEFAULT_ALLOW_PLAIN_WS` to `false`. Run `cargo test --workspace`; tests that use `ws://` fake gateways must set `.with_plain_ws(true)` explicitly, so fix each one the run reports. Local network configurations (`envs/local.env` users, the localnet orchestrator in `tools/internal/localnet-orchestrator`) set `allow_plain_ws = true` in the client config they generate.

```bash
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
git add -A
git commit -m "clients: stop using ws:// by default"
```

### Task 5: `ws://` on localhost by default in ansible and the setup scripts

**Files:**
- Modify: `ansible/nym-node/roles/nym/defaults/main.yml` (`ws_localhost_only`, the `9000` rule at `:34`)
- Modify: `ansible/nym-node/playbooks/group_vars/all.yml`, `playbooks/inventory/all`
- Modify: `scripts/nym-node-setup/nym-node-install.sh`, `scripts/nym-node-setup/nym-node-cli.py:845`, `:1234-1290`, `scripts/nym-node-setup/network-tunnel-manager.sh:564`

**Interfaces:**
- Consumes: `ws_localhost_only`, `WS_LOCALHOST_ONLY`, `--ws-localhost-only` (phase 4).

- [ ] **Step 1: Confirm the gate.** This task needs the same supplied date as Task 4, and phase 4, Tasks 9 and 10 live: the monitor agents measure gateways over `wss://`, and the released `nym-node` reads `X-Real-IP`. Do not start without both.

- [ ] **Step 2: Ansible.** `ws_localhost_only: true` in the role defaults. The phase 4 logic is unchanged: the listener moves to `127.0.0.1:9000` only when nginx serves a valid WSS certificate, so a gateway without a certificate keeps its public listener and the role prints the phase 4 message. The phase 4 check for uncovered addresses also stays: under the new default, a hostless gateway that announces an address outside `wss_covered_ips` fails the play with the message that names the address. Its operator covers the address, stops announcing it, or sets `ws_localhost_only: false`. Remove the `{ port: 9000, proto: tcp }` UFW rule and add a task in `roles/nym/tasks/firewall.yml` that deletes an existing `9000/tcp` allow rule when `ws_bind_address` is `127.0.0.1:9000`. Document `ws_localhost_only: false` in `group_vars/all.yml` as the way to keep the old behaviour.

- [ ] **Step 3: Scripts.** `nym-node-install.sh`: `WS_LOCALHOST_ONLY` defaults to `true` when a certificate exists. `nym-node-cli.py`: `--ws-localhost-only` defaults to on, add `--public-ws` to turn it off, and drop `"9000/tcp"` from the UFW list at `:845` unless `--public-ws`. `network-tunnel-manager.sh:564`: remove `9000` from `NETWORK_FIREWALL_TCP_PORTS`, and in `configure_network_firewall` delete an existing accept rule for `tcp/9000`. `setup-nginx-proxy-wss.sh` and `quic_bridge_deployment.sh` need no change in this phase; confirm with `git grep -n 9000 scripts/nym-node-setup/quic_bridge_deployment.sh` (expected: no listener or firewall use).

- [ ] **Step 4: Check.** `bash -n` and `shellcheck` on the shell scripts, `python3 -m py_compile scripts/nym-node-setup/nym-node-cli.py`. Deploy with ansible to a gateway with a certificate and to one without; run the manual scripts on a third.
Expected on the hosts with a certificate: `ss -ltnH 'sport = :9000'` shows `127.0.0.1:9000`, `wss://` works, and from another machine `curl -m 5 http://<ip>:9000/` fails to connect. On the host without a certificate: the listener is public and the message is printed. On the phase 2 fallback host (IPv4-only certificate, announced IPv6 address), with no `ws_localhost_only` in the inventory: the play fails and names the IPv6 address, and `nym-node-cli.py install` without `--public-ws` exits non-zero with the same message.

- [ ] **Step 5: Commit**

```bash
git add ansible/nym-node scripts/nym-node-setup
git commit -m "ansible and setup scripts: bind the ws listener to localhost by default"
```

### Task 6: Operator upgrade guide and docs

**Files:**
- Modify: `documentation/docs/content/operators/changelog.mdx` (new section above "Nym Bridges Upgrade & Implementation Guide" at `:38`, two imports after `:24`)
- Create: `documentation/docs/components/operators/snippets/ws-removal-upgrade-manual.mdx`, `ws-removal-upgrade-ansible.mdx`
- Modify: `documentation/docs/content/operators/nodes/nym-node/configuration/proxy-configuration.mdx`, `documentation/docs/content/operators/orchestration/ansible.mdx`, `documentation/docs/components/operators/snippets/ports-nym-node.mdx`

**Interfaces:**
- Consumes: Task 5. Format: the bridges guide (`changelog.mdx:38-65`, `bridge-upgrade-manual.mdx`, `bridge-upgrade-ansible.mdx`): a `##` section with a `Callout`, a **Changes** list that links each changed script and doc, `### Steps to ...` with a `Tabs` block of two `MyTab`s that render the two snippets, each snippet a `<Steps>` list with `###### Title [#anchor]` headings and a last step "Validate".

- [ ] **Step 1: Write the changelog section** "Plain WebSocket (`ws://`) Removal Guide". Callout: Nym clients no longer use `ws://`; gateways serve clients over `wss://` on `9001` only, and the nym-node client port `9000` listens on localhost. A gateway without a certificate is not reachable by current clients: get a hostname certificate or an IP certificate first (link the phase 2 guide). Changes list: `nym-node-install.sh`, `nym-node-cli.py` (`--public-ws`), Network Tunnel Manager (no longer opens `tcp/9000`), Ansible (`ws_localhost_only` defaults to `true`), the proxy configuration page.

- [ ] **Step 2: Write `ws-removal-upgrade-manual.mdx`.** Steps: (1) check the certificate first, with the Validate command of the phase 1 or phase 2 guide; (2) set `ws_bind_address = '127.0.0.1:9000'` under `[gateway_tasks]` in `config.toml`, or rerun `nym-node-cli.py install`, then `systemctl restart nym-node`; (3) nginx set up by hand: `proxy_pass http://127.0.0.1:9000;` in the `9001` server block, `nginx -t && systemctl reload nginx`; (4) rerun `./network-tunnel-manager.sh configure_network_firewall`, which closes `tcp/9000`, and close it at the provider; (5) Validate:

```sh
ss -lntup | grep -E ':9000|:9001'
```

Expect `nym-node` on `127.0.0.1:9000` and `nginx` on `tcp/9001`. From another machine, `openssl s_client -connect <HOSTNAME>:9001 </dev/null 2>/dev/null | grep 'Verify return code'` prints `Verify return code: 0 (ok)`, and `curl -m 5 http://<HOSTNAME>:9000/` prints `Failed to connect` or times out.

- [ ] **Step 3: Write `ws-removal-upgrade-ansible.mdx`.** Steps: `git pull`; from `ansible/nym-node/playbooks` run `ansible-playbook deploy.yml` (the nym role changes the bind address, so `-t nginx` alone is not enough; `-l` limits the run); close `tcp/9000` at the provider; Validate with `ansible all -m shell -a "ss -lntup | grep -E ':9000|:9001'"` and the same expected output. Closing paragraph: `ws_localhost_only: false` keeps the public listener.

- [ ] **Step 4: Update the reference pages:** remove `9000` from the public ports table in `ports-nym-node.mdx`, and state in `proxy-configuration.mdx` and `ansible.mdx` that `ws://` is removed. One paragraph per line.

- [ ] **Step 5: Build and commit**

Run: `cd documentation/docs && pnpm build`
Expected: no MDX error; the new section renders with two tabs.

```bash
git add documentation/docs
git commit -m "Operator docs: ws:// removal guide"
```

## Acceptance map

The design gives phase 5 no acceptance list. These checks stand in for one.

| Design statement | Covered by |
|---|---|
| Fallback to `ws://` only when TCP cannot connect; a certificate failure makes the gateway unusable | Task 1 tests |
| Deprecation warning on `ws://` | Task 2 tests |
| Selection prefers gateways that announce WSS | Task 3 tests |
| Clients stop using `ws://` | Task 4 tests and step 6 |
| The ansible setting binds `ws://` to localhost by default; nginx still reaches nym-node | Task 5, step 4 |
