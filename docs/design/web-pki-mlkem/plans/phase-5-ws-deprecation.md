# Phase 5: Deprecate and Remove `ws://` Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A client warns when it uses `ws://`, prefers gateways that announce WSS, and then drops the `ws://` entries from its listener list, so that only gateways with WSS can be entry gateways; ansible and the setup scripts then bind `ws://` to localhost by default. NymVPN then requires a minimum network version.

**Architecture:** The phase 2 client tries the entries of its ordered listener list in order and goes to the next entry after any error (the design's "Client connection order across the phases"). A configuration value, `allow_plain_ws`, decides whether the list has `ws://` entries at all; its default flips when phase 5 starts. Gateway selection filters to WSS gateways when any exist, and only to them once `allow_plain_ws` is false.

**Tech Stack:** Rust (tokio, tokio-tungstenite, tokio-rustls and rcgen in tests), Ansible, bash, Python, MDX on Nextra (the docs site in `documentation/docs`, built with pnpm).

**Spec:** `docs/design/web-pki-mlkem/2026-12-07-gateway-pq-tls-design.md`, section "Phase 5", the section "Client connection order across the phases", and the decision "During the transition, a client goes to the next entry of its list after any error". Shared names: `docs/design/web-pki-mlkem/plans/README.md`.

## Global Constraints

- Two states only (decided 2026-12-08). During the transition the client list ends with the `ws://` entries, and any error on an entry, TCP or TLS, moves the client to the next entry. After phase 5 the list has no `ws://` entry; a step from `wss://<ip>` to `wss://<hostname>` after any error stays. There is no stage in which `ws://` is used only after a TCP failure (Task 1 is removed).
- nginx still reaches nym-node on `127.0.0.1:9000` after `ws://` is closed to the public.
- The coverage condition (N1, decided 2026-12-08): phase 5 starts when 80% or more of entry gateways pass the IP address certificate check on every announced IP address, for 4 weeks in a row. The measure is the coverage share that phase 4 reports (the check result, not "gateways that announce WSS"). At more than 50%, NymVPN mixnet mode can rely on `wss://<ip>`. The dates of Tasks 4 and 5 are not set; the changelog announces them. Do not release Task 4, step 6 or Task 5 before the condition holds.
- A gateway must have WSS in phase 5: a gateway that announces no WSS port cannot be an entry gateway after Task 4, step 6. Before that it takes the main penalty of phase 4.
- When `ws://` and the authenticator are both removed from NymVPN, NymVPN requires a minimum network version (decided 2026-12-08). That check lives in the nym-vpn-client repository and is not a task of this plan. This plan adds no gate on NymVPN app versions.
- Tasks 2 and 3 need phase 3. Tasks 4 to 6 and 9 wait for the coverage condition.
- Docs order: Task 7 (explanation page) and Task 8 (advance notice) are published before the Task 4, step 6 release. Task 6 (upgrade guide) and Task 9 (port pages) are published with the Task 5 release. Task 10 verifies each of them.
- Docs placeholders. No task writes a date, a coverage level or a version from memory or by estimate. Until the value is supplied, the docs hold the token from this table, in backticks. Task 10, step 5 blocks publication while a token is left.

| Placeholder | Meaning | Supplied with |
|---|---|---|
| `<WS_WARNING_RELEASE>`, `<WS_WARNING_DATE>` | Client release that carries Tasks 2 and 3, and its date | That release |
| `<WS_CLIENT_REMOVAL_RELEASE>`, `<WS_CLIENT_REMOVAL_DATE>` | Client release that carries Task 4, step 6, and its date | Task 4, step 1 |
| `<WS_GATEWAY_DEFAULT_RELEASE>`, `<WS_GATEWAY_DEFAULT_DATE>` | Release of Task 5, and its date | Task 5, step 1 |

The coverage level is no longer a placeholder: the docs state the N1 condition (80% or more of entry gateways pass the IP address certificate check for 4 weeks in a row). `<WS_FALLBACK_RELEASE>` and `<WS_FALLBACK_DATE>` are gone with Task 1. The phase 5 docs are published only with the phase 5 releases, when each release and date in the table exists; before that, any operator page that names one of them says "not set; the changelog announces it" or "a later client release that the changelog names".

- Docs style: Diataxis type in the frontmatter (`diataxis:`), one paragraph per line, plain technical English, British spelling, no person names. The docs describe transport encryption only: mixnet packets keep their own encryption.
- Every Rust task ends with `cargo fmt`, `cargo clippy --all-targets` on the touched crates, the tests, then a commit. Plain commit messages, no trailers, never push.

## Review Focus

1. During the transition, a TLS failure on `wss://` moves the client to its next entry, which can be `ws://`. Expected: the warning of Task 2 is logged for the `ws://` connection. This is the accepted downgrade risk of the transition (the design, phase 5, item 1).
2. After Task 4, step 6, a TLS failure on `wss://<ip>` moves to `wss://<hostname>` when the client permits hostnames, and never to `ws://`. Test in Task 4 (`no_plain_ws_keeps_the_hostname_after_the_ip`).
3. A gateway registration stored before Task 4, with a `ws://` primary listener. Expected after Task 4: the start and key refresh build their lists without `ws://` entries; key refresh first reads the gateway's current entry, so when the gateway now announces WSS the client uses it at start and at key refresh, and otherwise it stops with `NoUsableListener` and does not connect in plain text. Test in Task 4 (`the_connect_list_has_no_ws_entry_when_plain_ws_is_off`, `a_stored_ws_only_registration_has_no_usable_listener`, `key_refresh_drops_stored_ws_entries_when_plain_ws_is_off`, `key_refresh_reads_the_current_gateway_entry_first`).
4. A local or test network that has only `ws://` gateways. Expected: an explicit setting keeps it working after Task 4. Test in Task 4 (`plain_ws_can_be_enabled_explicitly`).
5. A network where no gateway announces WSS. Expected: selection still returns a gateway while `allow_plain_ws` is true. Test in Task 3 (`selection_falls_back_to_all_gateways_without_any_wss`).

## File Structure

- `common/client-libs/gateway-client/src/client/websockets.rs`: the warning (Task 2).
- `common/client-core/config-types/src/lib.rs` (`GatewayConnection`): the user-facing setting `allow_plain_ws`.
- `common/client-core/src/init/helpers.rs`: selection preference. `common/client-core/src/init/types.rs` (`listener_options`, `connect_listeners`) and `common/client-core/src/init/mod.rs` (registration and key refresh): listener choice.
- `ansible/nym-node/roles/nym/defaults/main.yml`, `scripts/nym-node-setup/*`.
- `documentation/docs/content/operators/changelog.mdx`: the advance notice (Task 8) and the upgrade guide (Task 6).
- `documentation/docs/components/operators/snippets/ws-removal-*.mdx`: `ws-removal-changelog.mdx`, `ws-removal-upgrade-manual.mdx`, `ws-removal-upgrade-ansible.mdx` (Task 6), `ws-removal-timeline.mdx` (Task 7), `ws-removal-advance-notice.mdx` (Task 8).
- `documentation/docs/content/operators/nodes/nym-node/configuration/ws-removal.mdx` and `_meta.js` in the same directory: the explanation page and its navigation link (Task 7).
- `documentation/docs/components/operators/snippets/ports-nym-node.mdx` and the other port pages: Task 9.

---

### Task 1: removed

Removed on 2026-12-08. This task made a client go to the next listener only when it could not open a TCP connection, and end the attempt on a TLS failure, a certificate validation failure or a failed WebSocket upgrade. The author decided that there is no such stage: during the transition a client goes to the next entry of its list after any error, and phase 5 removes the `ws://` entries (Task 4), so a TLS failure can no longer lead to `ws://`. A step from `wss://<ip>` to `wss://<hostname>` after any error stays, because it is not a downgrade. The task keeps its number so that the references from the README and the other plans stay valid. Its tests (`tls_garbage_does_not_fall_back`, `untrusted_certificate_does_not_fall_back` and the others) are not written.

### Task 2: Deprecation warning for `ws://`

**Files:**
- Modify: `common/client-libs/gateway-client/src/client/websockets.rs`

**Interfaces:**
- Produces: `fn plain_ws_warning(url: &Url) -> Option<String>`, private. For scheme `ws` it returns: `connecting to the gateway at {url} over ws://, without TLS. ws:// is deprecated and a later release removes it. Choose a gateway that announces wss://.` For any other scheme, `None`.

- [ ] **Step 1: Write the failing tests:** `plain_ws_warning_for_ws_scheme` (`ws://1.2.3.4:9000` gives `Some` text that contains `deprecated` and the URL) and `no_warning_for_wss_scheme` (`wss://1.2.3.4:9001` gives `None`).

- [ ] **Step 2: Run them.** `cargo test -p nym-gateway-client -- plain_ws_warning no_warning`. Expected: compile error.

- [ ] **Step 3: Implement.** In the loop over the listener list (phase 2, Task 10), before each attempt, `if let Some(message) = plain_ws_warning(url) { tracing::warn!("{message}") }`. This covers a step to a `ws://` entry and a gateway whose list has only `ws://` entries.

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
- Consumes: `ConnectableGateway::is_wss` (phase 2, Task 11: true when the gateway announces a WSS port, with or without a hostname).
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

Changed on 2026-12-10: the first version of this task added a constant default, a `GatewayClientConfig` field, a new `nym-gateway-client` error and a parameter of the connect function. The phase 2 client builds and filters its listener lists in `nym-client-core` (`ListenerOptions`), and `nym-gateway-client` dials the list it gets, so this task changes only the place that builds `ListenerOptions`. It also reaches registration and key refresh, which the first version did not.

**Files:**
- Modify: `common/client-core/config-types/src/lib.rs` (`GatewayConnection`), `common/client-core/src/init/types.rs` (`listener_options`, `connect_listeners`), `common/client-core/src/init/mod.rs` (gateway selection for a new registration, `refresh_gateway_keys`), `common/client-core/src/init/helpers.rs` (`filter_by_tls`), `common/client-core/src/client/base_client/mod.rs` (the connect list at start)
- Modify: `common/client-core/src/cli_helpers/client_refresh_gateway_keys.rs`, `sdk/rust/nym-sdk/src/mixnet/client.rs`, `wasm/client/src/client.rs`, `nym-registration-client/src/builder/config.rs`

**Interfaces:**
- Produces:
  - `GatewayConnection::allow_plain_ws: bool` in `nym-client-core-config-types` (`debug.gateway_connection`). `Default` gives `true` in this task, and step 6 changes it to `false`. The struct has `#[serde(default)]`, so a config file without the field takes the default.
  - Every path that builds `ListenerOptions` for a list it dials or selects by sets `plain_ws` to `allow_plain_ws && !force_tls`, in place of `!force_tls` from phase 2. The stored lists are the exception: the next item gives their rule. Every path that builds `ListenerOptions` passes the setting: gateway selection for a new registration (`uniformly_random_gateway`, `choose_gateway_by_latency`, `filter_by_listeners`), and the list that the registration dials, so registration dials no `ws://` entry; the connect list at start (`connect_listeners`); key refresh (`refresh_gateway_keys` through `connect_listeners` or its stored-list fallback, and `cli_helpers/client_refresh_gateway_keys.rs`); the SDK, the wasm client and `nym-registration-client`. A stored list with `ws://` entries therefore loses them at start and at key refresh.
  - `connect_listeners` gains `allow_plain_ws` next to `force_tls`.
  - Key refresh already reads the gateway's current entry since phase 2 (#7503, decided 2026-12-14), and falls back to the stored list when nym-api cannot be reached. Phase 5 changes what key refresh stores: phase 2 stores the list it dialled, which would lose the `ws://` entries once `allow_plain_ws` is false and so turn a stored list into a TLS-required one. From this task the stored list is built with `plain_ws` set to `!force_tls && stored.has_plain_ws()`, without `allow_plain_ws`; only the dialled list applies `allow_plain_ws`. So a stored list without a `ws://` entry still means that the user asked for TLS and stays TLS-only, and a later change of `allow_plain_ws` to true gives the `ws://` entries back. The stored-list fallback drops `ws://` entries when `allow_plain_ws` is false, and hostname entries when `no_hostname` is set. A new registration follows the same rule: it dials the list with `plain_ws` set to `allow_plain_ws && !force_tls`, and stores the list built with `plain_ws` set to `!force_tls`. `from_topology_node` builds the stored list, and the registration dials it without its `ws://` entries when `allow_plain_ws` is false. So a registration made while `allow_plain_ws` is false is not stored as TLS required, and setting `allow_plain_ws` back to true gives its `ws://` entries back.
  - No new error type. A stored gateway that has no `wss://` entry left ends with `ClientCoreError::NoUsableListener` at start and at key refresh. Gateway selection ends with `NoWssGateways` or `UnsupportedWssProtocol`, as for `must_use_tls`. `filter_by_tls` uses `plain_ws` of the options, so a gateway without a WSS port is not selected as an entry gateway.
  - `nym-gateway-client` does not change: it dials the list it gets. The network monitor route sessions (`nym-network-monitor-v3/nym-network-monitor-route-client/src/session.rs`) use the default value, as a default client does.

- [ ] **Step 1: Confirm the coverage condition.** Step 6 needs N1: the coverage share of phase 4 shows 80% or more of entry gateways passing the IP address certificate check for 4 weeks in a row. The release date is not set; the changelog announces it before the release. Steps 2 to 5 can merge earlier: they add the setting with the default still `true`.

- [ ] **Step 2: Write the failing tests.**

`client-core/src/init/types.rs`:
- `no_plain_ws_drops_the_ws_entries`: hostless gateway that announces `wss_port`, default `address family`, `allow_plain_ws = false`; assert the list is exactly `wss://1.2.3.4:9001/`.
- `no_plain_ws_rejects_a_ws_only_gateway`: assert `Err(ClientCoreError::UnsupportedWssProtocol { .. })`.
- `no_plain_ws_keeps_the_hostname_after_the_ip`: gateway with a hostname, `allow_plain_ws = false`; assert the list is `wss://1.2.3.4:9001/`, `wss://gateway.example:9001/`.
- `the_connect_list_has_no_ws_entry_when_plain_ws_is_off`: a stored list with `ws://` entries and a topology entry with a WSS port; assert `connect_listeners` returns only `wss://` entries.
- `a_stored_ws_only_registration_has_no_usable_listener`: a stored list `ws://1.2.3.4:9000` and a topology entry without a WSS port; assert `connect_listeners` returns `None`, and the start maps it to `NoUsableListener`.
- `key_refresh_drops_stored_ws_entries_when_plain_ws_is_off`: the stored-list fallback (gateway not in the list from nym-api) on a stored `wss://`, `ws://` list with `allow_plain_ws = false`; assert only the `wss://` entry is dialled.
- `key_refresh_reads_the_current_gateway_entry_first`: a stored list `ws://1.2.3.4:9000`, a gateway list whose entry for that gateway now announces WSS port 9001, `allow_plain_ws = false`; assert that the stored list after the key refresh is `wss://1.2.3.4:9001/`, `ws://1.2.3.4:9000/`, and that key refresh dials only `wss://1.2.3.4:9001/`. A third case sets `allow_plain_ws = true` on the same stored list and asserts that key refresh dials both entries. A fourth case starts from a stored TLS-only list `wss://1.2.3.4:9001/` with `force_tls = false` and `allow_plain_ws = true`, and asserts that the stored list after the rewrite is still `wss://1.2.3.4:9001/` only. A second case with a gateway list that cannot be fetched asserts the warning and the stored list.
- `a_registration_with_plain_ws_off_stores_its_ws_entries`: a new registration with `force_tls = false` and `allow_plain_ws = false` with a gateway that announces WSS port 9001 and plain websocket port 9000; assert that it dials only `wss://1.2.3.4:9001/`, and stores `wss://1.2.3.4:9001/`, `ws://1.2.3.4:9000/`.
- `plain_ws_can_be_enabled_explicitly`: the same stored list and a topology entry without a WSS port, `allow_plain_ws = true`; assert the `ws://` entry is kept.

`client-core/config-types/src/lib.rs`: `gateway_connection_without_allow_plain_ws_uses_the_default` (a TOML section with only `gateway_response_timeout` parses, and the field equals the `Default` value).

- [ ] **Step 3: Run them.** `cargo test -p nym-client-core -- plain_ws && cargo test -p nym-client-core-config-types -- allow_plain_ws`. Expected: compile errors.

- [ ] **Step 4: Implement** with the default `true`. Update every caller of `listener_options` and `connect_listeners` that the compiler reports.

- [ ] **Step 5: Run the tests, fmt, clippy, commit**

```bash
cargo test -p nym-client-core -p nym-client-core-config-types
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings
git add common sdk wasm nym-registration-client
git commit -m "clients: a setting that turns ws:// listeners off, on by default for now"
```

- [ ] **Step 6: Flip the default,** in the release that the changelog announces, after the coverage condition of step 1 holds. Set the `Default` of `allow_plain_ws` to `false`. Run `cargo test --workspace`; tests that build a list with `ws://` entries through `listener_options` must pass `allow_plain_ws = true` explicitly, so fix each one the run reports. Local network configurations (`envs/local.env` users, the localnet orchestrator in `tools/internal/localnet-orchestrator`) set `allow_plain_ws = true` in the client config they generate.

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

- [ ] **Step 1: Confirm the gate.** This task needs the coverage condition of Task 4, step 1, a release date that the changelog announces, and phase 4, Tasks 9 and 10 live: the monitor agents measure gateways over `wss://`, and the released `nym-node` reads `X-Real-IP`. Do not start without both.

- [ ] **Step 2: Ansible.** `ws_localhost_only: true` in the role defaults. The phase 4 logic is unchanged: the listener moves to `127.0.0.1:9000` only when nginx serves a valid WSS certificate, so a gateway without a certificate keeps its public listener and the role prints the phase 4 message. The phase 2 and phase 4 checks for uncovered addresses also stay: every announced address must be covered by the certificate, and a gateway that announces an address outside `ip_cert_covered` fails the play with the message that names the address. Its operator covers the address or stops announcing it. Make the `{ port: 9000, proto: tcp }` UFW rule depend on the effective bind address: the rule stays unless `ws_bind_address` is `127.0.0.1:9000`, and a task in `roles/nym/tasks/firewall.yml` deletes an existing `9000/tcp` allow rule only in that case. A gateway without a certificate, or with `ws_localhost_only: false`, keeps its public listener and its firewall rule. Document `ws_localhost_only: false` in `group_vars/all.yml` as the way to keep the old behaviour.

- [ ] **Step 3: Scripts.** `nym-node-install.sh`: `WS_LOCALHOST_ONLY` defaults to `true` when a certificate exists. `nym-node-cli.py`: `--ws-localhost-only` defaults to on, add `--public-ws` to turn it off, and drop `"9000/tcp"` from the UFW list at `:845` only when the listener moves to localhost: it stays with `--public-ws` and when no certificate exists. `network-tunnel-manager.sh`: keep `9000` open unless `nym-node` listens on loopback only (read `ws_bind_address` from `config.toml`, or `ss -ltnH 'sport = :9000'`); in that case leave `9000` out of the accept rules and delete an existing accept rule for `tcp/9000` in `configure_network_firewall`. `NETWORK_FIREWALL_TCP_PORTS` (`:564`) and the `iptables -P INPUT DROP` at `:922-923` mean that an unconditional removal would block a public listener. `setup-nginx-proxy-wss.sh` and `quic_bridge_deployment.sh` need no change in this phase; confirm with `git grep -n 9000 scripts/nym-node-setup/quic_bridge_deployment.sh` (expected: no listener or firewall use).

- [ ] **Step 4: Check.** `bash -n` and `shellcheck` on the shell scripts, `python3 -m py_compile scripts/nym-node-setup/nym-node-cli.py`. Deploy with ansible to a gateway with a certificate and to one without; run the manual scripts on a third.
Expected on the hosts with a certificate: `ss -ltnH 'sport = :9000'` shows `127.0.0.1:9000`, `wss://` works, and from another machine `curl -m 5 http://<ip>:9000/` fails to connect. On the host without a certificate: the listener is public, the message is printed, the firewall still accepts `tcp/9000`, and from another machine `curl -m 5 http://<ip>:9000/` gets an answer from `nym-node`. On the phase 2 fallback host (IPv4-only certificate, announced IPv6 address), with no `ws_localhost_only` in the inventory: the play fails and names the IPv6 address, and `nym-node-cli.py install` without `--public-ws` exits non-zero with the same message.

- [ ] **Step 5: Commit**

```bash
git add ansible/nym-node scripts/nym-node-setup
git commit -m "ansible and setup scripts: bind the ws listener to localhost by default"
```

### Task 6: Operator upgrade guide in the changelog

Publish with the Task 5 release, not before. Task 8 already added a `ws://` section to the changelog. This task adds the guide above it.

**Files:**
- Create: `documentation/docs/components/operators/snippets/ws-removal-changelog.mdx`
- Create: `documentation/docs/components/operators/snippets/ws-removal-upgrade-manual.mdx`
- Create: `documentation/docs/components/operators/snippets/ws-removal-upgrade-ansible.mdx`
- Modify: `documentation/docs/content/operators/changelog.mdx` (three imports, one new section)

**Interfaces:**
- Consumes: Task 5 (scripts and role), Task 7 (the explanation page and its anchors), Task 9 (the port pages the Changes list links).
- Format: the bridges guide (`changelog.mdx:38-65`, `bridge-upgrade-manual.mdx`, `bridge-upgrade-ansible.mdx`). A `##` section, a `Callout`, a **Changes** list that links each changed script and page, then `### Steps to ...` with a `Tabs` block of two `MyTab`s. Each step snippet starts with `import { Steps } from 'nextra/components';`, holds one `<Steps>` list with `#### Title [#anchor]` headings, and ends with a step named "Validate".
- Produces: the anchors `#ws-removal-guide` and `#ws-removal-steps` on `/operators/changelog`.

- [ ] **Step 1: Add the imports.** In `changelog.mdx`, put these three lines after the last `import ... from 'components/operators/snippets/...'` line (today `:24`, `BridgeUpgradeAnsible`; the guides of phases 1, 2 and 4 and Task 8 add lines there first) and before the `mdx-client-snippets` import:

```js
import WsRemovalChangelog from 'components/operators/snippets/ws-removal-changelog.mdx';
import WsRemovalUpgradeManual from 'components/operators/snippets/ws-removal-upgrade-manual.mdx';
import WsRemovalUpgradeAnsible from 'components/operators/snippets/ws-removal-upgrade-ansible.mdx';
```

- [ ] **Step 2: Add the section.** The changelog is sorted newest first. Put this block after `<VarInfo />` and before the first `## ` heading of the file on the day of the release (today that heading is "Nym Bridges Upgrade & Implementation Guide" at `:38`). The advance notice of Task 8 stays in its place below.

````mdx
## Plain WebSocket (`ws://`) Removal Guide [#ws-removal-guide]

<WsRemovalChangelog />

### Steps to Move `ws://` to Localhost [#ws-removal-steps]

<div>
  <Tabs items={[<>Manual steps</>, <>Ansible</>,]} defaultIndex="0">
    <MyTab>
<WsRemovalUpgradeManual />
    </MyTab>
    <MyTab>
<WsRemovalUpgradeAnsible />
    </MyTab>
  </Tabs>
</div>
````

- [ ] **Step 3: Write `ws-removal-changelog.mdx`.** First line: `import { Callout } from 'nextra/components';`. Then two parts.

Part 1, a `<Callout>` with these statements, each one sentence:
  - From the client release `<WS_CLIENT_REMOVAL_RELEASE>`, Nym clients do not use `ws://`.
  - A gateway serves clients over `wss://` on port `9001`. The `nym-node` client port `9000` listens on `127.0.0.1`, and nginx forwards to it.
  - Clients skip a gateway that announces no WSS port, and a gateway without a WSS port can no longer be an entry gateway. Get an IP certificate first (link `/operators/changelog#ip-address-certificates`, the phase 2 guide; confirm the anchor in the built page).
  - This change is about transport encryption between client and gateway. Mixnet packets keep their own encryption.
  - A bold last line: follow the steps below (link `#ws-removal-steps`), and read the background page (link `/operators/nodes/nym-node/configuration/ws-removal`).

Part 2, the line `**Changes**` and this list. Each item starts with a link, as in the bridges guide:
  - `nym-node-install.sh` (`https://github.com/nymtech/nym/blob/develop/scripts/nym-node-setup/nym-node-install.sh`): binds the client port to `127.0.0.1:9000` when a certificate exists.
  - `nym-node-cli.py` (same directory): `--ws-localhost-only` is on by default, new `--public-ws` turns it off, `9000/tcp` leaves the UFW list.
  - Network Tunnel Manager (`network-tunnel-manager.sh`): no longer opens `tcp/9000` when `nym-node` listens on `127.0.0.1:9000`, and then deletes an existing accept rule for it. A public listener keeps its rule.
  - Ansible (`/operators/orchestration/ansible`): `ws_localhost_only` defaults to `true`; the play fails and names the address when an announced address is not covered by the certificate.
  - Port reference (`/operators/nodes/preliminary-steps/vps-setup#nym-node-port-reference`): `9000` is a localhost port on gateways.
  - `ws://` retirement (`/operators/nodes/nym-node/configuration/ws-removal`): what clients do in each step, and the timeline.

- [ ] **Step 4: Write `ws-removal-upgrade-manual.mdx`.** Intro line: "For gateways. Run everything as `root`, in this order." Steps, with these headings and anchors:

1. `#### Check the WSS certificate [#ws-removal-manual-check-the-wss-certificate]`. The reader runs the Validate command of the phase 1 guide (hostname) or the phase 2 guide (IP certificate). Without a valid certificate the reader stops here and gets one first.
2. `#### Check the announced addresses [#ws-removal-manual-check-the-announced-addresses]`. Commands and rule:

```sh
curl -s http://127.0.0.1:8080/api/v1/host-information | jq '.data | {ip_address, hostname}'
curl -s http://127.0.0.1:8080/api/v1/gateway/client-interfaces/mixnet-websockets | jq
```

Every announced address must be covered by the certificate: every address in `ip_address` must be an IP address SAN of the IP certificate (the Validate step of the phase 2 guide prints them). This holds with a hostname too, because clients try `wss://<ip>` first. If one is missing, the reader adds it to the certificate (phase 2 guide) or stops announcing it. State that the tooling refuses to continue and names the address.
3. `#### Bind the client port to localhost [#ws-removal-manual-bind-the-client-port-to-localhost]`. Rerun `nym-node-cli.py install`, or set `ws_bind_address = '127.0.0.1:9000'` under `[gateway_tasks]` in `config.toml`. Then `systemctl restart nym-node`.
4. `#### Point nginx at localhost [#ws-removal-manual-point-nginx-at-localhost]`. Only for nginx set up by hand: `proxy_pass http://127.0.0.1:9000;` in the `9001` server block, then `nginx -t && systemctl reload nginx`.
5. `#### Close port 9000 [#ws-removal-manual-close-port-9000]`. Download NTM as the bridges guide does, run `./network-tunnel-manager.sh configure_network_firewall`, and close `tcp/9000` in the provider's firewall or security group.
6. `#### Validate [#ws-removal-manual-validate]`. Three checks, in this order, each with its command and expected output.

On the server:

```sh
ss -lntp | grep -E ':9000|:9001'
```

```
LISTEN 0 1024     127.0.0.1:9000  0.0.0.0:*  users:(("nym-node",pid=<PID>,fd=<FD>))
LISTEN 0 511        0.0.0.0:9001  0.0.0.0:*  users:(("nginx",pid=<PID>,fd=<FD>))
LISTEN 0 511           [::]:9001     [::]:*  users:(("nginx",pid=<PID>,fd=<FD>))
```

The only `:9000` line is `127.0.0.1:9000`. A line with `0.0.0.0:9000`, `*:9000` or `[::]:9000` is a failure. The backlog numbers and the count of nginx workers differ between hosts. Copy the output of the Task 5, step 4 host into the snippet, with the PIDs replaced.

From another machine, `ws://` is closed. Run it once for each announced address:

```sh
curl -m 5 http://<PUBLIC_IP>:9000/
```

Expected: `curl: (7) Failed to connect to <PUBLIC_IP> port 9000` with exit code `7`. When a firewall drops the packets, curl prints `curl: (28) Connection timed out` with exit code `28`. An HTTP reply of any kind is a failure.

From another machine, `wss://` works on every announced address, also on a gateway with a hostname, because clients try `wss://<ip>` first. The provider firewall is only visible from outside. First the IP address certificate, once for each announced address (an IPv6 address goes in brackets, `https://[<IPV6>]:9001/`, with `curl -g`):

```sh
curl -sS -m 5 -o /dev/null -w '%{ssl_verify_result}\n' https://<PUBLIC_IP>:9001/
```

With a hostname, also the hostname certificate on each address:

```sh
curl -sS -m 5 -o /dev/null -w '%{ssl_verify_result}\n' --resolve <HOSTNAME>:9001:<PUBLIC_IP> https://<HOSTNAME>:9001/
```

Expected for both: `0`. Then the WebSocket session, with each announced address, and with the hostname when there is one:

```sh
wscat -c wss://<PUBLIC_IP>:9001
wscat -c wss://<HOSTNAME>:9001
```

Expected: `Connected (press CTRL+C to quit)`.

Closing paragraph after `</Steps>`: `--public-ws` keeps the public listener, and current clients still do not use it.

- [ ] **Step 5: Write `ws-removal-upgrade-ansible.mdx`.** Intro line: "For gateways. Other nodes keep their setup." Steps:

1. `#### Update the playbooks [#ws-removal-ansible-update-the-playbooks]`: `git pull` in the clone of the nym repository.
2. `#### Check the announced addresses [#ws-removal-ansible-check-the-announced-addresses]`: the rule of the manual step 2. The play fails for a host that announces an uncovered address and prints the address. The operator opens `tcp/80` on the address and runs again so the certificate covers it, or removes the address from the inventory.
3. `#### Run the playbook [#ws-removal-ansible-run-the-playbook]`: from `ansible/nym-node/playbooks`, `ansible-playbook deploy.yml`. The `nym` role changes the bind address, so `-t nginx` alone is not enough. `-l` limits the run. A host without a certificate keeps its public listener, and the role prints the phase 4 message.
4. `#### Close port 9000 at your provider [#ws-removal-ansible-close-port-9000-at-your-provider]`: only for a host whose listener is on `127.0.0.1:9000` after the run. A host without a certificate, or with `ws_localhost_only: false`, keeps its public listener: keep `tcp/9000` open for it.
5. `#### Validate [#ws-removal-ansible-validate]`:

```sh
ansible all -m shell -a "ss -lntp | grep -E ':9000|:9001'"
```

Expected for each host whose listener moved: the three lines of the manual Validate step, with `127.0.0.1:9000` the only `:9000` line. For a host that keeps its public listener, the expected `:9000` line is `[::]:9000` (or `0.0.0.0:9000`) for `nym-node`, and the role printed the phase 4 message; skip the "`ws://` is closed" check for that host. Then, from the control machine and for each host, the two `curl` checks and the `wscat` check of the manual Validate step, with the same expected output. Refer to them by link (`#ws-removal-manual-validate`) and repeat the commands, so the tab stands alone.

Closing paragraph after `</Steps>`: `ws_localhost_only: false` in `group_vars` or per host keeps the public listener.

- [ ] **Step 6: Check the commands on a real host.** Run each Validate command against the Task 5, step 4 gateways (one with a hostname, one with an IP certificate). Paste the real output into the snippets. If a command prints something other than the expected text above, correct the snippet and this plan in the same commit.

- [ ] **Step 7: Run Task 10, then commit**

```bash
git add documentation/docs/content/operators/changelog.mdx documentation/docs/components/operators/snippets/ws-removal-changelog.mdx documentation/docs/components/operators/snippets/ws-removal-upgrade-manual.mdx documentation/docs/components/operators/snippets/ws-removal-upgrade-ansible.mdx
git commit -m "Operator docs: ws:// removal guide"
```

### Task 7: Explanation page for the `ws://` retirement

Write this page before Task 8. Publish both before the Task 4, step 6 release.

**Files:**
- Create: `documentation/docs/content/operators/nodes/nym-node/configuration/ws-removal.mdx`
- Create: `documentation/docs/components/operators/snippets/ws-removal-timeline.mdx`
- Modify: `documentation/docs/content/operators/nodes/nym-node/configuration/_meta.js`

**Interfaces:**
- Consumes: the design, section "Phase 5", the flowchart "Client connection order across the phases", and the decision on announced addresses. The placeholder table in Global Constraints.
- Produces: the page `/operators/nodes/nym-node/configuration/ws-removal` with the anchors `#scope`, `#what-clients-do`, `#what-changes-on-a-gateway`, `#gateways-without-a-wss-certificate`, `#announced-addresses`, `#timeline`. The component `WsRemovalTimeline`, which Task 8 also renders, so the dates live in one file.

- [ ] **Step 1: Add the navigation link.** `_meta.js` in the `configuration` directory becomes:

```js
export default {
  "proxy-configuration": "WSS & Reverse Proxy",
  "ws-removal": "ws:// Retirement"
}
```

- [ ] **Step 2: Write `ws-removal-timeline.mdx`.** No import. One table and one sentence. Write the placeholders in backticks: a bare `<...>` token is a JSX tag in MDX and breaks the build.

| Step | Release | Date | What changes |
|---|---|---|---|
| 1 | `<WS_WARNING_RELEASE>` | `<WS_WARNING_DATE>` | Clients warn when they use `ws://`, and prefer gateways that announce WSS |
| 2 | `<WS_CLIENT_REMOVAL_RELEASE>` | `<WS_CLIENT_REMOVAL_DATE>` | Clients no longer use `ws://`, and a gateway without a WSS port cannot be an entry gateway |
| 3 | `<WS_GATEWAY_DEFAULT_RELEASE>` | `<WS_GATEWAY_DEFAULT_DATE>` | Ansible and the setup scripts bind port `9000` to localhost by default |

Sentence under the table: steps 2 and 3 start when 80% or more of entry gateways pass the IP address certificate check of the network monitor on every announced IP address, for 4 weeks in a row.

- [ ] **Step 3: Write `ws-removal.mdx`.** Frontmatter and imports:

```mdx
---
title: "Retirement of plain WebSocket (ws://) on Nym gateways"
description: "What Nym clients and gateways do in each step of the ws:// retirement, what a gateway without a WSS certificate experiences, and the timeline."
schemaType: "TechArticle"
section: "Operators"
diataxis: explanation
---

import { Callout } from 'nextra/components';
import WsRemovalTimeline from 'components/operators/snippets/ws-removal-timeline.mdx';

# Retirement of Plain WebSocket (`ws://`)
```

This is an explanation page: no `<Steps>`, no procedure. Each procedure is a link to the changelog guide. Sections, with the statements each one makes:

  - `## Scope [#scope]`. The change is about the transport encryption of the connection between a client and its entry gateway. Mixnet packets keep their own encryption, with or without TLS on that connection. The change stops a party on the network path from reading or changing the WebSocket session.
  - `## What clients do [#what-clients-do]`. First the state before step 1: a client tries the entries of its list in order: `wss://` on an announced IP address, then `wss://` on the hostname, then the same entries over `ws://`. A client setting selects IPv4, IPv4 and IPv6, or IPv6 addresses. Any error moves it to the next entry, so a party that blocks or tampers with `wss://` can push it to `ws://` until step 2. Then one subsection for each step of the timeline. Step 1: the client logs a deprecation warning each time it uses `ws://`. Gateway selection returns only gateways that announce WSS when at least one exists. A gateway that the user names is used as named. Step 2: the list has no `ws://` entries. A failure on `wss://<IP>` still moves to `wss://<HOSTNAME>`, which is not a downgrade. A gateway without a WSS port is refused with an error that tells the user to choose a gateway that announces `wss://`.
  - `## What changes on a gateway [#what-changes-on-a-gateway]`. `ws_localhost_only` defaults to `true` in Ansible, and the setup scripts do the same when a certificate exists. `nym-node` listens for clients on `127.0.0.1:9000`. Port `9000` is no longer public, and the tooling removes its firewall rule. nginx listens on `9001` and forwards to `127.0.0.1:9000`, so `wss://` works as before. `ws_localhost_only: false` or `--public-ws` keeps the public listener. Link `/operators/changelog#ws-removal-guide` for the steps.
  - `## Gateways without a WSS certificate [#gateways-without-a-wss-certificate]`. The tooling leaves the listener public and its firewall rule open, and prints a message. From step 2, a gateway without a WSS port cannot be an entry gateway, so it receives no client connections from current clients. Every gateway can get an IP address certificate (link the phase 2 guide).
  - `## Announced addresses [#announced-addresses]`. Every announced address must be covered by the certificate. A gateway announces its addresses and has no certificate, or has a certificate for all of them; a certificate for only some of them is the operator's error, and the network monitor penalises it. If one is not covered, the Ansible play and `setup-nginx-proxy-wss.sh` fail and name the address, and `nym-node-cli.py install` exits with the same message. The two ways out: cover the address, or stop announcing it. Give the usual case: an IPv4-only certificate and an announced IPv6 address.
  - `## Timeline [#timeline]`. `<WsRemovalTimeline />`, then one sentence: Nym announces each date in the changelog (link `/operators/changelog`).

- [ ] **Step 4: Check the page against the design.** Read the design's flowchart next to the "What clients do" section. Each edge of the flowchart has a sentence, and no sentence says more than the design.

- [ ] **Step 5: Run Task 10, then commit**

```bash
git add documentation/docs/content/operators/nodes/nym-node/configuration/ws-removal.mdx documentation/docs/content/operators/nodes/nym-node/configuration/_meta.js documentation/docs/components/operators/snippets/ws-removal-timeline.mdx
git commit -m "Operator docs: explain the ws:// retirement"
```

### Task 8: Advance notice in the changelog

Publish this before the switch: after the dates are supplied and before the Task 4, step 6 release.

**Files:**
- Create: `documentation/docs/components/operators/snippets/ws-removal-advance-notice.mdx`
- Modify: `documentation/docs/content/operators/changelog.mdx` (one import, one section)

**Interfaces:**
- Consumes: Task 7 (`WsRemovalTimeline` and the explanation page).
- Produces: the anchor `#ws-removal-advance-notice` on `/operators/changelog`.

- [ ] **Step 1: Write `ws-removal-advance-notice.mdx`.** Imports:

```js
import { Callout } from 'nextra/components';
import WsRemovalTimeline from 'components/operators/snippets/ws-removal-timeline.mdx';
```

Content, in this order:
  - A `<Callout type="warning">` with three sentences. Nym clients stop using `ws://` on `<WS_CLIENT_REMOVAL_DATE>`. From that date, a gateway without a WSS port cannot be an entry gateway. On `<WS_GATEWAY_DEFAULT_DATE>`, Ansible and the setup scripts bind port `9000` to localhost by default.
  - The line `**What to do before the date**` and a list: get a WSS certificate, with a hostname (link `/operators/nodes/nym-node/configuration/proxy-configuration`) or for the IP address (link the phase 2 guide); make sure the certificate covers every announced address; optional, bind `ws://` to localhost now (link `/operators/changelog#wss-only-gateways-and-the-config-score`, the phase 4 guide; confirm the anchor in the built page).
  - `<WsRemovalTimeline />`.
  - One closing sentence with a link to `/operators/nodes/nym-node/configuration/ws-removal`.

- [ ] **Step 2: Add the import.** In `changelog.mdx`, after the last `import ... from 'components/operators/snippets/...'` line and before the `mdx-client-snippets` import:

```js
import WsRemovalAdvanceNotice from 'components/operators/snippets/ws-removal-advance-notice.mdx';
```

- [ ] **Step 3: Add the section.** Newest first: after `<VarInfo />` and before the first `## ` heading of the file on the day of publication.

```mdx
## Advance Notice: Plain WebSocket (`ws://`) Retirement [#ws-removal-advance-notice]

<WsRemovalAdvanceNotice />
```

- [ ] **Step 4: Run Task 10, then commit**

```bash
git add documentation/docs/content/operators/changelog.mdx documentation/docs/components/operators/snippets/ws-removal-advance-notice.mdx
git commit -m "Operator docs: advance notice of the ws:// retirement"
```

### Task 9: Port documentation shows `9000` as localhost-only

Publish with the Task 5 release.

**Files:**
- Modify: `documentation/docs/components/operators/snippets/ports-nym-node.mdx:10`
- Modify: `documentation/docs/components/operators/snippets/ntm-explanation.mdx:5`
- Modify: `documentation/docs/components/operators/snippets/ntm-accordion-explanation.mdx:9`
- Modify: `documentation/docs/components/operators/snippets/node-perf-wg.mdx:102`, `:133`, `:138`, `:199`
- Modify: `documentation/docs/content/operators/nodes/preliminary-steps/vps-setup/index.mdx:195`, `:204`
- Modify: `documentation/docs/content/operators/nodes/maintenance/index.mdx:532`
- Modify: `documentation/docs/content/operators/nodes/nym-node/bonding.mdx:79`
- Modify: `documentation/docs/content/operators/troubleshooting/nodes.mdx:479-482`
- Modify: `documentation/docs/.nym-codex/snippets/operators/nodes/nym-node/configuration/proxy-configuration/create-the-nginx-wss-configuration-file.mdx:49`
- Modify: `documentation/docs/content/operators/orchestration/ansible.mdx`
- No change: `documentation/docs/components/operators/snippets/tabs-ports-nym-node.mdx`. It renders `ports-nym-node.mdx` in its Mixnode tab and sends gateways to NTM, so it follows the two files above. Read the rendered tab in Step 3.

**Interfaces:**
- Consumes: Task 5 (NTM and UFW no longer open `tcp/9000`), Task 7 (the page to link).

- [ ] **Step 1: List every mention.** Line numbers move when earlier phases edit these files.

```bash
grep -rn "9000" documentation/docs/content/operators documentation/docs/components/operators documentation/docs/.nym-codex/snippets/operators | grep -v "content/operators/changelog.mdx" | grep -v "/archive/"
```

Expected today: 14 lines, in the files listed above and in `.nym-codex/snippets/operators/performance-and-testing/ns-api-deployment/functionality-without-gateway-probe.mdx:56`. That last line is sample API output with `"ws_port": 9000`: leave it. Old changelog entries stay as they are.

- [ ] **Step 2: Edit each file.**

| File | Change |
|---|---|
| `ports-nym-node.mdx:10` | Delete the line `ufw allow 9000/tcp`. No other line changes |
| `ntm-explanation.mdx:5`, `ntm-accordion-explanation.mdx:9` | Remove `9000` from the TCP port list |
| `vps-setup/index.mdx:195`, `maintenance/index.mdx:532` | Row becomes `` `9000` `` with use "Client traffic from nginx, on `127.0.0.1` only. Not public", and the `9001` row becomes "WSS, client traffic" |
| `vps-setup/index.mdx:204` | Read the heading above the table first. If the table lists public ports of a mode, delete the `9000` row. Otherwise give it the same text as `:195` |
| `bonding.mdx:79` | The value stays `9000`: the port number does not change, only the bind address. Add one sentence under the table that the port is not public and that clients connect to `9001`. Before you write it, check with `git grep -n clients_port common/ nym-api/ nym-node/` that no current code path dials the bonded port |
| `troubleshooting/nodes.mdx:479-482` | Replace the `ws://<PUBLIC_IP>:<PORT>` check with `wscat -c wss://<HOSTNAME>:9001`, and state that `ws://` on `9000` from outside is refused by design |
| `node-perf-wg.mdx:102`, `:133`, `:138`, `:199` | Name only the WSS port `9001` as the port that must be reachable. Confirm against phase 4, Task 9 that the probe field `can_connect` is measured over `wss://` before you change `:133` |
| `create-the-nginx-wss-configuration-file.mdx:49` | `proxy_pass http://127.0.0.1:9000;` if phase 4 has not changed it yet |
| `ansible.mdx` | In the variables text, `ws_localhost_only` defaults to `true`; `false` keeps the public listener. One sentence on the play failure for an uncovered announced address, with a link to `/operators/nodes/nym-node/configuration/ws-removal#announced-addresses` |

Under the gateway port table in `vps-setup/index.mdx`, add one sentence with a link to `/operators/nodes/nym-node/configuration/ws-removal`. One paragraph per line in every file.

- [ ] **Step 3: Check.** Run the Step 1 command again. Expected: no `ufw allow 9000` line, no NTM port list with `9000`, and each remaining line says localhost, shows `proxy_pass`, or is the sample output. In the built site (Task 10), open `/operators/nodes/preliminary-steps/vps-setup#configure-your-firewall` and read both tabs.

- [ ] **Step 4: Run Task 10, then commit**

```bash
git add documentation/docs/components/operators/snippets documentation/docs/content/operators documentation/docs/.nym-codex/snippets/operators
git commit -m "Operator docs: port 9000 is localhost-only on gateways"
```

### Task 10: Verify the docs site

Run this at the end of Tasks 6, 7, 8 and 9, before each commit. The commands are the ones CI runs in `.github/workflows/ci-docs-test.yml` and `.github/workflows/ci-docs.yml`.

**Files:** none.

- [ ] **Step 1: Record the baseline,** once, on the commit before Task 7:

```bash
cd documentation/docs && pnpm install && pnpm lint:runbooks; echo "exit=$?"
```

Keep the count of faults for each rule that the command prints.

- [ ] **Step 2: Lint and test.**

```bash
cd documentation/docs && pnpm lint:runbooks && pnpm test
```

Expected: `pnpm lint:runbooks` exits as in the baseline, with no fault in a file this plan creates or changes and no higher count for any rule. `pnpm test` (vitest) reports no failed test.

- [ ] **Step 3: Build.**

```bash
cd documentation/docs && pnpm build
```

Expected: exit code 0 and no MDX compile error. The route list that `next build` prints contains `/operators/nodes/nym-node/configuration/ws-removal`. An error such as `Expected a closing tag` or `Could not parse expression` in a `ws-removal-*.mdx` file means a placeholder stands outside backticks.

- [ ] **Step 4: Look at the pages.** `pnpm start`, then open `/operators/changelog` and `/operators/nodes/nym-node/configuration/ws-removal`. Expected: the newest section is first; the guide has two tabs, and each ends with "Validate"; the sidebar shows "ws:// Retirement" under Configuration; the timeline table renders in the page and in the advance notice; each link in the new sections opens its target and anchor.

- [ ] **Step 5: Placeholder gate.** Before a merge that publishes:

```bash
grep -rnE "<WS_[A-Z_]+>|SUPPLIED DURING BUILDING" documentation/docs/content/operators documentation/docs/components/operators/snippets
```

Expected: no output. Any match blocks the merge. Ask for the value; do not write one.

## Acceptance map

The design gives phase 5 no acceptance list. These checks stand in for one.

| Design statement | Covered by |
|---|---|
| Two states: any error moves to the next entry during the transition; no `ws://` entry after phase 5 | Phase 2, Task 10 tests; Task 4 tests |
| Deprecation warning on `ws://` | Task 2 tests |
| Selection prefers gateways that announce WSS | Task 3 tests |
| Clients stop using `ws://`, and a gateway without a WSS port cannot be an entry gateway | Task 4 tests and step 6 |
| Phase 5 starts at 80% coverage for 4 weeks | Task 4, step 1; the coverage share of phase 4 |
| NymVPN requires a minimum network version | Not in this plan: nym-vpn-client repository |
| The ansible setting binds `ws://` to localhost by default; nginx still reaches nym-node | Task 5, step 4 |
| An announced address outside the certificate fails the play | Task 5, step 4; explained to operators in Task 7 and in Task 6, steps 4 and 5 |
| Operator docs (the design's phase 5 scope) | Tasks 6 to 9, verified by Task 10 |
| The dates are announced in the changelog | Placeholder table in Global Constraints; Task 10, step 5 |
