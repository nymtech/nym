# client-tls-crypto-provider Spec Delta

## ADDED Requirements

### Requirement: Gateway and REST connections offer exactly X25519MLKEM768 and SECP384R1

Native Nym clients SHALL make gateway WSS connections and REST calls through `nym-http-api-client` with rustls on the aws-lc-rs provider returned by `nym_http_api_client::tls::nym_crypto_provider()`, whose key-exchange groups are exactly `X25519MLKEM768`, then `SECP384R1`. `rustls_client_config()` SHALL use that provider for gateway WSS. The reqwest client built in `nym-http-api-client` SHALL use `rustls_http_client_config()`, the same configuration with ALPN `h2` and `http/1.1`, through `tls_backend_preconfigured`. The ClientHello of both paths MUST list those two groups and no other, and MUST carry no separate X25519 key share.

#### Scenario: The WSS ClientHello lists the two groups
- **WHEN** a test server records the ClientHello of a gateway WSS connection
- **THEN** its supported groups are `X25519MLKEM768` and `secp384r1`, in that order, and nothing else

#### Scenario: The REST ClientHello lists the two groups
- **WHEN** a test server records the ClientHello of a request made through `nym-http-api-client`
- **THEN** its supported groups are `X25519MLKEM768` and `secp384r1`, in that order, and its ALPN list is `h2`, `http/1.1`

#### Scenario: A gateway on OpenSSL 3.5 negotiates ML-KEM
- **WHEN** a client connects to a gateway where nginx runs with OpenSSL 3.5
- **THEN** the negotiated group is `X25519MLKEM768`, with no HelloRetryRequest

#### Scenario: A gateway on OpenSSL 3.0 negotiates P-384
- **WHEN** a client connects to a gateway where nginx runs with OpenSSL 3.0
- **THEN** the server sends a HelloRetryRequest and the negotiated group is `secp384r1`

#### Scenario: A host with neither group fails
- **WHEN** a client connects through `nym-http-api-client` to a host that supports neither `X25519MLKEM768` nor `secp384r1`
- **THEN** the TLS handshake fails and no connection is made with another group

### Requirement: The process-wide default provider is the unrestricted aws-lc-rs provider

`install_default_crypto_provider()` SHALL install the aws-lc-rs default provider with its full group list as the process-wide default. Other rustls users in the process, such as the DNS resolver and sqlx, MUST keep that wide list. No Nym code MAY install `ring` as the process default.

#### Scenario: DNS over HTTPS keeps the wide group list
- **WHEN** the resolver connects to a DoH server that supports X25519 and not P-384
- **THEN** the connection succeeds

#### Scenario: No ring installer remains
- **WHEN** the repository is searched for `crypto::ring` provider installation in Nym code
- **THEN** there is no match outside dependencies that Nym does not control

### Requirement: The tls-ring feature does not exist

No manifest in the workspace SHALL define or enable a `tls-ring` feature on `nym-http-api-client`, `nym-gateway-client`, `nym-client-core` or `nym-sdk`, and no default feature set SHALL select the `ring` provider for rustls 0.23. The `tls-aws-lc-rs` feature name SHALL stay accepted. Dependencies that Nym cannot change, such as `tendermint-rpc` with rustls 0.21 and 0.22, MAY keep `ring`.

#### Scenario: A default build uses aws-lc-rs
- **WHEN** `nym-sdk` is built with default features
- **THEN** gateway WSS and REST connections use aws-lc-rs

#### Scenario: The feature is gone from the manifests
- **WHEN** the workspace manifests and CI workflows are searched for `tls-ring`
- **THEN** there is no match

### Requirement: Supported native targets build with aws-lc-rs

The client crates SHALL build for iOS, Android and Windows with aws-lc-rs, with bindgen and cmake where aws-lc-sys has no pregenerated bindings, and NASM on Windows. wasm builds SHALL keep the browser's TLS and MUST NOT compile aws-lc-rs.

#### Scenario: Mobile and Windows builds pass
- **WHEN** the build check of the plan runs for the iOS, Android and Windows targets
- **THEN** each build completes

#### Scenario: wasm is not affected
- **WHEN** `nym-client-wasm` is built for `wasm32-unknown-unknown`
- **THEN** the build completes and aws-lc-sys is not in its dependency graph

### Requirement: Hosts reached by clients are checked before release

Before release, a repeatable check SHALL confirm that every host the clients reach through `nym-http-api-client` (nym-api instances, nodes and third-party endpoints in the network defaults and environment files) supports `secp384r1` or `X25519MLKEM768`.

#### Scenario: An unsupported host is found before release
- **WHEN** the check runs against a host that supports only X25519 and P-256
- **THEN** the check names that host and fails
