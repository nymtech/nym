# Migrate Client TLS to aws-lc-rs

## Why

Every native Nym client builds rustls with the `ring` provider today, because `nym-http-api-client`, `nym-gateway-client`, `nym-client-core` and `nym-sdk` default to `tls-ring`, and ring wins when both provider features are on. `ring` has no ML-KEM, so a Nym client cannot negotiate post-quantum key exchange with a gateway, whatever the gateway offers. The approved design ([design](../../../docs/design/web-pki-mlkem/2026-12-07-gateway-pq-tls-design.md), phase 3) moves clients to aws-lc-rs and fixes their key-exchange group order to `X25519MLKEM768`, then `SECP384R1`.

## What Changes

- `nym_http_api_client::tls` gains `nym_crypto_provider()`: the aws-lc-rs default provider with its key-exchange groups replaced by `X25519MLKEM768`, then `SECP384R1`.
- `rustls_client_config()` uses that provider. This covers gateway WSS.
- The reqwest builder in `nym-http-api-client` receives the same configuration through `tls_backend_preconfigured` (`rustls_http_client_config()`, with ALPN `h2` and `http/1.1`). This covers REST.
- The process-wide default provider becomes the unrestricted aws-lc-rs provider when no default is set. An existing process default stays in place.
- **BREAKING** for callers of `with_reqwest_builder`: the client replaces the TLS setup of the caller's builder, so TLS options set on it (root certificates, `danger_accept_invalid_certs`, client identity, minimum TLS version, SNI) have no effect. The doc comment, the operator changelog entry and the Rust SDK note state this.
- **BREAKING** for builds: the `tls-ring` feature and its defaults are removed from every manifest. `tls-aws-lc-rs` stays as a feature name with no effect.
- `smoldvpn` and `nym-gateway-probe` install aws-lc-rs in place of `ring`. `nym-node` and `nym-api` drop `tls-ring`.
- A script checks every host the client reaches for `secp384r1` or `X25519MLKEM768` support.
- CI and the mobile and Windows builds gain what aws-lc-sys needs (bindgen, cmake, NASM on Windows).
- Documentation: an operator explanation page, an operator changelog entry and a Rust SDK note (plan Tasks 7 to 10).

## Non-goals

- Transport TLS only. This change covers the TLS connection between a client and nginx on a gateway. Elliptic-curve cryptography in ed25519 identity keys, in Sphinx packet headers, in the client-gateway shared-key handshake and in Nyx signatures is out of scope.
- No custom nginx or OpenSSL build. Gateways use the distro packages.
- No ML-DSA or other post-quantum signatures or certificates.
- No change to the nym-bridge TLS listener on 443 or to the QUIC transport.
- No new on-chain bond fields.
- No change to `tendermint-rpc` and its rustls 0.21 and 0.22 stacks. That client talks to validators, not gateways, and may keep `ring`.
- No change to wasm builds, which use the browser's TLS.
- No operator action and no operator upgrade guide. Operators take new binaries through the normal release.

## Capabilities

### New Capabilities

- `client-tls-crypto-provider`: which rustls provider and key-exchange groups native Nym code uses for gateway WSS and for REST calls, and what the rest of the process uses.

### Modified Capabilities

<!-- none -->

## Impact

- Code: `common/http-api-client` (`tls.rs`, `lib.rs`), the manifests of `nym-gateway-client`, `nym-client-core`, `nym-sdk`, `nym-node`, `nym-api`, `smoldvpn`, `smolmix`, `nym-gateway-probe`, the three places that install `ring` as the process default, and `.github/workflows/ci-nym-sdk-features.yml`.
- APIs: Cargo features. A downstream crate that names `tls-ring` no longer builds.
- Behaviour on the wire: a new client sends one `X25519MLKEM768` key share and no separate X25519 share. A gateway on OpenSSL 3.0 answers with a HelloRetryRequest for `secp384r1`, which costs one round trip per new connection. A host that supports neither group fails the handshake.
- Other repositories: nym-vpn-client and nym-bridges follow the checklist in the plan.
- Operators: a node whose outgoing HTTPS passes through a TLS-inspecting proxy that supports neither group can no longer reach nym-api. The release notes state this.
- Plan: [phase-3-client-aws-lc-rs.md](../../../docs/design/web-pki-mlkem/plans/phase-3-client-aws-lc-rs.md).
