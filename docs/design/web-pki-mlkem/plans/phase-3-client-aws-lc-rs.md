# Phase 3: Nym Clients on aws-lc-rs with ML-KEM and P-384 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Native Nym clients offer exactly `X25519MLKEM768` and `secp384r1` on gateway WSS and on REST calls through `nym-http-api-client`, and no Nym code installs `ring` as the rustls process default.

**Architecture:** `nym-http-api-client` builds one Nym `CryptoProvider`: the aws-lc-rs default provider with `kx_groups` replaced. `rustls_client_config()` uses it for tungstenite, and the reqwest builder receives the same configuration through `tls_backend_preconfigured`. The process-wide default stays the unrestricted aws-lc-rs provider for other rustls users. The `tls-ring` feature is removed from every manifest.

**Tech Stack:** Rust, rustls 0.23.46, aws-lc-rs 1.19, reqwest 0.13.4, tokio-tungstenite 0.30, hickory-resolver 0.26.

**Spec:** `docs/design/web-pki-mlkem/2026-12-07-gateway-pq-tls-design.md`, sections "Client TLS dependencies" and "Phase 3". Shared names: `docs/design/web-pki-mlkem/plans/README.md`.

## Global Constraints

- Client key-exchange group order: `X25519MLKEM768`, then `SECP384R1`. No other group.
- The process-wide default provider is `rustls::crypto::aws_lc_rs::default_provider()`, unchanged.
- `tendermint-rpc` 0.40.4 keeps rustls 0.21 and 0.22 on `ring`. It is out of scope. `ring` may stay in `Cargo.lock`.
- wasm builds use the browser's TLS and must still compile. rustls stays under `cfg(not(target_arch = "wasm32"))`.
- A host that supports neither group fails the handshake. Check every host before the release (Task 3).
- Every Rust task ends with `cargo fmt`, `cargo clippy --all-targets` on the touched crates, the tests, then a commit. Plain commit messages, no trailers, never push.

## Review Focus

1. A caller that passes its own `reqwest::ClientBuilder` through `ClientBuilder::with_reqwest_builder` (`common/http-api-client/src/lib.rs:812`), or a `client_defaults!` record, with TLS options such as `danger_accept_invalid_certs` or `add_root_certificate`. `tls_backend_preconfigured` replaces reqwest's TLS setup, so those options stop working. Test in Task 2 (`custom_builder_still_gets_the_nym_groups`) and the audit in Task 2, step 1.
2. HTTP/2. A preconfigured rustls config carries its own ALPN list; reqwest does not add one. Without `h2` in it, every REST call drops to HTTP/1.1. Test in Task 1 (`http_config_offers_h2_and_http11`).
3. WebSocket over a config that offers `h2`. A server that picks `h2` breaks the WebSocket upgrade. Test in Task 1 (`wss_config_has_no_alpn`).
4. A process where another crate installed `ring` as the default before Nym code ran (an embedding application). The Nym provider must not read the process default. Test in Task 1 (`nym_provider_ignores_the_process_default`).
5. A nym-api or node host that supports neither `X25519MLKEM768` nor `secp384r1`. Expected: found before release, not by users. Task 3.

## File Structure

- `common/http-api-client/src/tls.rs`: the provider and the two configurations. Tests in the same file.
- `common/http-api-client/src/lib.rs:864-868` and `common/http-api-client/src/registry.rs:22-25`: the reqwest change point.
- `common/http-api-client/tests/client_hello.rs` (new): a test server that records the groups in a ClientHello.
- `common/http-api-client/Cargo.toml` and every manifest that names `tls-ring` (table in Task 4).
- `smoldvpn/src/bridge.rs:138,213`, `smoldvpn/examples/common/mod.rs:42`, `smoldvpn/examples/quic-probe.rs:101`, `nym-gateway-probe/src/common/bridge.rs:344`, `smolmix/core/examples/{tcp,tcp_download,websocket}.rs`: the `ring` installers.
- `.github/workflows/ci-nym-sdk-features.yml:61`, `:107-118`.
- `documentation/docs/content/operators/nodes/nym-node/configuration/client-tls-key-exchange.mdx` (new) and `_meta.js` beside it: the operator explanation page (Task 7).
- `documentation/docs/components/operators/snippets/client-tls-changes.mdx` (new) and `documentation/docs/content/operators/changelog.mdx`: the operator changelog entry (Task 8).
- `documentation/docs/.nym-codex/snippets/developers/rust/importing/tls-provider.mdx` (new) and `documentation/docs/content/developers/rust/importing.mdx`: the Rust SDK note (Task 9).

---

### Task 1: The Nym `CryptoProvider` and the two client configurations

**Files:**
- Modify: `common/http-api-client/src/tls.rs` (whole file, 61 lines)
- Modify: `common/http-api-client/Cargo.toml:16-22`, `:57-58`

**Interfaces:**
- Produces, in `nym_http_api_client::tls`:
  - `pub fn nym_crypto_provider() -> Arc<CryptoProvider>`
  - `pub fn rustls_client_config() -> Arc<ClientConfig>` (existing name)
  - `pub fn rustls_http_client_config() -> ClientConfig`
  - `pub fn install_default_crypto_provider()` (existing name)
  - `pub fn crypto_provider() -> Arc<CryptoProvider>` (existing name, still the process default)

- [ ] **Step 1: Write the failing tests** in `tls.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use rustls::NamedGroup;

    fn names(provider: &CryptoProvider) -> Vec<NamedGroup> {
        provider.kx_groups.iter().map(|g| g.name()).collect()
    }

    #[test]
    fn nym_provider_offers_mlkem_then_p384_only() {
        assert_eq!(
            names(&nym_crypto_provider()),
            vec![NamedGroup::X25519MLKEM768, NamedGroup::secp384r1]
        );
    }

    #[test]
    fn nym_provider_ignores_the_process_default() {
        // may lose the race to another test; either way the Nym provider must not change
        let _ = rustls::crypto::ring::default_provider().install_default();
        assert_eq!(names(&nym_crypto_provider()).len(), 2);
    }

    #[test]
    fn installed_default_keeps_the_wide_group_list() {
        install_default_crypto_provider();
        assert!(names(&crypto_provider()).contains(&NamedGroup::X25519));
    }

    #[test]
    fn wss_config_has_no_alpn() {
        assert!(rustls_client_config().alpn_protocols.is_empty());
    }

    #[test]
    fn http_config_offers_h2_and_http11() {
        assert_eq!(
            rustls_http_client_config().alpn_protocols,
            vec![b"h2".to_vec(), b"http/1.1".to_vec()]
        );
    }

    #[test]
    fn both_configs_use_the_nym_provider() {
        for config in [(*rustls_client_config()).clone(), rustls_http_client_config()] {
            assert_eq!(names(config.crypto_provider()).len(), 2);
        }
    }
}
```

