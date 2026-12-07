# Post-quantum TLS for gateways and clients: design

Date: 2026-12-07. Status: approved 2026-12-07. Revised 2026-12-07 after an independent review (see "Review changes").

## Intent

Gateway TLS traffic must resist harvest-now-decrypt-later (HNDL): an attacker who records WSS (port 9001) and REST API (port 443 or 8443) traffic today must not be able to decrypt it later. Recent statements also put classical 256-bit elliptic curves in doubt:

- The NSA advisory of 2 December 2026 tells organisations to inventory "elliptic curves other than P-384 or P-521", and EdDSA. Filippo Valsorda reads this as implicating P-256 and X25519/Ed25519 (https://words.filippo.io/nsa-advisory/).
- Anthropic and OpenAI report unnamed weaknesses "in the underlying mathematics" of current internet cryptography and have brought their own migrations forward to H1 2027 (https://www.anthropic.com/news/joint-statement-cryptography).
- Bruce Schneier reports an unconfirmed claim that P-256 is broken (https://www.schneier.com/blog/archives/2026/12/nsa-urging-transition-to-post-quantum-cryptography.html).
- Chrome intends to stop trusting CA keys on ECDSA P-256 from 15 March 2027. This comes from a quoted Google post and is not verified.

This work strengthens transport encryption on one hop: the TLS connection between a client and the nginx server on a gateway. It does not change the mixnet packet encryption, the bridge, QUIC or WireGuard paths, or any other use of elliptic-curve cryptography in Nym (see Non-goals). The work therefore has two aims. Gateways and Nym clients negotiate ML-KEM key exchange, and they move away from P-256 and X25519 towards P-384 where a classical group is still in use.

A second goal comes with it. Every gateway gets a publicly trusted certificate, including operators who have no domain name. A domain often needs KYC or a payment card, and many operators refused one for that reason. Let's Encrypt IP address certificates remove that need. Once every gateway has a certificate, Nym deprecates plain `ws://`. Until then, an attacker who blocks a gateway's WSS port can push a client to `ws://`. That connection has no TLS, but the mixnet packets inside it keep Nym's own layered encryption. Phase 5 closes this gap.

## Goals

1. Gateways on Ubuntu 26.04 or Debian 13 negotiate ML-KEM key exchange with clients that support it, prefer it over classical groups whenever the client supports it, and also offer the larger `SecP384r1MLKEM1024` and pure `MLKEM1024` groups.
2. All gateways serve an ECDSA P-384 leaf certificate in place of today's P-256 or RSA certificate.
3. Clients that cannot negotiate ML-KEM continue to connect and negotiate the same groups they use today.
4. Gateways without a hostname get a Let's Encrypt IP address certificate on every supported distro, and clients connect to them over `wss://<ip>`.
5. Nym Rust clients negotiate ML-KEM with gateways that support it, and P-384 with gateways that do not.
6. The config score rewards gateways that offer only `wss://` and that negotiate ML-KEM on their REST API and WSS routes.
7. Plain `ws://` is deprecated and later removed.

## Non-goals

- Building or shipping a custom nginx or OpenSSL. Gateways use the standard distro packages for both. Operators upgrade their OS to get PQ key exchange. These TLS issues affect everything on the instance, not only Nym, so the upgrade is the operator's responsibility. Nym encourages it in docs and in ansible output. This rule covers nginx and OpenSSL only: other tools, such as the ACME client, may come from official upstream sources (see Decisions).
- Replacing nginx with Caddy, or moving TLS termination into nym-node. Either can be a separate project.
- Elliptic-curve cryptography elsewhere in Nym. Many parts of the system use ECC, and all of them stay as they are in this work:
  - ed25519 node and client identity keys;
  - x25519 in Sphinx packet headers and in the client-gateway shared-key handshake;
  - secp256k1 signatures on the Nyx blockchain;
  - other key exchanges and signatures outside TLS transport.
  Moving these to PQ algorithms needs separate projects.
- ML-DSA or other PQ signatures and certificates. Signatures protect authentication at connection time, and HNDL does not threaten them. Let's Encrypt and browsers do not support ML-DSA certificates.
- The nym-bridge TLS listener on 443 and the QUIC transport. Both are outside nginx.
- New on-chain bond fields.

## Anti-goals

- Breaking connections from clients that have not upgraded. Old clients must still negotiate what they negotiate today.
- A gateway that loses WSS during the migration. Today's role avoids this already: it deploys the WSS vhost only once a certificate exists. The new paths must keep that property.
- A role that fails on an older distro because it sets a group name the local OpenSSL does not know.

## Constraints

Distro package versions (Launchpad and packages.debian.org, read 2026-12-07):

| OS | OpenSSL | nginx | ML-KEM in TLS |
|---|---|---|---|
| Ubuntu 22.04 | 3.0.2 | 1.18 | No |
| Ubuntu 24.04 | 3.0.13 | 1.24 | No |
| Ubuntu 26.04 | 3.5.5 | 1.28 | Yes |
| Debian 12 | 3.0.22 | 1.22 | No, no backport |
| Debian 13 | 3.5.10 | 1.26 | Yes |

Operator distro mix (self-reported by 733 nodes, December 2026):

- Ubuntu 24.04: 460 nodes (62.8%)
- Ubuntu 22.04: 106 nodes (14.5%)
- Ubuntu 26.04: 90 nodes (12.3%)
- Ubuntu 25.04: 5 nodes (0.7%), OpenSSL 3.4, no ML-KEM in TLS
- Debian 13: 37 nodes (5.0%)
- Debian 12: 32 nodes (4.4%)
- Debian 11: 2 nodes (0.3%), OpenSSL 1.1.1
- No OS reported: 1 node (0.1%)

What this means for the phases:

- ML-KEM on the gateway (OpenSSL 3.5+): Ubuntu 26.04 and Debian 13. 127 nodes (17.3%).
- No ML-KEM until the OS is upgraded: Ubuntu 24.04, 22.04 and 25.04, and Debian 12 and 11. 605 nodes (82.5%).
- IP certificate possible: every distro in the list, all 733 nodes. The ACME client is a pinned lego release binary from upstream, so it does not depend on the distro's packages.
- The phase 1 rule "below OpenSSL 3.5, leave `ssl_ecdh_curve` unset" must also cover OpenSSL 3.4 (Ubuntu 25.04) and 1.1.1 (Debian 11).

- nginx delegates key exchange to OpenSSL. ML-KEM in TLS needs OpenSSL 3.5 or later.
- The Nym SSL snippet sets no `ssl_ecdh_curve` today (`ansible/nym-node/roles/nginx/tasks/main.yml:18-34`), so nginx uses the OpenSSL default group list. On OpenSSL 3.5 that default is `?*X25519MLKEM768 / ?*X25519:?secp256r1 / ?X448:?secp384r1:?secp521r1 / ?ffdhe2048:?ffdhe3072` (`ssl/t1_lib.c`, openssl-3.5 branch). Gateways on Ubuntu 26.04 and Debian 13 therefore already negotiate `X25519MLKEM768` with clients that offer it.
- OpenSSL 3.5 splits a group list into tuples with `/`. The server works through the tuples in order. Inside the first tuple that has a group the client supports, it takes a client key share if one matches, and otherwise sends a HelloRetryRequest for that tuple's group. A list without `/` is one tuple, so the server takes whatever share the client sent and never asks for ML-KEM. A `?` prefix makes OpenSSL ignore a group name it does not know. (https://docs.openssl.org/3.5/man3/SSL_CTX_set1_curves/)
- nginx rejects an `ssl_ecdh_curve` value that names a group the linked OpenSSL does not know. `nginx -t` fails.
- rustls 0.23.46 with aws-lc-rs supports `X25519MLKEM768`, `SECP256R1MLKEM768`, `MLKEM768`, `MLKEM1024`, `X25519`, `SECP256R1` and `SECP384R1`. It does not support `SecP384r1MLKEM1024`. The `ring` provider supports only `X25519`, `SECP256R1` and `SECP384R1`. rustls holds the key-exchange groups on the `CryptoProvider`, not on the `ClientConfig`. rustls sends a key share for the first group in its list. When that group is a hybrid such as `X25519MLKEM768`, rustls also sends the classical X25519 share in the same ClientHello (`hybrid_component`, `rustls-0.23.46/src/client/hs.rs:303`), so an old server can pick X25519 without a HelloRetryRequest. A server that wants a group with no key share sends a HelloRetryRequest, which costs one round trip.
- The workspace builds rustls without `prefer-post-quantum`. `X25519MLKEM768` is therefore last in the aws-lc-rs default list.
- `nym-client-core` defaults to the `tls-ring` feature (`common/client-core/Cargo.toml:147`). reqwest 0.11 pulls in rustls 0.21, which has no ML-KEM.
- Browsers offer `X25519MLKEM768`. No browser offers `SecP384r1MLKEM1024` or pure `MLKEM1024`.
- Let's Encrypt IP address certificates are generally available (since 15 January 2026). They need the `shortlived` profile and last 160 hours. Only the http-01 and tls-alpn-01 challenges work for them. The IP goes in the SAN, with no CN. They support both IPv4 and IPv6. Certbot supports them from 5.4, with `--ip-address`, `--preferred-profile shortlived` and the webroot, standalone or manual plugins. The certbot nginx plugin cannot issue them. (https://letsencrypt.org/2026/01/15/6day-and-ip-general-availability, https://letsencrypt.org/2026/03/11/shorter-certs-certbot)
- Today a client builds a `wss://` URL only from the gateway's hostname (`common/topology/src/node.rs:76`), as `wss://{hostname}:{port}`. That format is wrong for an IPv6 address, which needs brackets. Without a hostname, the client falls back to `ws://<ip>:<clients_ws_port>`, built with `SocketAddr`.
- rustls sends no SNI when it connects to an IP address (`rustls-0.23.46/src/client/hs.rs:279-282`). nginx then serves its default certificate for that port.
- The nginx role runs only when `hostname` is set (`ansible/nym-node/playbooks/deploy.yml:21`). The node announces a WSS port only under the same condition (`ansible/nym-node/roles/nym/tasks/config.yml:36`).
- nym-node-status-api already tries several URLs per host, `https://<host>` among them (`nym-node-status-api/nym-node-status-api/src/db/models.rs:512`). It tries HTTPS on 443 only. On WireGuard gateways nginx serves HTTPS on 8443, because the bridge holds 443 (`ansible/nym-node/roles/nginx/defaults/main.yml:9-11`). No node announces its HTTPS port today.
- nym-node binds its plain WebSocket listener to `gateway_tasks.ws_bind_address`, `[::]:9000` by default (`nym-node/src/config/gateway_tasks.rs:34`).
- On WireGuard entry gateways and exit gateways, NTM owns the firewall, and the ansible UFW rules do not apply (`ansible/nym-node/playbooks/deploy.yml:22-24`, `ansible/nym-node/roles/nym/defaults/main.yml:37`).
- The certbot task runs `certbot certonly --nginx --keep-until-expiring` with `failed_when: false` (`ansible/nym-node/roles/nginx/tasks/main.yml:145-152`). It keeps an existing certificate and hides errors. Certbot 1.21 (Ubuntu 22.04) issues RSA keys by default. Certbot 2.0 and later issue ECDSA P-256.
- The HTTP vhost on port 80 and the web root are keyed on `hostname` (`ansible/nym-node/roles/nginx/tasks/templates/nginx-site.conf.j2`). UFW allows port 80 (`ansible/nym-node/roles/nym/defaults/main.yml:29`).
- Let's Encrypt allows 5 certificates per exact set of identifiers per 7 days, and 50 new orders per IPv6 /64 per 7 days. ARI renewals are exempt. (https://letsencrypt.org/docs/rate-limits/)
- Operators who do not use ansible follow the operator docs and the scripts in `scripts/nym-node-setup`: `setup-nginx-proxy-wss.sh`, `quic_bridge_deployment.sh`, `network-tunnel-manager.sh` (NTM opens ports) and `nym-node-cli.py`.
- Since nym-bridge 0.4.0, WireGuard gateways run the bridge's TLS on 443 and nginx HTTPS on 8443. The port 80 server block proxies the landing page to `127.0.0.1:8080` in place of a redirect to HTTPS. `nginx_https_port` (ansible) or `HTTPS_PORT` (script) set to 443 keeps nginx on 443. (`documentation/docs/content/operators/changelog.mdx:38`)
- Each operator-facing change ships an upgrade guide in the format of the bridges guide: a changelog section with a callout, a list of changed scripts and docs, and "Manual steps" and "Ansible" tabs (`documentation/docs/components/operators/snippets/bridge-upgrade-manual.mdx`, `bridge-upgrade-ansible.mdx`), each ending in a validate step with exact commands and expected output.
- The network-monitor-v3 agent connects to gateways over `ws://<ip>` only today, so that no proxy sits in the measurement path (`nym-network-monitor-v3/nym-network-monitor-agent/src/mixnet/client_session/mod.rs:50-59`). A gateway that stops serving `ws://` to the public would fail these liveness probes. Phase 4 therefore moves the agent to `wss://` (decided 2026-12-07, see Decisions). The gateway grants the monitor session by the on-chain identity that the registration handshake proves, not by source IP (`gateway/src/node/client_handling/websocket/connection_handler/fresh.rs:476-491`).
- nym-node upgrades the client WebSocket with `tokio_tungstenite::accept_async` and keeps the TCP peer as the connection's `peer_address` (`gateway/src/node/client_handling/websocket/connection_handler/fresh.rs:124,165-180`). Behind nginx that peer is `127.0.0.1`. The WSS vhost sends `X-Forwarded-For $remote_addr` and no `X-Real-IP` (`ansible/nym-node/roles/nginx/tasks/templates/wss-config.conf.j2:29`). The HTTPS vhost sends both.
- Clients fetch skimmed node data from nym-api with bincode, so the existing skimmed models cannot gain fields (`nym-api/nym-api-requests/src/models/described/type_translation.rs:139-142`). bincode is deprecated in this codebase. Phase 2 therefore adds no self-described field and no nym-api route: clients use the `ip_addresses` and `wss_port` that gateways already announce (changed on 2026-12-08).

## Client TLS dependencies

Source: `cargo tree -e normal --target all` and the crates' `Cargo.toml` files on `develop`, 2026-12-07.

| Crate or path | TLS library | Crypto provider | Can do ML-KEM | Used for | Phase 3 action |
|---|---|---|---|---|---|
| `nym-http-api-client` (`common/http-api-client/src/tls.rs`) | rustls 0.23.46 | `ring` by default (`tls-ring`). aws-lc-rs only with `tls-aws-lc-rs` and without `tls-ring`: ring wins when both are on | Only on aws-lc-rs | Builds the shared `ClientConfig` and installs the process-wide default provider. `install_default_crypto_provider()` does nothing if a provider is already installed (`tls.rs:43-48`) | Change point 1: a Nym `CryptoProvider` with the group list, used by `rustls_client_config()` |
| `nym-gateway-client` WebSocket (`common/client-libs/gateway-client/src/client/websockets.rs:20`), tokio-tungstenite 0.30 | rustls 0.23.46 | `rustls_client_config()` from `nym-http-api-client` | Follows the provider above | Gateway WSS | None, inherits the change |
| `nym-client-core` init WebSocket (`common/client-core/src/init/websockets.rs:41`), tokio-tungstenite 0.30 | rustls 0.23.46 | `rustls_client_config()` | Follows the provider above | Gateway WSS during client init | None, inherits the change |
| reqwest 0.13.4 and hyper-rustls 0.27, built in `common/http-api-client/src/lib.rs:864` | rustls 0.23.46 | Process-wide default provider, not `rustls_client_config()` | Follows the process default | REST to nym-api and nodes | Change point 2: pass the Nym `ClientConfig` with `tls_backend_preconfigured` |
| hickory-resolver 0.26 | rustls 0.23.46 | Feature `tls-ring` or `tls-aws-lc-rs` | Follows the feature | DNS over HTTPS and TLS | Switch its feature with the others |
| tendermint-rpc 0.40.4, reqwest 0.11, hyper-rustls 0.24 | rustls 0.21.12 | `ring`, fixed | No | Validator RPC (`dkg-http-client`, `nym-validator-client`) | Out of scope: not gateway traffic |
| tendermint-rpc 0.40.4, async-tungstenite 0.24 | rustls 0.22.4 | `ring`, fixed | No | Validator WebSocket RPC | Out of scope |
| `smoldvpn` (`smoldvpn/src/bridge.rs:138,213`) | rustls 0.23.46 | Installs `ring` as the process default | No | Bridge connections | Install aws-lc-rs instead |
| `nym-gateway-probe` (`nym-gateway-probe/src/common/bridge.rs:344`) | rustls 0.23.46 | Installs `ring` as the process default | No | Bridge probes | Install aws-lc-rs instead |
| `nym-node` (`nym-node/Cargo.toml:100`) and `nym-api` (`nym-api/Cargo.toml:99`) | rustls 0.23.46 | Enable `tls-ring` on `nym-http-api-client` | No | Outgoing HTTP calls | Drop `tls-ring` |
| defguard_boringtun | Not TLS | `ring` | n/a | WireGuard | None |

`nym-http-api-client`, `nym-gateway-client`, `nym-client-core` and `nym-sdk` all default to `tls-ring`. The workspace entry for `nym-http-api-client` asks for `tls-aws-lc-rs`, but members add `tls-ring`, and ring wins. Native Nym clients therefore use `ring` for gateway WSS and REST today and cannot negotiate ML-KEM.

Gateway traffic (WSS and REST) and its change points:

```
nym-sdk / nym-client / nym-socks5-client
└── nym-client-core                 [default: tls-ring]
    ├── nym-gateway-client          [default: tls-ring]
    │   └── websockets.rs ── tokio-tungstenite 0.30 ── Connector::Rustls(cfg) ─┐
    ├── init/websockets.rs ── tokio-tungstenite 0.30 ── Connector::Rustls(cfg) ┤
    └── nym-http-api-client         [default: tls-ring]                        │
        ├── tls.rs: rustls_client_config() ◄───────────────────────────────────┘
        │   └── rustls 0.23.46
        │       ├── ring 0.17          selected when tls-ring is on (today)
        │       └── aws-lc-rs 1.19     needed for X25519MLKEM768 and MLKEM1024
        ├── lib.rs: reqwest 0.13 ── hyper-rustls 0.27 ── rustls 0.23 (process default provider today)
        └── hickory-resolver 0.26 ── rustls 0.23
```

Crate dependency graph for gateway traffic. Solid lines are build dependencies. The dashed lines show which provider supplies the crypto. The red node is today's default, the green node is the target, and the grey nodes are out of scope.

```mermaid
flowchart TD
    sdk[nym-sdk]
    vpn[nym-vpn-client repo]
    bridges[nym-bridges]
    cc[nym-client-core]
    gwc[nym-gateway-client]
    http["nym-http-api-client<br/>tls.rs: rustls_client_config()"]
    tung[tokio-tungstenite 0.30]
    req13[reqwest 0.13]
    hick[hickory-resolver 0.26]
    rustls23[rustls 0.23.46]
    ring[ring 0.17]
    awslc[aws-lc-rs 1.19]
    tm[tendermint-rpc 0.40.4]
    req11[reqwest 0.11]
    atung[async-tungstenite 0.24]
    rustls21[rustls 0.21.12]
    rustls22[rustls 0.22.4]

    sdk --> cc
    vpn --> sdk
    bridges --> http
    cc --> gwc
    cc --> http
    cc --> tung
    gwc --> tung
    gwc --> http
    tung -- "Connector::Rustls(cfg)" --> http
    http --> req13
    http --> hick
    http --> rustls23
    req13 --> rustls23
    hick --> rustls23
    rustls23 -. "tls-ring (default today)" .-> ring
    rustls23 -. "tls-aws-lc-rs (target)" .-> awslc
    cc -- dkg-http-client --> tm
    tm --> req11 --> rustls21 --> ring
    tm --> atung --> rustls22 --> ring

    classDef today fill:#f8d0d0,stroke:#a33
    classDef target fill:#d0f0d0,stroke:#3a3
    classDef out fill:#e8e8e8,stroke:#888,color:#555
    class ring today
    class awslc target
    class tm,req11,atung,rustls21,rustls22 out
```

Where `ring` enters the build:

```
ring 0.17.14
├── rustls 0.23.46     nym-http-api-client, tokio-tungstenite, reqwest 0.12/0.13,
│                      hickory, sqlx-core (removable with a feature switch)
├── rustls 0.22.4      tungstenite 0.21 ← async-tungstenite 0.24 ← tendermint-rpc
├── rustls 0.21.12     hyper-rustls 0.24 ← reqwest 0.11 ← tendermint-rpc
│                      ← cosmrs, nym-validator-client, nym-api-requests
├── rustls-webpki 0.101 and 0.102 (for rustls 0.21 and 0.22)
└── defguard_boringtun ← defguard_wireguard_rs (WireGuard, not TLS)
```

Where aws-lc-rs enters the build:

```
aws-lc-rs 1.19.0
├── rustls 0.23.46     nym-http-api-client, tokio-tungstenite 0.30, reqwest 0.12/0.13,
│                      hickory, rustls-platform-verifier, sqlx-core
└── rustls-webpki 0.103.16
```

Gateway WSS goes through `nym_http_api_client::tls::rustls_client_config()`. REST goes through reqwest, which uses the process-wide default provider. Phase 3 therefore has two change points in `nym-http-api-client`, plus the three places that install `ring` or enable `tls-ring` directly. It also needs a build check on iOS, Android and Windows: aws-lc-sys 0.47 ships pregenerated bindings only for some targets, so the other targets need bindgen and cmake, and Windows needs NASM. `ring` stays in the build through `tendermint-rpc` but does not carry gateway traffic.

## Approaches considered

For phase 1, the decision was how to get OpenSSL 3.5 onto gateways.

- **Distro packages, PQ only on Ubuntu 26.04 and Debian 13 (chosen).** No Nym-maintained crypto builds. Gateways on older distros get the P-384 certificate but keep classical key exchange until the operator upgrades the OS. The user chose this because the OS upgrade fixes TLS for everything on the host, and because a Nym nginx build would make Nym responsible for nginx and OpenSSL security updates.
- **Nym-built nginx linked against OpenSSL 3.5, shipped in the Nym apt repo.** This gives PQ on every distro, but Nym would own urgent nginx and OpenSSL fixes (see nginx2root). Rejected.
- **Replace nginx with Caddy.** Caddy uses Go's TLS and needs no OpenSSL, but its config cannot select `SecP384r1MLKEM1024`, and Let's Encrypt IP certificate support was not confirmed. Deferred to a separate project.
- **TLS termination in nym-node with rustls.** This would remove the distro dependency, but it is the largest change and rustls lacks `SecP384r1MLKEM1024`. Deferred to a separate project.

## Design

The work ships in five phases. Each phase is releasable on its own.

Phase dependencies. Phase 3 is independent and can start at once. The ansible part of phase 2 builds on the P-384 key type from phase 1. The client and monitor part of phase 2 can start at once. Phase 4 starts with zero penalties once phases 1 and 2 give operators a way to meet it. The `ws://` penalty becomes non-zero only when enough clients run the phase 2 client release. Phase 5 waits for phase 3 and for enough gateways to announce WSS.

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

### Phase 1: gateways offer ML-KEM and a P-384 certificate

Scope: `ansible/nym-node/roles/nginx`, the operator docs for manual nginx setups, and `scripts/nym-node-setup`.

1. On OpenSSL 3.5 or later, the role sets the key-exchange groups in the Nym SSL snippet (`/etc/nginx/snippets/nym-ssl-options.conf`) to the OpenSSL 3.5 default list plus the two larger ML-KEM groups in the first tuple:

   `ssl_ecdh_curve "?*X25519MLKEM768:?SecP384r1MLKEM1024:?MLKEM1024 / ?*X25519:?secp256r1 / ?X448:?secp384r1:?secp521r1 / ?ffdhe2048:?ffdhe3072";`

   - The first tuple holds only ML-KEM groups. A client that supports any of them gets ML-KEM, with a HelloRetryRequest if it sent only a classical share.
   - The other tuples are the OpenSSL 3.5 default, unchanged. A client without ML-KEM negotiates exactly what it negotiates against the default today.
2. On OpenSSL below 3.5, the role leaves `ssl_ecdh_curve` unset, as today. The tuple syntax and the `?` prefix do not exist there, so the role must detect the OpenSSL version that nginx links against.
3. Certbot requests an ECDSA P-384 key. When the existing certificate's key is not P-384 (P-256 from certbot 2.x, RSA from certbot 1.21 on Ubuntu 22.04), the role re-issues it once with `certbot certonly --cert-name <name> --key-type ecdsa --elliptic-curve secp384r1 --force-renewal`. Renewals then keep P-384. Each host re-issues once, under its own ACME account, so the fleet does not approach a rate limit.
4. The certbot task fails visibly when certbot fails. It no longer uses `failed_when: false`, or it reports the error before the role continues without a certificate.
5. The role prints a clear message on gateways below OpenSSL 3.5: the host has no PQ key exchange, and the operator should upgrade to Ubuntu 26.04 or Debian 13.
6. TLS 1.2 stays enabled for old clients. ML-KEM groups apply only to TLS 1.3.

Acceptance:

- On Ubuntu 26.04 and Debian 13, `nginx -t` passes, and `openssl s_client -groups` with each of `X25519MLKEM768`, `SecP384r1MLKEM1024` and `MLKEM1024` connects on 443/8443 and 9001 and reports that group.
- A client that lists `X25519MLKEM768` but sends only an X25519 share (`openssl s_client -groups X25519:X25519MLKEM768`) gets a HelloRetryRequest and ends on `X25519MLKEM768`.
- A current Chrome and Firefox negotiate `X25519MLKEM768` with the landing page.
- A current, unmodified Nym client, built with `ring`, connects over WSS on both old and new distros and negotiates X25519, as before the change.
- On Ubuntu 22.04/24.04 and Debian 12, `nginx -t` passes and the role reports that PQ is unavailable.
- The served leaf certificate has an ECDSA P-384 key, including on hosts that started with an RSA or P-256 certificate.

### Phase 2: IP address certificates

Scope: the nginx and nym roles in ansible, nym-node (self-described API), `common/topology`, the network monitoring services, the operator docs and `scripts/nym-node-setup`.

1. The nginx role runs on every gateway, with or without a hostname. It adds a default HTTP vhost on port 80 for the node's IP addresses, with its own web root, because today's vhost and web root are keyed on `hostname`. Port 80 must be reachable on every address in the certificate. The docs state this requirement.
2. The role gets a Let's Encrypt `shortlived` certificate with the P-384 key type from phase 1. The ACME client for IP certificates is a pinned lego release binary from the official GitHub releases (https://github.com/go-acme/lego/releases), on every supported distro (decided 2026-12-07):
   - Ansible and `setup-nginx-proxy-wss.sh` download the release tarball for the host's architecture, check its SHA-256 against the pinned value from the release's published checksums file, and install the binary into `/usr/local/bin`. The version and the checksums are variables. The release must be 4.35 or later, the first with IP identifiers and ACME profiles.
   - A checksum mismatch stops the run before anything is installed, and the node keeps working as it does today.
   - Hostname certificates stay on the distro certbot. There is no detection of a distro ACME client and no skip path: every gateway can get an IP certificate. Distro ACME clients were not enough: Ubuntu 26.04 and Debian 13 ship certbot 4.0.0, and only Debian 13 backports ship a capable lego.
3. The certificate's SANs are the public addresses the node announces (`--public-ips`, `ansible/nym-node/roles/nym/tasks/config.yml:23`). The role first requests one certificate for the IPv4 and IPv6 addresses. If that order fails, for example because the IPv6 challenge fails, it requests a certificate for the IPv4 address only. A shared IPv6 /64 can hit the 50-orders-per-week limit, which is another reason for the fallback. After an IPv4-only fallback the node still announces its IPv6 address, which the certificate does not cover. The run then fails with a message that names the uncovered address, and the node does not announce its WSS port (changed on 2026-12-08; the first version only printed a warning).
4. Renewal is safe for a 160-hour certificate:
   - A systemd timer from ansible runs `lego renew` with `--dynamic` (renew by a share of the lifetime, not a fixed 30 days) and ARI on, `--key-type ec384`, and `--renew-hook` to reload nginx. A plain `lego renew` renews on every run, because its default threshold is 30 days, and a daily timer would exceed 5 certificates per week.
5. Every node offers an IP certificate. A hostname certificate is an optional extra (decided 2026-12-07, after planning). nginx picks the certificate by SNI, and rustls sends no SNI for an IP address. So on the HTTPS port and on 9001 the IP certificate is on the `default_server` block, and the hostname certificate, when the node has a hostname, is on a `server_name <hostname>` block. A failed IP certificate request fails the run, as a failed hostname certificate does in phase 1. There is no setting to stay on `ws://` only.
6. Once the certificate exists and covers every announced address, the node announces its WSS port (`--announce-wss-port`), as hostname nodes do today. It announces no new field. No bond change is needed.
   - The operator rule: a node announces its addresses and has no certificate, or announces its addresses and has a certificate for all of them. A certificate for only some of them is the operator's error.
   - Where the tooling can check the rule, it fails: the ansible play fails the host at the end of the play and names the uncovered addresses, and `setup-nginx-proxy-wss.sh` prints the same error and exits non-zero before its handover exit code `3`. In both cases the node does not announce its WSS port.
   - The network monitor will penalise a gateway that breaks the rule (phase 4, item 10).
   - Changed on 2026-12-08: the first version of this item added two self-described fields, `wss_covered_ips` (the addresses the certificate covers) and `https_port` (from `nginx_https_port`), with nym-node flags, environment variables and config keys, and nym-api served them on new `/v4` skimmed routes. They are removed, because clients already have each gateway's announced `ip_addresses` and `wss_port`.
7. Clients build the WSS URL with `SocketAddr` for IP addresses, so IPv6 gets brackets. When a gateway announces `wss_port`, the client's primary listener is `wss://<announced ip>:<wss_port>`, on one announced address picked with the same IPv4/IPv6 preference rule as `ws_entry_address_no_tls`. The fallback is `wss://<hostname>:<wss_port>` when the gateway has a hostname, otherwise `ws://<ip>:<ws_port>`. A gateway that announces no `wss_port` keeps the listeners of today. rustls verifies the IP against the certificate's IP SAN. A gateway with a hostname that announces `wss_port` and has no IP certificate yet costs the client one failed TLS handshake on `wss://<ip>` before the hostname fallback, because rustls sends no SNI for an IP and nginx then serves the hostname certificate. This cost is accepted: it lasts only until the operator runs the phase 2 tooling (changed on 2026-12-08; the first version tried an IP only when the gateway listed it as covered).
8. The network monitor and nym-node-status-api reach gateways over `wss://<ip>` at the announced addresses and over `https://<ip>`, on port 443 and then 8443. They keep the hostname path for nodes that have one.

Acceptance:

- A gateway with no hostname on each supported distro (Ubuntu 22.04, 24.04 and 26.04, Debian 12 and 13) gets a trusted certificate, serves WSS on 9001 with a certificate that covers every announced address, and announces WSS.
- A lego download whose SHA-256 does not match the pinned value is not installed, and the node is left as it was.
- A client connects to that gateway over `wss://<ip>` with certificate validation on, for both IPv4 and IPv6 (`wss://[2001:db8::1]:9001`).
- A client connects to a gateway with a hostname over `wss://<ip>` when the gateway has an IP certificate, and over `wss://<hostname>` after one failed TLS handshake when it does not.
- On a gateway with a hostname, a TLS client that sends the hostname as SNI gets the hostname certificate, and a client that sends no SNI gets the IP certificate.
- When the IPv6 challenge fails, the gateway still gets an IPv4-only certificate, the run fails and names the IPv6 address, and the node does not announce WSS until the operator fixes port 80 on IPv6 or stops announcing the IPv6 address.
- The certificate renews without operator action across at least three renewal cycles, nginx serves each new certificate, and no renewal run hits a rate limit.

### Phase 3: Nym clients negotiate ML-KEM and P-384

Scope: `nym-http-api-client`, `nym-gateway-client`, `nym-client-core` and `nym-sdk` in this repository, plus the nym-vpn-client repository and nym-bridges (nym-bridges is moving into this repository).

1. All new native clients use aws-lc-rs as the rustls provider. The `tls-ring` feature and its defaults are removed. `ring` stays only where a dependency cannot change, such as `tendermint-rpc` (decided 2026-12-07).
2. Gateway connections (WSS through tungstenite) and REST calls through `nym-http-api-client` use rustls 0.23 on aws-lc-rs. rustls 0.21 and reqwest 0.11 come from `tendermint-rpc` 0.40.4 (through `cosmrs` and the `dkg-http-client` feature). That client talks to validators, not gateways, so it is out of scope for this work. Moving it is a separate project (builder's call, recorded here).
3. Clients use this key-exchange group order: `X25519MLKEM768`, then `SECP384R1` (decided 2026-12-07). rustls keeps groups on the `CryptoProvider`, so `nym-http-api-client` builds a Nym provider: the aws-lc-rs default provider with its `kx_groups` replaced by this list.
   - `rustls_client_config()` uses the Nym provider. This covers gateway WSS.
   - The reqwest builder (`common/http-api-client/src/lib.rs:864`) receives the same `ClientConfig` through `tls_backend_preconfigured`. This covers REST.
   - The process-wide default stays the unrestricted aws-lc-rs provider. Other rustls users in the process (hickory DoH and DoT, sqlx) keep their wide group list and do not fail against hosts without P-384.
   - `smoldvpn` and `nym-gateway-probe` install aws-lc-rs in place of `ring`. nym-node and nym-api drop `tls-ring`.
   - A gateway on OpenSSL 3.5 accepts the `X25519MLKEM768` key share in the first ClientHello.
   - X25519 is not in the list, so rustls sends no separate X25519 share (`rustls-0.23.46/src/client/hs.rs:298`). An OpenSSL 3.0 gateway answers with a HelloRetryRequest for `secp384r1`, which costs one round trip per new connection.
   - A host that supports neither group fails the handshake. The builder checks the hosts reached through `nym-http-api-client` (nym-api, nodes, any third-party endpoints) for `secp384r1` support.
4. wasm builds keep using the browser's TLS and are not affected.
5. The build check covers iOS, Android and Windows, with bindgen and cmake where aws-lc-sys has no pregenerated bindings, and NASM on Windows.

Acceptance:

- A Nym client negotiates `X25519MLKEM768` with a phase 1 gateway on OpenSSL 3.5.
- A Nym client negotiates `secp384r1` with a gateway on OpenSSL 3.0.
- nym-vpn-client and nym-bridges builds use aws-lc-rs and pass the same two checks.
- Gateway WSS and REST calls through `nym-http-api-client` both offer exactly `X25519MLKEM768` and `secp384r1`, checked with a packet capture or a test server.
- No Nym code installs `ring` as the process default. `tendermint-rpc` may still pull in `ring` and rustls 0.21.

### Phase 4: config score rewards wss-only and ML-KEM gateways

Scope: `common/nym-config-score`, the network-monitor-v3 orchestrator and agents (`nym-network-monitor-v3`), nym-api where it computes the config score, the ansible nym and nginx roles, nym-node config, the gateway's client WebSocket handling (`gateway/src/node/client_handling/websocket`), the operator docs and `scripts/nym-node-setup`.

Today `ConfigScoreCalculator` (`common/nym-config-score/src/lib.rs`) scores a node from its reported version, accepted terms, on-chain balance and feegrant status. It applies a soft penalty (`chain_interactions_penalty`) when the node cannot transact. This phase adds three more soft penalties for gateways, computed the same way.

1. **`ws://` penalty.** The monitor checks whether a gateway still accepts a plain WebSocket connection from the public internet on its announced `clients_ws_port`. A gateway that accepts one gets the penalty. A gateway that accepts only `wss://` does not. nginx still reaches nym-node on localhost, so closing the public port does not break WSS.
2. **ML-KEM penalty.** The monitor opens a TLS 1.3 connection to the gateway's REST API, on port 443 and then 8443, and to its WSS port (9001). It connects by hostname when the gateway has one, and otherwise by an announced IP address. For each connection, the client offers only `X25519MLKEM768`. A gateway that completes both handshakes passes. A gateway that fails either one, or that offers no TLS at all, gets the penalty.
3. `NodeConfigInputs` gains three fields that hold the results of these checks: `offers_plain_ws`, `negotiates_mlkem` and `uncovered_wss_address` (item 10). The probe results reach the calculator through the same path the orchestrator uses for balance and feegrant data (the capability cache). The calculator never contacts a node directly.
4. The three penalties apply only to nodes in a gateway role. Mixnodes do not serve clients over WebSocket.
5. The ansible nym role gets an opt-in setting that stops serving `ws://` to the public once the node serves a valid WSS certificate. The setting binds nym-node's `ws_bind_address` to `127.0.0.1:9000` and points the nginx WSS proxy at `127.0.0.1:9000`. This works on every host, including the hosts where NTM owns the firewall and UFW rules have no effect. The default stays public until phase 5. Closing the port cuts off old clients that reach this gateway over `ws://` (old clients ignore a WSS port on a gateway without a hostname), so the operator decides when to do it. The operator docs describe the same change for manual setups.
6. The penalties start at zero, so the monitor reports the new checks before they cost operators anything. Nym then raises them in announced steps. The `ws://` penalty stays at zero until enough clients run the phase 2 client release, because a gateway without a hostname that closes `ws://` earlier is unreachable for older clients.
7. Who gets which penalty:
   - Gateways on Ubuntu 22.04/24.04 or Debian 12 get the ML-KEM penalty until they upgrade.
   - A gateway without a hostname can get an IP certificate on every supported distro (phase 2), so no gateway gets the `ws://` penalty by necessity. A hostless gateway on Ubuntu 26.04 or Debian 13 that takes the IP certificate and closes public `ws://` gets neither penalty. On an older distro it gets the ML-KEM penalty only.
8. The network monitor keeps measuring a gateway that has closed public `ws://` (decided 2026-12-07):
   - The network-monitor-v3 agent dials the gateway's assigned IP address itself, with no resolver, as today. It then runs TLS over that TCP stream. The SNI and the certificate name are the gateway's hostname, or the assigned IP address for a gateway without a hostname. Certificate validation is on. A gateway that announces no WSS is measured over `ws://` as today, until phase 5.
   - nginx's WSS and HTTPS vhosts send the client address to nym-node in `X-Real-IP $remote_addr`. The WSS vhost gains this header; `X-Forwarded-For $remote_addr` stays. nym-node reads `X-Real-IP` and no other header.
   - nym-node uses the forwarded address as the connection's peer address only when the TCP peer is a loopback address. From any other peer it ignores the header, so a client that reaches the public `ws://` port cannot spoof an address. The function lives in `gateway/src/node/client_handling/websocket/listener.rs`, and the connection handler applies it to its `peer_address` during the WebSocket upgrade. Unit tests cover a loopback peer, a public peer that sends the header, an IPv4-mapped loopback peer, and a missing or invalid header.
   - This drops the agent's earlier property that no operator proxy sits in the measurement path (`nym-network-monitor-v3/nym-network-monitor-agent/src/mixnet/client_session/mod.rs:50-59`). nginx is now part of the measured path, as it is for every client. The gateway already identifies monitor sessions by on-chain identity, not by source IP (`gateway/src/node/client_handling/websocket/connection_handler/fresh.rs:476-491`), so the monitor exemption does not depend on the forwarded address.
   - For a gateway that announces WSS, the monitor uses `wss://` at every assigned address. An announced address that the certificate does not cover fails the run as a measurement (changed on 2026-12-08; the first version measured such an address over `ws://`).
9. Announced addresses match what clients and monitors can connect on (decided 2026-12-07). Every announced address must be covered by the certificate (changed on 2026-12-08). The ansible nym role refuses `ws_localhost_only` while an announced address is not covered by the IP certificate: the play fails with a message that names the uncovered address. `setup-nginx-proxy-wss.sh` and `nym-node-cli.py` make the same check for manual setups. The typical case is a hostless gateway whose IPv6 challenge failed, so its certificate covers IPv4 only while it still announces IPv6. Its operator fixes port 80 on IPv6 and runs again, or stops announcing the IPv6 address. Phase 2 already fails the setup in this case.
10. **Uncovered address penalty** (added on 2026-12-08). The monitor reads each gateway's announced `ip_addresses`, `hostname` and `wss_port` from the data it already fetches; it needs no new column for covered addresses or an HTTPS port. When a gateway announces `wss_port`, the monitor opens a TLS handshake to the WSS port on each announced address, with the address as the certificate name and validation on. If an address accepts the TCP connection and the handshake fails, the gateway breaks the operator rule of phase 2, item 6, and gets the penalty. An address that refuses the TCP connection gives no result, so a vantage point without IPv6 does not penalise an IPv6 address.

Acceptance:

- A hostless gateway on Debian 13 or Ubuntu 26.04, with an IP certificate that covers every announced address and port 9000 closed to the public, gets no penalty, and the network monitor still measures it as live, over `wss://`.
- A client that connects to the public `ws://` port and sends `X-Real-IP` does not change the peer address nym-node records.
- A gateway on Ubuntu 24.04 gets the ML-KEM penalty.
- A gateway that still accepts `ws://` on its public port gets the `ws://` penalty.
- A gateway that announces WSS and has a certificate for only some of its announced addresses gets the uncovered address penalty.
- With the three penalties at zero, every node's config score is the same as before this phase.
- The config-score breakdown (nym-api `/config-score-details` and the monitor's stored breakdown) shows the three new factors, so operators can see why their score changed.

### Phase 5: deprecate `ws://`

Scope: `common/topology`, the client gateway selection, nym-node, the ansible nym role and the operator docs.

1. Clients log a deprecation warning when they fall back to `ws://`. Until this phase, a client falls back to `ws://` only when it cannot open a TCP connection to the WSS port. A certificate validation failure makes the gateway unusable for that client, with no fallback, so an attacker who tampers with TLS cannot force a downgrade that way.
2. Gateway selection prefers gateways that announce WSS.
3. Once the network monitor shows that enough gateways announce WSS, clients stop using `ws://`. The ansible setting from phase 4 then binds `ws://` to localhost by default. nginx still reaches nym-node on localhost. The phase 4 check still applies under the new default: a gateway that announces an address its WSS certificate does not cover fails the play with the message that names the address, until the operator covers it, stops announcing it, or sets the listener public on purpose.

The coverage level and the dates for each step are decided when phase 2 is live.

## Upgrade paths

### Gateway operators

A gateway gets ML-KEM only from its distro, because nginx and OpenSSL are distro packages. The IP certificate does not depend on the distro. The ansible role detects the OpenSSL version and turns on the matching features.

```mermaid
flowchart TD
    old["Ubuntu 22.04 / 24.04 / 25.04, Debian 11 / 12<br/>OpenSSL below 3.5"]
    new["Ubuntu 26.04, Debian 13<br/>OpenSSL 3.5"]

    old -- "operator upgrades OS" --> new

    old --- fo["Today's key exchange<br/>P-384 certificate<br/>IP certificate (pinned lego), wss://ip"]
    new --- fn["ML-KEM key exchange<br/>P-384 certificate<br/>IP certificate (pinned lego), wss://ip"]
```

| Gateway OS | ML-KEM key exchange | P-384 certificate | IP certificate | Without a hostname, clients use |
|---|---|---|---|---|
| Ubuntu 22.04, 24.04, 25.04, Debian 11, 12 | No | Yes | Yes (pinned lego binary) | `wss://<ip>`. The ML-KEM penalty of phase 4 applies until the OS is upgraded |
| Ubuntu 26.04, Debian 13 | Yes | Yes | Yes (pinned lego binary) | `wss://<ip>` |

A gateway whose operator takes no certificate keeps `ws://` until phase 5 and then drops out of client selection.

### Client and gateway negotiation

Key-exchange group each pair negotiates once phases 1 and 3 have shipped. "Old client" means a Nym client built with `tls-ring`, which is every native client today.

| Client | Gateway on OpenSSL 3.0 | Gateway on OpenSSL 3.5 |
|---|---|---|
| Old Nym client (`ring`: X25519, P-256, P-384) | X25519, as today | X25519, as today |
| New Nym client (aws-lc-rs: X25519MLKEM768, P-384) | secp384r1, after one HelloRetryRequest | X25519MLKEM768 |
| Current Chrome, Firefox, Safari | X25519, as today | X25519MLKEM768 |
| A client that supports `X25519MLKEM768` but sends an X25519 share first | X25519, as today | X25519MLKEM768, after one HelloRetryRequest |

nginx terminates TLS on each gateway and proxies plain HTTP over localhost to nym-node: WSS on 9001 goes to nym-node on 9000, and HTTPS on 443 or 8443 goes to the nym-node HTTP API on 8080. Only the client-to-nginx hop crosses the network, so that hop is the one ML-KEM protects.

```mermaid
sequenceDiagram
    participant C as New Nym client<br/>(rustls, aws-lc-rs)
    box Gateway on Debian 13 / Ubuntu 26.04
        participant N5 as nginx<br/>(OpenSSL 3.5)
        participant M5 as nym-node
    end
    box Gateway on Ubuntu 22.04 / 24.04, Debian 12
        participant N0 as nginx<br/>(OpenSSL 3.0)
        participant M0 as nym-node
    end

    Note over C,N5: TLS 1.3 over the network
    C->>N5: ClientHello, groups [X25519MLKEM768, secp384r1], share X25519MLKEM768
    N5->>C: ServerHello, X25519MLKEM768, P-384 certificate
    C->>N5: wss://host:9001 upgrade (encrypted)
    Note over N5,M5: Plain HTTP on localhost
    N5->>M5: proxy to 127.0.0.1:9000 (WSS) or :8080 (REST)
    M5-->>N5: response
    N5-->>C: response (encrypted)

    Note over C,N0: TLS 1.3 over the network
    C->>N0: ClientHello, groups [X25519MLKEM768, secp384r1], share X25519MLKEM768
    N0->>C: HelloRetryRequest, secp384r1
    C->>N0: ClientHello, share secp384r1
    N0->>C: ServerHello, secp384r1, P-384 certificate
    C->>N0: wss://host:9001 upgrade (encrypted)
    Note over N0,M0: Plain HTTP on localhost
    N0->>M0: proxy to 127.0.0.1:9000 (WSS) or :8080 (REST)
    M0-->>N0: response
    N0-->>C: response (encrypted)
```

### Client connection order across the phases

A client holds two listeners for a gateway, `primary` and `fallback`, and tries them in that order. Until phase 5:

| Gateway | `primary` | `fallback` |
|---|---|---|
| Announces `wss_port` and has a hostname | `wss://<announced ip>:<wss_port>` | `wss://<hostname>:<wss_port>`, no `ws://` |
| Announces `wss_port`, has no hostname, or the client sets `no_hostname` | `wss://<announced ip>:<wss_port>` | `ws://<ip>:<ws_port>` |
| Announces no `wss_port` | as before phase 2: `ws://<ip>:<ws_port>` | as before phase 2 |

`<announced ip>` is one announced address, picked with the same IPv4/IPv6 preference as `ws://`; an IPv6 address has brackets. With `must_use_tls`, `fallback` is `wss://<hostname>:<wss_port>` if the gateway has a hostname, otherwise there is none. With `no_hostname` as well, the client uses the announced IP address only and rejects a gateway that announces no `wss_port`. Changed on 2026-12-08: the first version of this table keyed on "announces a covered IP address" and used the `wss_covered_ips` field, which is removed.

```mermaid
flowchart TD
    start([Client picks a gateway]) --> wssp{"Gateway announces<br/>a WSS port?"}
    wssp -- yes --> a1["Try wss://announced-ip:wss_port<br/>(IPv6 in brackets)"]
    wssp -- no --> fb
    a1 -- "fails" --> hn{"Has hostname?"}
    hn -- yes --> a2["Try wss://hostname:wss_port"]
    hn -- no --> fb{"Phase 5 done?"}
    fb -- "no" --> ws["ws://ip:ws_port"]
    fb -- "yes" --> skip["Gateway unusable, pick another"]
    a2 -- "fails" --> skip
    a1 -- ok --> done([Connected])
    a2 -- ok --> done
    ws --> done
```

## Left to the builder

- How the role detects the OpenSSL version that nginx links against. Note that on Ubuntu 22.04 the nginx binary is not always in the `nginx` package (see `mitigate_nginx2root.yml:420`).
- Whether nginx accepts the tuple list with spaces inside quotes, or needs it without spaces. The acceptance tests above must still pass.
- How the role reads the key type of the existing certificate before it decides to re-issue.
- The exact lego flags for an IP identifier, the `shortlived` profile, a P-384 key, an http-01 webroot, `--dynamic`, ARI and `--renew-hook`. The flags above come from lego master. The lego changelog lists IP SAN support from 4.11 and profiles from 4.22. Nobody has tested them yet.
- Which lego release to pin (4.35 or later), its SHA-256 values, and the asset names in the release.
- Test layout and how to run the acceptance checks against real distro images.
- How the phase 4 probes run: which monitor component makes the TLS and WebSocket connections, how often, and from how many vantage points (supplied during building). The ML-KEM probe needs its own rustls `ClientConfig` whose key-exchange groups contain only `X25519MLKEM768`. It connects by hostname when the gateway has one, and by IP otherwise.
- The penalty values and the dates of each increase (supplied during building).

## Decisions

All decided on 2026-12-07.

- nginx and OpenSSL are distro packages only. Nym builds and ships no specially linked nginx or OpenSSL, so ML-KEM needs Ubuntu 26.04 or Debian 13. Other tools may come from official upstream sources (revised 2026-12-07; the first version of this decision ruled out everything from outside the distro).
- Client group order: `X25519MLKEM768`, then `SECP384R1`.
- All new clients use aws-lc-rs. `ring` stays only in dependencies that cannot change. Phase 3 includes nym-vpn-client and nym-bridges.
- Client connection order: TLS by IP, then TLS by hostname. When a gateway announces `wss_port`, clients try one of its announced IP addresses first. A client holds two listeners; behind `wss://<ip>` the second one is `wss://<hostname>` when the gateway has a hostname, and `ws://<ip>` otherwise (changed on 2026-12-07 and on 2026-12-08; see "Changes after planning").
- Every node offers an IP certificate, and a hostname certificate is an optional extra. Decided on 2026-12-07, after planning; see "Changes after planning".
- Phase 2 IP certificates come from a pinned lego release binary from the official GitHub releases, verified against the release's published SHA-256 checksums and installed into `/usr/local/bin` by ansible and `setup-nginx-proxy-wss.sh`, on every supported distro. Hostname certificates stay on the distro certbot. Confirmed by the owner on 2026-12-07.
- Until phase 5, a client falls back to `ws://` with a warning only when it cannot connect to the WSS port. A certificate validation failure makes the gateway unusable for that client. Phase 5 removes the fallback.
- Gateways keep TLS 1.2 for old clients.
- The phase 1 server group list on OpenSSL 3.5 is the OpenSSL default with `SecP384r1MLKEM1024` and `MLKEM1024` added to the first tuple, so old clients negotiate what they negotiate today and PQ-capable clients get ML-KEM.
- One P-384 ECDSA certificate per name, no dual ECDSA and RSA setup.
- The validator RPC client (`tendermint-rpc`, rustls 0.21 and 0.22 on `ring`) is out of scope.
- The network monitor flags gateways whose WSS certificate does not validate.
- Phase 4: closing the public `ws://` port is an opt-in ansible setting until phase 5, so each operator chooses when to cut off old clients that reach the gateway over `ws://`. The setting binds the listener to localhost, so it does not depend on the firewall. The `ws://` penalty stays at zero until enough clients run the phase 2 client release.
- Phase 4: gateways on Ubuntu 22.04/24.04 and Debian 12 get the ML-KEM penalty until they upgrade. No gateway gets the `ws://` penalty by necessity, because every hostless gateway can get an IP certificate.
- Phase 4: the network-monitor-v3 agent measures gateways over `wss://`, through nginx. It dials the assigned IP address and validates the certificate against the hostname, or against the IP address. nginx sends `X-Real-IP`, and nym-node uses it as the peer address only when the TCP peer is a loopback address. The agent's "no operator proxy in the measurement path" property is given up.
- A gateway's announced addresses must match what clients and monitors can connect on (decided 2026-12-07). Changed on 2026-12-08: a gateway that announces `wss_port` must have a certificate that covers every address it announces. A certificate for only some of them is the operator's error: the tooling fails the setup and names the address, and the network monitor penalises it. The tooling also refuses `ws_localhost_only` while an announced address is not covered.
- Phase 4: the penalty values, the dates they rise, and which monitor component runs the probes are supplied during building.
- Gateways announce no list of covered addresses and no HTTPS port. Clients and monitors use the announced `ip_addresses`, `hostname` and `wss_port`. No nym-api route or type changes for phase 2. Decided on 2026-12-08; see "Changes after planning".

## Resolved questions

Both were open when the plans were first written. The owner resolved them on 2026-12-07.

- **Phase 2 ACME source.** Resolved: the ACME client may come from official upstream sources. Only specially linked nginx or OpenSSL packages stay ruled out. Phase 2 installs a pinned, checksum-verified lego release binary on every supported distro, so every hostless gateway can get an IP certificate. See phase 2, item 2.
- **Monitor liveness without public `ws://`.** Resolved: the network-monitor-v3 agent connects over `wss://` through nginx, and nym-node takes the client address from `X-Real-IP` when the TCP peer is a loopback address. See phase 4, item 8.

## Review changes

An independent review on 2026-12-07 led to these changes to the approved design:

- Phase 1 keeps the OpenSSL 3.5 default tuples and adds `SecP384r1MLKEM1024` and `MLKEM1024` to the first tuple. The earlier flat list was one tuple: it let a PQ-capable client end on X25519, and it removed X448, P-521 and ffdhe.
- Phase 1 re-issues RSA and P-256 certificates once with `--force-renewal`, and the certbot task no longer hides errors.
- Phase 2 adds a port 80 vhost for IP addresses, derives SANs from the announced addresses with an IPv4-only fallback, uses safe lego renewal settings, and announces the covered IPs and the HTTPS port in the self-description.
- Clients try an IP first only when the gateway lists it as covered, because rustls sends no SNI for an IP. IPv6 URLs use brackets.
- Phase 3 sets the client groups on a Nym `CryptoProvider` and passes it to both tungstenite and reqwest. It also removes the three places that install `ring` or enable `tls-ring` directly.
- Phase 4 keeps the `ws://` penalty at zero until enough clients run the phase 2 client release. It states that hostless Ubuntu 26.04 gateways get both penalties. Its opt-in setting binds `ws://` to localhost so it works on NTM-managed hosts.
- A certificate validation failure no longer falls back to `ws://`.
- Phases 2 and 4 include the operator docs and `scripts/nym-node-setup`.



## Changes after planning

Made on 2026-12-07, after the implementation plans and OpenSpec changes were first written:

- The distro-only rule now covers nginx and OpenSSL only. Phase 2 uses a pinned lego release binary from upstream on every distro. The detection of a distro ACME client, the certbot 5.4 path and the "skip and upgrade the distro" path are removed.
- IP certificates are possible on all 733 self-reported nodes' distros, not on at most 37.
- Phase 4: a hostless Ubuntu 26.04 gateway no longer gets both penalties by necessity.
- Phase 4 gains two work items: the monitor agent's `wss://` session, and the forwarded client address in nym-node with the `X-Real-IP` header in the WSS vhost. Both come before the setting that binds `ws://` to localhost.
- Announced addresses must match what clients and monitors can connect on. The tooling refuses to bind `ws://` to localhost while an announced address is not covered by the WSS certificate. This settles the case of a hostless gateway with an IPv4-only certificate and an announced IPv6 address.

Made on 2026-12-07, during the phase 2 build:

- Every node offers an IP certificate. A hostname certificate is an optional extra. This replaces the rule that a node with a hostname keeps its hostname certificate and gets no IP certificate. The ansible role and `setup-nginx-proxy-wss.sh` request the lego IP certificate on every node, and a node with a hostname also keeps its certbot hostname certificate. nginx serves the IP certificate from the `default_server` blocks and the hostname certificate from a `server_name <hostname>` block, on the HTTPS port and on 9001. Every node announced the addresses its certificate covers (removed on 2026-12-08, see below).
- `ip_cert_enabled: false` is no longer a way to stay on `ws://` only. A failed IP certificate request fails the run.
- A client with `must_use_tls` and `no_hostname` uses the IP address only.
- The network monitor uses only `wss://<ip>` for a gateway without a hostname, with no `ws://` fallback. An invalid certificate fails the test.
- Clients keep two listeners, `primary` and `fallback`, as before phase 2. The third slot and its storage column are removed. Behind `wss://<ip>`, the fallback is `wss://<hostname>` for a gateway with a hostname, so upgraded clients do not use `ws://` for it, and `ws://<ip>` for a gateway without a hostname or when the client sets `no_hostname`. See "Client connection order across the phases".

Changed on 2026-12-08, during the phase 2 build:

- The self-described fields `wss_covered_ips` and `https_port`, their `nym-node` flags (`--announce-wss-covered-ips`, `--announce-https-port`), environment variables and config keys, the nym-api `/v4/unstable/nym-nodes/skimmed` routes with `SkimmedNodeV3`, `BasicEntryInformationV2` and the `NymNodeDataV3` changes, the validator-client v4 fallback, and the topology field are removed. Clients already have each gateway's announced `ip_addresses` and `wss_port`.
- Operator rule: a node announces its addresses and has no certificate, or announces its addresses and has a certificate for all of them. A certificate for only some of them is the operator's error.
- Where the setup can check coverage and the certificate covers only some announced addresses, it fails: ansible fails the host in the `post_tasks` of `deploy.yml`, and `setup-nginx-proxy-wss.sh` exits non-zero before its handover exit code `3`. The node does not announce `wss_port` in that case. The earlier version only printed a warning.
- When a gateway announces `wss_port`, the client's primary listener is `wss://<announced ip>:<wss_port>`. A gateway with a hostname that has no IP certificate yet costs the client one failed TLS handshake before the hostname fallback. This is accepted for the transition.
- Phase 4 gains a third penalty, for an announced address that fails a validated `wss://` handshake while the gateway announces `wss_port`. The HTTPS probe tries 443, then 8443.
