# Design: Migrate Client TLS to aws-lc-rs

The full design is [2026-12-07-gateway-pq-tls-design.md](../../../docs/design/web-pki-mlkem/2026-12-07-gateway-pq-tls-design.md), sections "Client TLS dependencies" and "Phase 3". This file records the decisions for this change.

## Context

Operator distro mix (self-reported by 733 nodes): Ubuntu 24.04 460, Ubuntu 22.04 106, Ubuntu 26.04 90, Ubuntu 25.04 5, Debian 13 37, Debian 12 32, Debian 11 2, none reported 1. OpenSSL 3.5 or later (Ubuntu 26.04 and Debian 13) covers 127 nodes, 17.3%. IP certificates do not depend on the distro: a pinned lego release binary from upstream works on all of them.

So after this change a new client negotiates `X25519MLKEM768` with about 17% of gateways and `secp384r1`, after one HelloRetryRequest, with the rest. That share grows as operators upgrade.

## Decisions

- **Group order `X25519MLKEM768`, then `SECP384R1`.** ML-KEM where the gateway has it, and P-384 as the only classical group, in line with the aim to move away from X25519 and P-256. rustls 0.23.46 does not support `SecP384r1MLKEM1024`.
- **A Nym `CryptoProvider`, not a `ClientConfig` setting.** rustls holds the key-exchange groups on the provider.
- **Two change points.** Gateway WSS uses `rustls_client_config()`. reqwest uses the process default unless it gets a preconfigured configuration, so the builder passes one.
- **ALPN on the REST configuration.** reqwest uses a preconfigured rustls configuration as given and adds no ALPN, so `rustls_http_client_config()` sets `h2` and `http/1.1`.
- **The process default stays unrestricted.** hickory (DoH and DoT) and sqlx also use rustls in the same process and reach hosts that may not support P-384. Only Nym's gateway and REST traffic gets the narrow list.
- **`tls-ring` is removed, not deprecated.** While the feature exists, one crate that enables it switches the whole build back to `ring`.
- **`tls-aws-lc-rs` stays as a no-op feature**, so that manifests that name it keep building.
- **One extra round trip against OpenSSL 3.0 is accepted.** No X25519 share is sent, by design.
- **The first process default wins.** `install_default_crypto_provider()` installs aws-lc-rs only when no process default is set, so an application that installed `ring` first keeps it. Nym connections use `nym_crypto_provider()` explicitly and do not depend on the default.
- **TLS options on a caller's reqwest builder have no effect** (decided 2026-12-08). `tls_backend_preconfigured` replaces the TLS setup of a builder passed to the public `with_reqwest_builder`. The change documents this break and does not keep those options.

## Risks

- A third-party host reached through `nym-http-api-client` that supports neither group. The plan's host check script finds these before release.
- aws-lc-sys has pregenerated bindings only for some targets. The plan has a build check for iOS, Android and Windows.