`nym_provider_ignores_the_process_default` needs `rustls` with the `ring` feature as a dev-dependency of this crate only: add `rustls = { workspace = true, features = ["ring"] }` under `[dev-dependencies]`.

- [ ] **Step 2: Run them**

Run: `cargo test -p nym-http-api-client --no-default-features --features tunneling,tls-aws-lc-rs tls::tests`
Expected: FAIL, `nym_crypto_provider` not found.

- [ ] **Step 3: Implement.** `nym_crypto_provider()` returns a `LazyLock<Arc<CryptoProvider>>` built as `CryptoProvider { kx_groups: vec![aws_lc_rs::kx_group::X25519MLKEM768, aws_lc_rs::kx_group::SECP384R1], ..aws_lc_rs::default_provider() }`. `CLIENT_CONFIG` uses `ClientConfig::builder_with_provider(nym_crypto_provider())`. `rustls_http_client_config()` clones it and sets `alpn_protocols` to `h2`, `http/1.1`. `selected_provider()` and its two `cfg` variants become one unconditional call to `aws_lc_rs::default_provider()`, and the `compile_error!` goes. Update the module doc comment to describe the two providers.

- [ ] **Step 4: Change the manifest.** In `common/http-api-client/Cargo.toml`: delete the `tls-ring` feature; `default = ["tunneling"]`; `tls-aws-lc-rs = []` stays as a feature with no effect, with a comment that it exists so downstream manifests that name it still resolve; the non-wasm `rustls` dependency gets features `["std", "tls12", "aws-lc-rs"]` and `hickory-resolver` gets `["webpki-roots", "tls-aws-lc-rs", "https-aws-lc-rs"]`. The workspace does not build until Task 4 removes the other `tls-ring` references, so build this crate alone in the next step.

- [ ] **Step 5: Run the tests**

Run: `cargo test -p nym-http-api-client tls::tests`
Expected: 6 passed.

- [ ] **Step 6: fmt, clippy, commit** (together with Task 4 if the executor wants every commit to build the whole workspace; otherwise now)

```bash
cargo fmt -p nym-http-api-client
cargo clippy -p nym-http-api-client --all-targets -- -D warnings
git add common/http-api-client
git commit -m "http-api-client: Nym crypto provider with X25519MLKEM768 then P-384 on aws-lc-rs"
```

### Task 2: reqwest and tungstenite both send the Nym group list

**Files:**
- Create: `common/http-api-client/tests/client_hello.rs`
- Modify: `common/http-api-client/src/lib.rs:864-868`, `common/http-api-client/src/registry.rs:22-25`
- Test: `common/client-libs/gateway-client/src/client/tests.rs`

**Interfaces:**
- Consumes: `rustls_http_client_config()`, `rustls_client_config()` (Task 1).
- Produces: test helper `async fn offered_groups(listener: tokio::net::TcpListener) -> Vec<rustls::NamedGroup>` in `client_hello.rs`. It accepts one TCP connection, feeds the bytes to `rustls::server::Acceptor` until `accept()` returns `Some`, and returns `client_hello().named_groups()`. It never completes the handshake, so it needs no certificate.

- [ ] **Step 1: Verify how reqwest 0.13.4 treats a preconfigured rustls config, and audit callers.**

Run: `grep -n "BuiltRustls" -A14 ~/.cargo/registry/src/*/reqwest-0.13.4/src/async_impl/client.rs | head -40`
Expected: the `TlsBackend::BuiltRustls(conn)` arm uses `conn` as given and sets `alpn_protocols` only on the `h3` copy. That confirms the config must carry `h2` and `http/1.1` itself (Task 1).

Run: `git grep -n "client_defaults!\|client_cfg!\|with_reqwest_builder" -- '*.rs' | grep -v '^common/http-api-client'`
Expected: a list of call sites. Read each one. If any sets `danger_accept_invalid_certs`, `add_root_certificate`, `tls_sni`, `min_tls_version` or `identity`, stop and report it: that option stops working after step 4. Callers outside this repository are covered by the documentation of step 4, not by this audit. (`common/http-api-client-macro/tests/macro_tests.rs:28` is a compile-only test and does not count.)

- [ ] **Step 2: Write the failing tests** in `common/http-api-client/tests/client_hello.rs`:

```rust
const NYM_GROUPS: [NamedGroup; 2] = [NamedGroup::X25519MLKEM768, NamedGroup::secp384r1];

#[tokio::test]
async fn rest_client_offers_exactly_the_nym_groups() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("https://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let server = tokio::spawn(offered_groups(listener));
    let client = nym_http_api_client::ClientBuilder::new(url).unwrap().build().unwrap();
    let _ = client.get_json::<_, serde_json::Value, _, _>(&["x"], &[("a", "b")]).await; // fails: no handshake
    assert_eq!(server.await.unwrap(), NYM_GROUPS);
}

#[tokio::test]
async fn custom_builder_still_gets_the_nym_groups() {
    // same as above, built with `.with_reqwest_builder(reqwest::ClientBuilder::new())`
}
```

`get_json` is the trait method at `common/http-api-client/src/lib.rs:1813`, with the four generic parameters `<P, T, K, V>`; import its trait. The URL host is an IP address, so the client makes no DNS lookup.

In `common/client-libs/gateway-client/src/client/tests.rs`, `wss_connection_offers_exactly_the_nym_groups`: the same listener helper (copy the 20-line function; the two crates share no test utilities), a `GatewayClient` from `authenticated_client` with `primary` set to `wss://127.0.0.1:<port>`, call `establish_connection()`, ignore its error, assert the recorded groups equal `[X25519MLKEM768, secp384r1]`.

- [ ] **Step 3: Run them**

Run: `cargo test -p nym-http-api-client --test client_hello && cargo test -p nym-gateway-client wss_connection_offers`
Expected: the two REST tests FAIL (the list is the full aws-lc-rs default list, which includes `X25519`). The WSS test passes already after Task 1.

