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

1. A caller that passes its own `reqwest::ClientBuilder` through `ClientBuilder::with_reqwest_builder` (`common/http-api-client/src/lib.rs:811`), or a `client_defaults!` record, with TLS options such as `danger_accept_invalid_certs` or `add_root_certificate`. `tls_backend_preconfigured` replaces reqwest's TLS setup, so those options stop working. Test in Task 2 (`custom_builder_still_gets_the_nym_groups`) and the audit in Task 2, step 1.
2. HTTP/2. A preconfigured rustls config carries its own ALPN list; reqwest does not add one. Without `h2` in it, every REST call drops to HTTP/1.1. Test in Task 1 (`http_config_offers_h2_and_http11`).
3. WebSocket over a config that offers `h2`. A server that picks `h2` breaks the WebSocket upgrade. Test in Task 1 (`wss_config_has_no_alpn`).
4. A process where another crate installed `ring` as the default before Nym code ran (an embedding application). The Nym provider must not read the process default. Test in Task 1 (`nym_provider_ignores_the_process_default`).
5. A nym-api, node or front host that supports neither `X25519MLKEM768` nor `secp384r1`. Expected: found before release, not by users. Task 3.

## File Structure

- `common/http-api-client/src/tls.rs`: the provider and the two configurations. Tests in the same file.
- `common/http-api-client/src/lib.rs:864-868` and `common/http-api-client/src/registry.rs:22-25`: the reqwest change point.
- `common/http-api-client/tests/client_hello.rs` (new): a test server that records the groups in a ClientHello.
- `common/http-api-client/Cargo.toml` and every manifest that names `tls-ring` (table in Task 4).
- `smoldvpn/src/bridge.rs:138,213`, `smoldvpn/examples/common/mod.rs:42`, `smoldvpn/examples/quic-probe.rs:101`, `nym-gateway-probe/src/common/bridge.rs:344`, `smolmix/core/examples/{tcp,tcp_download,websocket}.rs`: the `ring` installers.
- `.github/workflows/ci-nym-sdk-features.yml:61`, `:107-118`.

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
Expected: a list of call sites. Read each one. If any sets `danger_accept_invalid_certs`, `add_root_certificate`, `tls_sni`, `min_tls_version` or `identity`, stop and report it: that option stops working after step 4. (`common/http-api-client-macro/tests/macro_tests.rs:28` is a compile-only test and does not count.)

- [ ] **Step 2: Write the failing tests** in `common/http-api-client/tests/client_hello.rs`:

```rust
const NYM_GROUPS: [NamedGroup; 2] = [NamedGroup::X25519MLKEM768, NamedGroup::secp384r1];

#[tokio::test]
async fn rest_client_offers_exactly_the_nym_groups() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("https://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let server = tokio::spawn(offered_groups(listener));
    let client = nym_http_api_client::ClientBuilder::new(url).unwrap().build().unwrap();
    let _ = client.get_json::<serde_json::Value, _, _>(&["x"], &[("a", "b")]).await; // fails: no handshake
    assert_eq!(server.await.unwrap(), NYM_GROUPS);
}

#[tokio::test]
async fn custom_builder_still_gets_the_nym_groups() {
    // same as above, built with `.with_reqwest_builder(reqwest::ClientBuilder::new())`
}
```

`get_json` is the trait method at `common/http-api-client/src/lib.rs:1813`; import its trait. The URL host is an IP address, so the client makes no DNS lookup.

In `common/client-libs/gateway-client/src/client/tests.rs`, `wss_connection_offers_exactly_the_nym_groups`: the same listener helper (copy the 20-line function; the two crates share no test utilities), a `GatewayClient` from `authenticated_client` with `primary` set to `wss://127.0.0.1:<port>`, call `establish_connection()`, ignore its error, assert the recorded groups equal `[X25519MLKEM768, secp384r1]`.

- [ ] **Step 3: Run them**

Run: `cargo test -p nym-http-api-client --test client_hello && cargo test -p nym-gateway-client wss_connection_offers`
Expected: the two REST tests FAIL (the list is the full aws-lc-rs default list, which includes `X25519`). The WSS test passes already after Task 1.

- [ ] **Step 4: Implement.** At `lib.rs:864`, after `tls::install_default_crypto_provider()`, call `builder.tls_backend_preconfigured(tls::rustls_http_client_config())` before `.build()`. Keep the install call: hickory and other rustls users in the process still read the default. Update the two comments (`lib.rs:864`, `registry.rs:23`) that say reqwest builds its config from the process default.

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

- [ ] **Step 1: Write the script.** For each argument run `openssl s_client -connect HOST:PORT -servername HOST -tls1_3 -groups X25519MLKEM768:secp384r1 </dev/null 2>&1` (needs a local OpenSSL 3.5 or later) and print `HOST:PORT <group>` from the `Negotiated TLS1.3 group:` line, or `HOST:PORT FAIL`. Exit 1 if any host failed.

- [ ] **Step 2: Build the host list.**

Run: `git grep -hoE "https://[a-zA-Z0-9._-]+" -- envs/ common/network-defaults/ common/http-api-client/ | sort -u`
Expected: the nym-api, validator, front and third-party URLs the client can reach. Add ten gateways from the live network, five with a hostname on 443 and five on 8443, taken from the Nym docs MCP tool `list_gateways` (see `AGENTS.md`).

- [ ] **Step 3: Run it**

Run: `scripts/check-tls-groups.sh $(cat hosts.txt)`
Expected: no `FAIL` line. For each `FAIL`: if Nym runs the host, fix its TLS configuration before release; if a third party runs it, stop and report the host. The design has no fallback group for such a host.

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

- [ ] **Step 1: ML-KEM.** On the OpenSSL 3.5 gateway run `tcpdump -i any -w /tmp/pq.pcap 'tcp port 9001 or tcp port 443 or tcp port 8443'`. Start `nym-client run` against it and let it fetch the gateway's REST API once. Then: `tshark -r /tmp/pq.pcap -Y 'tls.handshake.type == 1 || tls.handshake.type == 2' -T fields -e tcp.dstport -e tls.handshake.type -e tls.handshake.extensions_supported_group -e tls.handshake.extensions_key_share_selected_group`.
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

Not needed for this phase. Operators take the new `nym-node` and `nym-api` binaries through the normal release upgrade, with no change to ports, nginx, certificates or scripts. The release notes state one fact for operators: a node on a host whose outgoing HTTPS goes through a TLS-inspecting proxy that supports neither `X25519MLKEM768` nor `secp384r1` can no longer reach nym-api.

## Acceptance map

| Design acceptance line | Covered by |
|---|---|
| Client negotiates `X25519MLKEM768` with an OpenSSL 3.5 gateway | Task 5, step 1 |
| Client negotiates `secp384r1` with an OpenSSL 3.0 gateway | Task 5, step 2 |
| nym-vpn-client and nym-bridges use aws-lc-rs and pass the same checks | "Other repositories" |
| WSS and REST both offer exactly the two groups | Task 2 tests, Task 5 |
| No Nym code installs `ring` as the process default | Task 4, steps 1 and 5 |