- [ ] **Step 4: Implement.** At `lib.rs:864`, after `tls::install_default_crypto_provider()`, call `builder.tls_backend_preconfigured(tls::rustls_http_client_config())` before `.build()`. Keep the install call: hickory and other rustls users in the process still read the default. Update the two comments (`lib.rs:864`, `registry.rs:23`) that say reqwest builds its config from the process default. Extend the doc comment of `with_reqwest_builder` (`lib.rs:810-812`): the client replaces the TLS setup of the given builder with the Nym TLS configuration, so TLS options set on that builder have no effect. Name them: root certificates (`add_root_certificate`, `tls_built_in_root_certs`), `danger_accept_invalid_certs`, `danger_accept_invalid_hostnames`, a client identity (`identity`), the minimum and maximum TLS version (`min_tls_version`, `max_tls_version`) and SNI (`tls_sni`). Other builder options (timeouts, proxies, headers, redirects) keep their effect. `with_reqwest_builder` is public in a published crate (`common/http-api-client/Cargo.toml` has `publish = true`), so the audit of step 1 sees only this repository; the doc comment, the changelog entry (Task 8) and the SDK note (Task 9) tell callers outside it. The options are not kept (decided 2026-12-08), so there is no test with a custom root certificate.

- [ ] **Step 5: Run the tests.** Same command. Expected: PASS.

- [ ] **Step 6: Full crate tests, fmt, clippy, commit**

```bash
cargo fmt -p nym-http-api-client -p nym-gateway-client
cargo clippy -p nym-http-api-client -p nym-gateway-client --all-targets -- -D warnings
cargo test -p nym-http-api-client -p nym-gateway-client
git add common/http-api-client common/client-libs/gateway-client
git commit -m "http-api-client: pass the Nym TLS configuration to reqwest"
```

### Task 3: Check every host the client reaches for `secp384r1` or `X25519MLKEM768`

**Files:**
- Create: `scripts/check-tls-groups.sh`

**Interfaces:**
- Produces: `scripts/check-tls-groups.sh HOST:PORT...`, exit code 0 when every host accepts a ClientHello that offers only the Nym groups.

- [ ] **Step 1: Write the script.** For each argument run `openssl s_client -connect HOST:PORT -servername HOST -tls1_3 -groups X25519MLKEM768:secp384r1 </dev/null 2>&1` (needs a local OpenSSL 3.5 or later) and print `HOST:PORT <group>` from the `Negotiated TLS1.3 group:` line. A failed handshake prints `<NULL>` as the group: treat it as a failed attempt. When the TLS 1.3 attempt fails, run `openssl s_client -connect HOST:PORT -servername HOST -tls1_2 -groups secp384r1 -cipher 'ECDHE+AESGCM:ECDHE+CHACHA20' </dev/null 2>&1` and print `HOST:PORT TLS1.2 secp384r1` when it connects. The cipher string offers the six TLS 1.2 suites of the rustls aws-lc-rs provider, which are all ECDHE with AES-GCM or ChaCha20-Poly1305. rustls has no static RSA key exchange and no CBC suites, so without it a server that has static RSA, or only CBC suites, completes the handshake and the script reports a host that the client cannot reach (changed on 2026-12-10, and on 2026-12-14 from `-cipher ECDHE`, which also selects CBC suites). The client keeps TLS 1.2 (`common/http-api-client/src/tls.rs:24-25` uses `with_safe_default_protocol_versions()`, and Task 1 keeps the `tls12` feature), so such a host is compatible. Print `HOST:PORT FAIL` only when both attempts fail. For an IPv6 host the argument is `[ADDR]:PORT`: pass it to `-connect` as given and leave out `-servername`, because an IP address takes no SNI. When no TCP connection is made (the connection is refused, or there is no answer in 10 seconds), print `HOST:PORT NO_ANSWER`, not `FAIL`, and count the host as failed. Exit 1 if any host failed.

- [ ] **Step 2: Build the host list.**

Run: `git grep -hoE "https://[a-zA-Z0-9._-]+(:[0-9]+)?" -- envs/ common/network-defaults/ common/http-api-client/ | sed -E 's#^https://##; /:[0-9]+$/!s/$/:443/' | grep -v '\.invalid:' | sort -u > hosts.txt`
Expected: `hosts.txt` holds one `HOST:PORT` line for each nym-api, validator and third-party `https://` URL in those directories, in the input format of the script. A URL with an explicit port keeps it (for example `mainnet-stats.nymte.ch:8090` from `envs/mainnet.env:27`), and a URL without one gets `:443`. `grep -v` removes the test fixtures under the reserved `.invalid` domain (`https://fake-domain.invalid` and the fronts of `common/http-api-client/src/fronted.rs:375-378`), which no client reaches. The domain fronting hosts (`front_hosts` in `common/network-defaults/src/mainnet.rs` and the `envs/*.env` files) are bare names, so the command does not collect them, and the check leaves them out on purpose: Nym and its operators do not run those domains (decided 2026-12-14).

Then add the gateways. Clients connect to the announced WSS port, and a gateway can announce a WSS port without a hostname, so take every gateway from the nym-api node list (`/v2/unstable/nym-nodes/skimmed/entry-gateways`, or the Nym docs MCP tool `list_gateways`, see `AGENTS.md`) that announces a WSS port, and append to `hosts.txt`: `<first announced IPv4 address>:<wss_port>` and `[<first announced IPv6 address>]:<wss_port>`, for each family the gateway announces, and `<hostname>:<wss_port>` when the gateway has a hostname. A client takes the first announced address of each family, not the first announced address (`entry_listeners` in `common/client-core/src/init/types.rs` on `feature/nginx-mlkem-phase-2-rust`), so a gateway that announces IPv6 first is checked on both families (changed on 2026-12-10). Run `sort -u` on the file again. Write the node HTTPS sites to a second file, `node-https.txt`, with one `<host>:8443` line for each node. During the migration a node serves its HTTPS site on 8443 or, when it has not moved yet, on 443, so the two ports are alternatives (changed on 2026-12-14: the first version required both). Do not use a sample: the check covers every gateway that announces a WSS port.

- [ ] **Step 3: Run it**

Run: `scripts/check-tls-groups.sh $(cat hosts.txt)`, then `scripts/check-tls-groups.sh $(cat node-https.txt)`, then the script again on `<host>:443` only for each host with a `NO_ANSWER` line on 8443. A host with a `FAIL` line on 8443 fails: port 443 can be the bridge on a node that has moved.
Expected: no `FAIL` and no `NO_ANSWER` line in the first run, and each node passes on 8443, or has `NO_ANSWER` on 8443 and passes on 443. For each `FAIL`: if Nym runs the host, fix its TLS configuration before release; if a third party runs it, stop and report the host. The design has no fallback group for such a host.

- [ ] **Step 4: Commit**

```bash
git add scripts/check-tls-groups.sh
git commit -m "Script to check that hosts accept the Nym TLS key-exchange groups"
```

### Task 4: Remove `tls-ring` from every manifest and the `ring` installers from the code

**Files:**
- Modify: the manifests in the table
- Modify: the installer sites listed in "File Structure"
- Modify: `.github/workflows/ci-nym-sdk-features.yml:61`, `:107-118`
- Modify: `Cargo.toml:500-502` (comment)

| Change | Manifests |
|---|---|
| Delete the `tls-ring = [...]` feature line and remove `"tls-ring"` from `default` | `common/client-core/Cargo.toml:147,158`; `common/client-libs/gateway-client/Cargo.toml:96,98`; `common/client-libs/validator-client/Cargo.toml:102,104`; `common/commands/Cargo.toml:75,77`; `common/credential-proxy/Cargo.toml:61,63`; `common/credentials/Cargo.toml:50,52`; `common/ecash-signer-check/Cargo.toml:30,32`; `common/nym-contract-anchor/Cargo.toml:47,49`; `common/socks5-client-core/Cargo.toml:46,48`; `common/upgrade-mode-check/Cargo.toml:35,37`; `common/verloc/Cargo.toml:33,35`; `common/wireguard-private-metadata/client/Cargo.toml:21,23`; `common/wireguard-private-metadata/tests/Cargo.toml:49,51`; `nym-credential-proxy/nym-credential-proxy-requests/Cargo.toml:43,45`; `nym-geolocator/nym-geolocator-requests/Cargo.toml:29,31`; `nym-node/nym-node-requests/Cargo.toml:61,63`; `sdk/rust/nym-sdk-session/Cargo.toml:65,67`; `sdk/rust/nym-sdk/Cargo.toml:237,252`; `smoldvpn/Cargo.toml:120,122` |
| Remove `"tls-ring"` from a dependency's `features` | `clients/native/Cargo.toml:57`; `clients/socks5/Cargo.toml:37`; `common/zulip-client/Cargo.toml:22`; `nym-api/Cargo.toml:99`; `nym-credential-proxy/nym-credential-proxy/Cargo.toml:50`; `nym-data-observatory/Cargo.toml:26`; `nym-geolocator/Cargo.toml:39`; `nym-network-monitor-v3/nym-network-monitor-orchestrator-requests/Cargo.toml:25`; `nym-network-monitor-v3/nym-network-monitor-orchestrator/Cargo.toml:38`; `nym-network-monitor/Cargo.toml:43`; `nym-node-status-api/nym-node-status-api/Cargo.toml:41`; `nym-node/Cargo.toml:100`; `nym-statistics-api/Cargo.toml:50`; `nym-validator-rewarder/Cargo.toml:44`; `nyx-chain-watcher/Cargo.toml:26`; `tools/internal/contract-state-importer/importer-cli/Cargo.toml:24`; `tools/internal/localnet-orchestrator/Cargo.toml:45`; `tools/internal/nyx-checkpoint-updater/Cargo.toml:23`; `tools/internal/validator-status-check/Cargo.toml:28` |
| `rustls` feature `ring` becomes `aws-lc-rs` | `smoldvpn/Cargo.toml:68`; `nym-gateway-probe/Cargo.toml:26`; `smolmix/core/Cargo.toml:28` |
| Leave | `sdk/rust/nym-swizzle-zcash/Cargo.toml:43` (`tls-ring` there is a `tonic` feature for a Zcash endpoint, not gateway traffic) |

In `sdk/rust/nym-sdk/Cargo.toml`, `tls-aws-lc-rs` stays as a feature that forwards to `nym-http-api-client/tls-aws-lc-rs`, so nym-vpn-client manifests that name it still resolve. Rewrite the comment at `:248-251`.

**Interfaces:**
- Consumes: `nym_http_api_client::tls::install_default_crypto_provider()` (Task 1).

- [ ] **Step 1: Write the failing check.** No unit test fits a manifest change; the check is two commands:

Run: `git grep -n "tls-ring" -- '*.toml' '*.yml' | grep -v nym-swizzle-zcash; git grep -n "crypto::ring" -- '*.rs' | grep -v 'common/http-api-client/src/tls.rs'`
Expected now: about 70 lines. Expected after this task: no output.

- [ ] **Step 2: Edit the manifests** as the table says. Delete the "declared directly so default features (tls-ring) stay off" comments where the reason has gone (`common/credential-proxy/Cargo.toml:42`, `smoldvpn/Cargo.toml:46`), keeping the dependency lines.

- [ ] **Step 3: Replace the installers.** At each site listed in "File Structure", `rustls::crypto::ring::default_provider().install_default()` becomes `rustls::crypto::aws_lc_rs::default_provider().install_default()` (the `let _ =` or `Once` wrapper stays). Update the comments that say "install ring". nym-bridges builds its rustls config from the process default, so it follows.

- [ ] **Step 4: Update CI.** `ci-nym-sdk-features.yml:61`: remove `--at-least-one-of tls-ring,tls-aws-lc-rs`. `:107-118`: the assertion "ring is absent from a `tls-aws-lc-rs` nym-sdk without `credentials`" becomes "ring is absent from a nym-sdk without `credentials`"; drop `tls-aws-lc-rs` from the `features=` list and reword the messages.

- [ ] **Step 5: Run the checks**

Run: the two `git grep` commands of step 1.
Expected: no output.

Run: `cargo check --workspace --all-targets && cargo tree -p nym-client -e normal -i ring`
Expected: the check passes. The tree shows `ring` only under `rustls v0.21`, `rustls v0.22`, `rustls-webpki v0.101/v0.102` and `defguard_boringtun`, never under `rustls v0.23`.

Run: `cargo check -p nym-client-wasm --target wasm32-unknown-unknown`
Expected: passes.

- [ ] **Step 6: Tests for the touched crates with installers**

Run: `cargo test -p nym-smoldvpn -p nym-gateway-probe -p nym-smolmix -p nym-node -p nym-api --no-run && cargo test -p nym-smoldvpn bridge`
Expected: everything compiles; the smoldvpn bridge tests (which use `spawn_mock_bridge`, `smoldvpn/src/bridge.rs:205`) pass on aws-lc-rs.

- [ ] **Step 7: fmt, clippy, commit**

```bash
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
git add -A '*.toml' Cargo.lock .github/workflows/ci-nym-sdk-features.yml smoldvpn smolmix nym-gateway-probe
git commit -m "Remove the tls-ring feature and install aws-lc-rs as the rustls default everywhere"
```

### Task 5: Negotiation checks against real gateways

**Files:**
- None. This task produces evidence for the release notes.

**Interfaces:**
- Consumes: a phase 1 gateway on OpenSSL 3.5 (Debian 13 or Ubuntu 26.04) and a gateway on OpenSSL 3.0 (Ubuntu 24.04).

- [ ] **Step 1: ML-KEM.** On the OpenSSL 3.5 gateway run `tcpdump -i any -w /tmp/pq.pcap 'tcp port 9001 or tcp port 8443 or tcp port 443'` (the node HTTPS site is on `8443`; `443` covers a node that has not moved yet). Start `nym-client run` against it and let it fetch the gateway's REST API once. Then: `tshark -r /tmp/pq.pcap -Y 'tls.handshake.type == 1 || tls.handshake.type == 2' -T fields -e tcp.dstport -e tls.handshake.type -e tls.handshake.extensions_supported_group -e tls.handshake.extensions_key_share_selected_group`.
Expected: every ClientHello lists groups `0x11ec,0x0018` only (X25519MLKEM768, secp384r1). Every ServerHello selects `0x11ec`. No HelloRetryRequest.

- [ ] **Step 2: P-384.** Repeat on the OpenSSL 3.0 gateway.
Expected: a first ClientHello, a HelloRetryRequest that selects `0x0018`, a second ClientHello, and a ServerHello with `0x0018`.

- [ ] **Step 3: Old client.** Run a released `nym-client` (built with `ring`) against both gateways.
Expected: ServerHello selects `0x001d` (X25519) on both.

### Task 6: Build check on iOS, Android and Windows

**Files:**
- Modify: `.github/workflows/ci-nym-sdk-features.yml` (add one job), if the checks below pass locally.

- [ ] **Step 1: Android.** With the Android NDK, `cmake` and `bindgen-cli` installed: `cargo ndk -t arm64-v8a -t armeabi-v7a -t x86_64 check -p nym-sdk`.
Expected: passes. If aws-lc-sys reports missing bindings, set `AWS_LC_SYS_EXTERNAL_BINDGEN=1` and record that the mobile build needs it.

- [ ] **Step 2: iOS.** On macOS: `rustup target add aarch64-apple-ios aarch64-apple-ios-sim && cargo check -p nym-sdk --target aarch64-apple-ios && cargo check -p nym-sdk --target aarch64-apple-ios-sim`.
Expected: passes.

- [ ] **Step 3: Windows.** On a Windows runner with NASM and cmake on `PATH`: `cargo check -p nym-sdk -p nym-client --target x86_64-pc-windows-msvc`.
Expected: passes. Without NASM the aws-lc-sys build script fails with a message that names NASM; record that requirement in the build docs.

- [ ] **Step 4: Add a CI job** `mobile-and-windows-check` to `ci-nym-sdk-features.yml` that runs the three commands on `ubuntu-latest` (Android), `macos-latest` (iOS) and `windows-latest`, with the tool installs each needed in steps 1 to 3.

- [ ] **Step 5: Commit**

```bash
git add .github/workflows/ci-nym-sdk-features.yml
git commit -m "CI: check nym-sdk on Android, iOS and Windows with aws-lc-rs"
```

### Task 7: Operator explanation page for client TLS key exchange

**Files:**
- Create: `documentation/docs/content/operators/nodes/nym-node/configuration/client-tls-key-exchange.mdx`
- Modify: `documentation/docs/content/operators/nodes/nym-node/configuration/_meta.js` (one entry)

**Interfaces:**
- Consumes: the observed results of Task 5 (groups in each ClientHello and ServerHello, the HelloRetryRequest on OpenSSL 3.0, the old client result) and the host check of Task 3. Write only what those tasks showed. If a Task 5 result differs from the design table ("Client and gateway negotiation"), stop and report the difference. Do not publish the design's value.
- Produces: the route `/operators/nodes/nym-node/configuration/client-tls-key-exchange` with the anchors `#what-changes`, `#negotiation`, `#nym-node-and-nym-api`, `#why-upgrade-the-os`, `#scope`. Tasks 8 and 9 link to them.

The page is Diataxis "explanation": it has no steps, no `<Steps>` element and no commands the operator must run. Operators take no action in this phase. The frontmatter follows `documentation/docs/content/operators/nodes/nym-node/configuration/index.mdx:1-10`.

- [ ] **Step 1: Create the page with this frontmatter and title**

```mdx
---
title: "Client TLS Key Exchange on Gateways"
description: "Which TLS key exchange Nym clients negotiate with a gateway, by client version and by the gateway's OpenSSL version, and what changes in nym-node and nym-api."
schemaType: "TechArticle"
section: "Operators"
lastUpdated: "<the date on which the page is written, as YYYY-MM-DD>"
diataxis: explanation
---

import { Callout } from 'nextra/components';

# Client TLS Key Exchange on Gateways
```

- [ ] **Step 2: Write the lead paragraph and the Callout.** Lead: from a later client release that the changelog names, Nym clients, `nym-node` and `nym-api` use aws-lc-rs as their TLS library in place of `ring`, and clients offer two key-exchange groups to gateways: `X25519MLKEM768`, then `secp384r1`. Callout (default type): operators do not need to change anything for this release. No port, nginx setting, certificate or script changes.

- [ ] **Step 3: Write `## What changes [#what-changes]`.** State these facts, one short sentence each:

- Updated clients offer exactly `X25519MLKEM768` and `secp384r1` on gateway WSS (`9001`) and on HTTPS calls to the gateway API (`8443`). They no longer offer `X25519`.
- `X25519MLKEM768` is a hybrid group: X25519 together with ML-KEM-768. It protects recorded traffic against a later attacker with a quantum computer.
- nginx terminates TLS on the gateway and proxies to `nym-node` over localhost, so the gateway's OpenSSL version decides which group is negotiated. `nym-node` takes no part in that handshake.
- Clients released before this change keep working with no change on the gateway.

- [ ] **Step 4: Write `## What each client negotiates [#negotiation]`.** A table with the Task 5 results:

| Client | Gateway on OpenSSL below 3.5 (Ubuntu 22.04, 24.04, Debian 12) | Gateway on OpenSSL 3.5 or later (Ubuntu 26.04, Debian 13) |
|---|---|---|
| Released before this change | `X25519`, as before | `X25519`, as before |
| Updated client | `secp384r1`, after one HelloRetryRequest | `X25519MLKEM768` |

Below the table, explain the HelloRetryRequest in three sentences: the updated client sends an `X25519MLKEM768` key share first; a gateway on older OpenSSL does not support that group, asks the client to retry with `secp384r1`, and the client sends a second ClientHello; this adds one round trip to each new TLS connection, so the first connection to such a gateway is slightly slower, and traffic after the handshake is not affected. The OpenSSL 3.5 column applies to a gateway that has the phase 1 nginx settings. If the phase 1 guide ("Post-Quantum TLS Upgrade Guide") is already in `changelog.mdx`, link to its section and copy the anchor from the built page; if it is not there yet, name the requirement (OpenSSL 3.5 or later and the `ssl_ecdh_curve` setting from `setup-nginx-proxy-wss.sh` or the Ansible `nginx` role) without a link.

How an operator can see the negotiated group: describe only a method that Task 5 verified. The verified method is a packet capture read with `tshark` (Task 5, step 1); give that command as an optional check, in a `sh` code block. Do not document an nginx log variable such as `$ssl_curve` unless the builder first confirms on both Task 5 gateways what it prints for each group.

- [ ] **Step 5: Write `## nym-node and nym-api [#nym-node-and-nym-api]`.** Facts:

- `nym-node` and `nym-api` no longer build with `ring` for TLS. Their outgoing HTTPS calls through `nym-http-api-client` use aws-lc-rs and offer `X25519MLKEM768`, then `secp384r1`.
- Operators get this through the normal binary upgrade. There is no new flag and no config field.
- One case can break: a server whose outgoing HTTPS passes through a TLS-inspecting proxy that supports neither group. On such a server `nym-node` can no longer reach `nym-api`. Put this in a `<Callout type="warning">`.
- The validator RPC client (`tendermint-rpc`) is unchanged and still uses `ring`.

- [ ] **Step 6: Write `## Why upgrade the gateway OS [#why-upgrade-the-os]`.** Facts: ML-KEM on the gateway needs OpenSSL 3.5 or later, which the distro packages provide on Ubuntu 26.04 and Debian 13; Nym ships no custom nginx or OpenSSL. Before this release an OS upgrade gave ML-KEM only to browsers, because Nym clients could not negotiate it. From this release every updated Nym client that connects to an upgraded gateway negotiates `X25519MLKEM768` in the first round trip, with no HelloRetryRequest. On an older OS the same clients fall back to `secp384r1`, which gives no protection against recorded traffic being decrypted later. If `documentation/docs/content/operators/tokenomics/mixnet-rewards.mdx` already describes the phase 4 ML-KEM config score factor, link to it. If it does not, do not mention a penalty.

- [ ] **Step 7: Write `## Scope [#scope]`.** State: this change covers transport encryption only, which is the TLS connection between a client and the gateway's nginx, and outgoing HTTPS from `nym-node` and `nym-api`. Elliptic-curve cryptography elsewhere in Nym is out of scope and unchanged: ed25519 identity keys, x25519 in Sphinx packet headers and in the client and gateway shared-key handshake, and secp256k1 signatures on the Nyx chain. The gateway certificate is still an ECDSA certificate; there is no post-quantum signature.

- [ ] **Step 8: Add the navigation link.** `documentation/docs/content/operators/nodes/nym-node/configuration/_meta.js` becomes:

```js
export default {
  "proxy-configuration": "WSS & Reverse Proxy",
  "client-tls-key-exchange": "Client TLS Key Exchange"
}
```

If phase 1 or phase 2 added entries to this file, keep them and add the new entry last.

- [ ] **Step 9: Check the page form and commit**

Run: `cd documentation/docs && pnpm lint:runbooks`
Expected: exit code 0. The lint checks how-to and tutorial pages; an explanation page with no `<Steps>` adds no fault.

Run: `git grep -n "SUPPLIED DURING BUILDING" -- documentation/docs`
Expected: no output. Every placeholder of steps 1 and 2 has a real value.

```bash
git add documentation/docs/content/operators/nodes/nym-node/configuration
git commit -m "Operator docs: explain client TLS key exchange on gateways"
```

### Task 8: Operator changelog entry

**Files:**
- Create: `documentation/docs/components/operators/snippets/client-tls-changes.mdx`
- Modify: `documentation/docs/content/operators/changelog.mdx` (one import after the last snippet import, `BridgeUpgradeAnsible` at `:24` today; one new section above the first `##` section, which is "Nym Bridges Upgrade & Implementation Guide" at `:38` today)

**Interfaces:**
- Consumes: the route and anchors of Task 7. The outcome of Task 3, step 3 and of Task 5.
- Produces: the changelog section `## Client TLS: aws-lc-rs and ML-KEM Key Exchange`. Format: the top of the bridges guide (`changelog.mdx:38-53`), a `Callout` and a **Changes** list. This entry has no "Steps to" block and no tabs, because operators take no action.

Decision rule for upgrade steps: operators must act only if Task 3 or Task 5 found a case where a correctly installed node stops working after the upgrade without a change on the server. If there is such a case, stop and report it first, because the plan section "Operator upgrade guide" says there is none. With approval, add `client-tls-upgrade-manual.mdx` and `client-tls-upgrade-ansible.mdx` in the same directory, in the format of `bridge-upgrade-manual.mdx` and `bridge-upgrade-ansible.mdx` (a `<Steps>` list, `###### Title [#anchor]` headings, last step "Validate" with exact commands and expected output), and render them in a `Tabs` block as `changelog.mdx:55-65` does. If there is no such case, create neither file.

- [ ] **Step 1: Write `client-tls-changes.mdx`**

```mdx
import { Callout } from 'nextra/components';

<Callout>
**Nym clients, `nym-node` and `nym-api` now use aws-lc-rs for TLS.** Updated clients negotiate `X25519MLKEM768` with gateways on OpenSSL 3.5 or later, and `secp384r1` with gateways on older OpenSSL. Clients released before this change keep working.

**Operators do not need to change anything.** Ports, nginx settings, certificates and scripts stay as they are.
</Callout>

**Changes**

- Nym clients: offer the key-exchange groups `X25519MLKEM768`, then `secp384r1`, on gateway WSS (`9001`) and HTTPS (`8443`). See [what each client negotiates](/operators/nodes/nym-node/configuration/client-tls-key-exchange#negotiation)
- Gateways on Ubuntu 26.04 or Debian 13 (OpenSSL 3.5 or later): updated clients negotiate `X25519MLKEM768`
- Gateways on Ubuntu 22.04, 24.04 or Debian 12: updated clients negotiate `secp384r1` after one extra round trip, so the first connection is slightly slower. [Why upgrade the gateway OS](/operators/nodes/nym-node/configuration/client-tls-key-exchange#why-upgrade-the-os)
- `nym-node` and `nym-api`: built on aws-lc-rs, the `ring` TLS provider is removed. Outgoing HTTPS offers the same two groups. A server behind a TLS-inspecting proxy that supports neither group can no longer reach `nym-api`. [Details](/operators/nodes/nym-node/configuration/client-tls-key-exchange#nym-node-and-nym-api)
- Scope: transport encryption only. Identity keys, Sphinx headers and Nyx signatures do not change. [Scope](/operators/nodes/nym-node/configuration/client-tls-key-exchange#scope)
- Rust SDK: the `tls-ring` feature is removed and the build needs extra tools on some targets. TLS options on a `reqwest::ClientBuilder` passed to `with_reqwest_builder` (root certificates, `danger_accept_invalid_certs`, client identity, minimum TLS version, SNI) have no effect. See [TLS provider and build requirements](/developers/rust/importing#tls-provider)
```

Compare the file with `bridge-port-443.mdx` in the same directory, which imports `Callout` in the same way. If Task 5 measured a different group or a different number of round trips, correct the two gateway lines to the measured result and report the difference.

- [ ] **Step 2: Add the import to `changelog.mdx`**, on the line after the last `components/operators/snippets/` import:

```mdx
import ClientTlsChanges from 'components/operators/snippets/client-tls-changes.mdx';
```

- [ ] **Step 3: Add the section to `changelog.mdx`.** The changelog is sorted newest first. Put the section below `<VarInfo />` (`:36`) and above the first `##` heading of the page. If the phase 1 or phase 2 guide was added after this plan was written and is newer than this entry, the newest entry still goes first.

```mdx
## Client TLS: aws-lc-rs and ML-KEM Key Exchange

<ClientTlsChanges />
```

- [ ] **Step 4: Link the entry from the release section.** When the release section for the release that ships this change exists in `changelog.mdx` (the release process names it), add one line to its "Operator & Developer Updates" list: `- [Client TLS: aws-lc-rs and ML-KEM key exchange](/operators/changelog#client-tls-aws-lc-rs-and-ml-kem-key-exchange): what changes for gateways, no operator action needed`. Copy the anchor from the built page (Task 10), not from this line. If the release section does not exist yet, record this step as open in the pull request description and do not write a release section by hand. Do not edit the root `CHANGELOG.md`; the release process writes it.

- [ ] **Step 5: Check and commit**

Run: `cd documentation/docs && pnpm lint:runbooks`
Expected: exit code 0. The lint also reads the partials in `components/operators/snippets/`; this one has no steps.

```bash
git add documentation/docs/components/operators/snippets/client-tls-changes.mdx documentation/docs/content/operators/changelog.mdx
git commit -m "Operator changelog: client TLS on aws-lc-rs with ML-KEM key exchange"
```

### Task 9: Rust SDK note on the TLS provider and build requirements

**Files:**
- Create: `documentation/docs/.nym-codex/snippets/developers/rust/importing/tls-provider.mdx`
- Modify: `documentation/docs/content/developers/rust/importing.mdx` (one import after `:10`, one element after `<FeatureFlags />` at `:16`)

**Interfaces:**
- Consumes: Task 4 (the `tls-ring` feature is gone, `tls-aws-lc-rs` stays as a feature with no effect) and the recorded results of Task 6 (which targets need cmake, bindgen, `AWS_LC_SYS_EXTERNAL_BINDGEN=1` or NASM).
- Produces: the anchor `/developers/rust/importing#tls-provider`, which the Task 8 snippet links to.

The Rust SDK has no changelog page of its own. SDK changes are recorded in the operator changelog (`documentation/docs/content/operators/changelog.mdx`, see its `description` at `:3`), which Task 8 covers, and the lasting reference is the installation page. The snippet rules are in `documentation/docs/.nym-codex/README.md`: a snippet imports nothing, starts with its heading and an explicit anchor, and must read on its own. `Callout` is available to snippets without an import.

- [ ] **Step 1: Get the real cargo error for a manifest that still names `tls-ring`.** In a scratch crate outside the repository, add `nym-sdk = { path = "<repository>/sdk/rust/nym-sdk", features = ["tls-ring"] }` and run `cargo check`.
Expected: cargo stops before it compiles and prints an error that names `nym-sdk` and the feature `tls-ring`. Copy the error line for step 2. Delete the scratch crate.

- [ ] **Step 2: Write `tls-provider.mdx`.** Heading: `## TLS provider and build requirements [#tls-provider]`. Content, in this order:

1. From the `nym-sdk` version that the changelog names, the SDK uses aws-lc-rs as the rustls crypto provider for every TLS connection it makes to gateways and Nym APIs. The `tls-ring` feature is removed.
2. What to change: remove `"tls-ring"` from the `features` list of `nym-sdk` and of any Nym crate you depend on directly. A manifest that still names it fails with the error from step 1, shown in a `text` code block. `tls-aws-lc-rs` still resolves and has no effect, so you can leave it or remove it.
3. What the client offers: the key-exchange groups `X25519MLKEM768`, then `secp384r1`, and no other group. A host that supports neither group fails the TLS handshake. This applies to connections made through the SDK's HTTP client and gateway client, not to other rustls users in your process.
4. An application that installs its own process-wide rustls provider: Nym connections still use the Nym provider with the two groups. The SDK installs the aws-lc-rs default provider only if no provider is installed.
5. A `reqwest::ClientBuilder` passed to `with_reqwest_builder`: the SDK replaces its TLS setup with the Nym TLS configuration. TLS options set on that builder have no effect: root certificates (`add_root_certificate`, `tls_built_in_root_certs`), `danger_accept_invalid_certs`, `danger_accept_invalid_hostnames`, a client identity (`identity`), `min_tls_version` and `max_tls_version`, and `tls_sni`. Other options, such as timeouts, proxies and headers, keep their effect. There is no migration path that keeps those TLS options.
6. Build requirements, as a table with the columns "Target" and "Needs". Fill each row from the Task 6 record only: a C compiler and cmake where Task 6 needed them; bindgen (`bindgen-cli`) on targets where aws-lc-sys has no pregenerated bindings, with `AWS_LC_SYS_EXTERNAL_BINDGEN=1` if Task 6, step 1 needed it; NASM on `PATH` for Windows (`x86_64-pc-windows-msvc`). A row that Task 6 did not test is left out, not guessed.
7. wasm: browser builds use the browser's TLS and are not affected.
8. `ring` can still appear in `Cargo.lock`. It comes from the validator RPC client (`tendermint-rpc`) and from the WireGuard implementation, not from gateway or API connections.

- [ ] **Step 3: Import the snippet in `importing.mdx`.** After line 10:

```mdx
import TlsProvider from '@snippets/nym/developers/rust/importing/tls-provider.mdx'
```

After `<FeatureFlags />`:

```mdx
<TlsProvider />
```

- [ ] **Step 4: Run the snippet checks**

Run: `cd documentation/docs && node lib/snippets/records.mts && node lib/snippets/compile.mts`
Expected: both exit with code 0 and report no fault for `nym/developers/rust/importing/tls-provider`.

- [ ] **Step 5: Commit**

```bash
git add documentation/docs/.nym-codex/snippets/developers/rust/importing/tls-provider.mdx documentation/docs/content/developers/rust/importing.mdx
git commit -m "Rust SDK docs: TLS provider change and build requirements"
```

### Task 10: Build and check the docs site

**Files:**
- None, unless a check fails. A fix goes in the file that Task 7, 8 or 9 created or changed.

**Interfaces:**
- Consumes: Tasks 7, 8 and 9. The commands are the ones CI runs: `pnpm run build` in `.github/workflows/ci-docs.yml:73`, `pnpm lint:runbooks` in `ci-docs-test.yml:41`, the two `node lib/snippets/` commands in `ci-codex-snippets.yml:53-55`.

- [ ] **Step 1: Check that no placeholder is left**

Run: `git grep -n "SUPPLIED DURING BUILDING" -- documentation/docs`
Expected: no output. If a value is still unknown (for example the release name), do not invent it: leave the docs tasks unmerged and report which value is missing.

- [ ] **Step 2: Build the site**

Run: `cd documentation/docs && pnpm install && pnpm build`
Expected: exit code 0, with no MDX compile error and no "module not found" error for `client-tls-changes.mdx` or `tls-provider.mdx`. The build also fails when a link names a section that no page shows, so it checks the anchors that Task 8 links to.

- [ ] **Step 3: Run the form and snippet checks**

Run: `cd documentation/docs && pnpm lint:runbooks && node lib/snippets/records.mts && node lib/snippets/compile.mts`
Expected: exit code 0.

- [ ] **Step 4: Read the built pages.** Run `cd documentation/docs && pnpm start` and open `/operators/nodes/nym-node/configuration/client-tls-key-exchange`, `/operators/changelog` and `/developers/rust/importing`.
Expected: "Client TLS Key Exchange" shows in the sidebar under "Configuration"; the changelog entry is the first section of the page and each of its links opens the right section; the installation page shows "TLS provider and build requirements" after "Feature flags". Copy the changelog section's real anchor into the line of Task 8, step 4 if that line exists.

- [ ] **Step 5: Commit fixes, if any**

```bash
git add documentation/docs
git commit -m "Docs: fix build and link faults in the client TLS pages"
```

Skip the commit when steps 2 to 4 needed no change.

## Other repositories

nym-vpn-client and nym-bridges are separate repositories. This plan does not task them in detail. Each needs the following, after a `nym-sdk` and `nym-http-api-client` release that contains Tasks 1 to 4.

nym-vpn-client:

- [ ] Update the `nym-sdk` and `nym-http-api-client` dependencies. Remove `tls-ring` from every `features` list.
- [ ] `git grep -n "crypto::ring\|install_default"`: replace each `ring` installer with `nym_http_api_client::tls::install_default_crypto_provider()`.
- [ ] Build the Android, iOS, macOS, Linux and Windows targets. Add NASM to the Windows build image and cmake plus bindgen to the mobile build images if Task 6 showed they are needed.
- [ ] Repeat Task 5, steps 1 and 2, with the VPN client. Expected results are the same.
- [ ] `cargo tree -i ring -e normal`: `ring` appears only under `tendermint-rpc` and boringtun.

nym-bridges (crates.io `nym-bridges = "0.4.0"`, `Cargo.toml:436`; it is moving into this repository):

- [ ] In its manifest, the rustls feature `ring` becomes `aws-lc-rs`.
- [ ] Where it builds a `ClientConfig` for a bridge that sits behind a gateway's nginx, use `nym_http_api_client::tls::rustls_client_config()`. The bridge's own TLS listener on 443 and the QUIC transport are a design non-goal and keep their configuration.
- [ ] Run its test suite and the smoldvpn bridge tests of Task 4, step 6, against the new version.

## Operator upgrade guide

Not needed for this phase. Operators take the new `nym-node` and `nym-api` binaries through the normal release upgrade, with no change to ports, nginx, certificates or scripts. There are no manual or Ansible upgrade snippets, unless the decision rule in Task 8 finds a case where operators must act.

Operators still need to know what changes and what they will observe. Tasks 7 to 10 produce that:

| Output | Task | File |
|---|---|---|
| Explanation page for operators (Diataxis "explanation") | 7 | `documentation/docs/content/operators/nodes/nym-node/configuration/client-tls-key-exchange.mdx` |
| Changelog entry | 8 | `documentation/docs/components/operators/snippets/client-tls-changes.mdx`, imported in `changelog.mdx` |
| Rust SDK note (`tls-ring` removed, build requirements) | 9 | `documentation/docs/.nym-codex/snippets/developers/rust/importing/tls-provider.mdx` |
| Docs build and checks | 10 | none |

The changelog entry states one fact that can affect an operator: a node on a host whose outgoing HTTPS goes through a TLS-inspecting proxy that supports neither `X25519MLKEM768` nor `secp384r1` can no longer reach nym-api.

Values that the plan does not hold (changed on 2026-12-08): the release that ships phase 3 and the first `nym-sdk` version without `tls-ring` are named as "a later client release that the changelog names" and "the `nym-sdk` version that the changelog names"; the `lastUpdated` date of the new page is the date on which it is written. No place carries the marker `SUPPLIED DURING BUILDING`. Task 10, step 1 still runs the marker check, and it fails if one comes back.

## Acceptance map

| Design acceptance line | Covered by |
|---|---|
| Client negotiates `X25519MLKEM768` with an OpenSSL 3.5 gateway | Task 5, step 1 |
| Client negotiates `secp384r1` with an OpenSSL 3.0 gateway | Task 5, step 2 |
| nym-vpn-client and nym-bridges use aws-lc-rs and pass the same checks | "Other repositories" |
| WSS and REST both offer exactly the two groups | Task 2 tests, Task 5 |
| No Nym code installs `ring` as the process default | Task 4, steps 1 and 5 |
