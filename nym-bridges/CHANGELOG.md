
# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Changed

- **Breaking:** `nym-bridges-types` is merged into `nym-bridges` and is no longer published. Use `nym_bridges::types` instead; the `serde` and `utoipa` features move to `nym-bridges` unchanged

### Removed

- uniffi bindings: the `uniffi-bindings` feature and the `cdylib` crate type
- TypeScript bindings: the `typescript-bindings` feature and the `ts-rs` dependency

## [0.4.0] - 2026-11-23

Renamed from 0.3.2 to 0.4.0: this release has a breaking config change (`block`, below),
and this project bumps the minor version for breaking changes on 0.x releases (see 0.3.0).
Supersedes v0.3.2-rc.1 through rc.3 and v0.4.0-rc.1, all tagged under the wrong version or
as a pre-release and never published anywhere - same content otherwise, no changes below.

### Changed

- **Breaking config change:** `block` on the QUIC and TLS transports is now a plain IP address instead of a socket address (e.g. `block = "2a01::1234"`, no port). If you had `block` set with a port, drop it when upgrading - the old form will fail to parse. SSH gains the same `block` option, newly.
- QUIC now offers `h3` first (falling back to the legacy `hq-29` for clients that haven't upgraded), and TLS now negotiates a real-looking ALPN (`http/1.1` on the server, `h2`/`http/1.1` offered by the client) instead of none at all. The public `ALPN_QUIC_HTTP` constant is removed (it was unused outside this crate)
- `scripts/upgrade-nym-bridge.sh` takes `--tls-port`/`--ssh-port` instead of hardcoding 4443/4422, and now defaults to 443/2222 so the TLS and SSH transports blend in on networks that only allow standard ports out. Operators upgrading an already-added TLS/SSH transport keep their existing port - only a fresh add picks up the new default, so remember to also open 443/2222 in your cloud provider's firewall
- `scripts/upgrade-nym-bridge.sh` now only migrates the `block` field's old socket-address form on releases that actually expect a plain IP (0.4.0+), handles both TOML quote styles, and refreshes the published disguise-host SNI pool on every run

### Added

- SSH transport now enforces the `block` IP list and `connection_limit`, matching QUIC and TLS
- QUIC and TLS now compare the blocked IP after canonicalizing both sides, so a dual-stack listener reporting an IPv4 peer as an IPv4-mapped IPv6 address still matches a plain IPv4 `block` entry
- SSH presents a generic identification banner by default instead of the underlying library's own name and version
- TLS handshake failures are now logged with peer address and reason, matching QUIC and SSH
- QUIC and TLS now present a certificate named after the SNI a client sends (the node's identity pubkey, the legacy shared disguise host, or this node's current disguise host), instead of always naming the certificate after the raw pubkey - every client, however old its descriptor, still gets a name it already accepts

### Fixed

- Self-signed bridge certificates now carry a normal-looking ~1 year validity window instead of rcgen's default sentinel dates (1975-4096) - visible to anyone who completes a handshake (TLS 1.3 encrypts the certificate, so not to a purely passive observer)
- The forwarder's steady-state UDP-to-transport write and close are now cancellation-aware and bounded, so a caller that cancels and awaits the forwarder's `JoinHandle` to redial in place no longer risks hanging on a stalled write or close in that loop (the initial peer-establishing write is a separate path and is not yet covered by this)

## [0.3.1] - 2026-11-12

### Fixed

- The QUIC bridge server now applies the 60 s idle timeout the client already assumed. It ran on quinn's 30 s default, which won over the client's 60 s, so a device silent for 30 s lost its connection

### Changed

- Do not enable uniffi's `cli` feature. It linked `uniffi_bindgen` into the mobile libraries, whose leftover bytes differ between builds and break reproducible F-Droid builds (https://github.com/nymtech/nym-bridges/pull/108)

## [0.3.0] - 2026-10-28

### Added

- `transports_v2` in the client bridge descriptor lists every transport (QUIC, TLS, SSH, and later ones). Both lists drop transport types the client does not know instead of failing

### Fixed

- SSH bridge sockets now go through `on_socket_open` like QUIC and TLS, so Linux and Android clients mark (fwmark) or bypass them instead of routing them into the tunnel

### Changed (breaking)

- `transports` in the client bridge descriptor now carries QUIC only, because released apps up to 2026.12 fail the whole gateway list on any other transport type. Clients read `PersistedClientConfig::advertised()` (falls back to `transports` for older bridges)
- `PersistedClientConfig` has a new field, `transports_v2`; code constructing it needs to set it
- Operators: upgrade from 0.2.2 to this release before enabling TLS or SSH; 0.2.2 advertises them in `transports`, which breaks apps up to 2026.12
- Update uniffi to 0.32.2 (https://github.com/nymtech/nym-bridges/pull/96); the client must use the same uniffi version
- Update dependencies and fix manifest lints (https://github.com/nymtech/nym-bridges/pull/99)
- Keep `utoipa` on 5.x: 6.0 changes the `ToSchema` trait that `nym-bridges-types` implements, which breaks consumers still on utoipa 5 (node-status-api)

## [0.2.2] - 2026-09-25


### Added

- Add config refresh, service management changes, and port usage printing (https://github.com/nymtech/nym-bridges/pull/82)
- Add Testing for parallel connect in test-env (https://github.com/nymtech/nym-bridges/pull/78)
- Ability to race transports when establishing BridgeConn connection (https://github.com/nymtech/nym-bridges/pull/77)

### Changed

- Bumped dependency version patches


## [0.2.1] - 2026-08-25

### Added

- Added new ssh transport based on russh (https://github.com/nymtech/nym-bridges/pull/53)
- dependency version patches (https://github.com/nymtech/nym-bridges/pull/61)
- TLS transport usable from a unified BridgeConn object (https://github.com/nymtech/nym-bridges/pull/60)
- `utoipa` support for integration against nym-sdk and nym-smoldvpn

### Changed

- Changed license version from GPL_v3 to dual MIT & APACHE-2.0 (https://github.com/nymtech/nym-bridges/pull/63)
- attempt connection open to all addresses provided in a ClientConfig using happy eyeballs (https://github.com/nymtech/nym-bridges/pull/64)
- removed filter to ipv4 only from quic_plain transport (https://github.com/nymtech/nym-bridges/pull/64)
- expanded bridge-cfg to include management for ssh and tls transports (https://github.com/nymtech/nym-bridges/pull/68)

### Fixed

- Ensure `uniffi` alignment wit cargo-swift (https://github.com/nymtech/nym-bridges/pull/54)
- Library generation and naming for uniffi integration (https://github.com/nymtech/nym-bridges/pull/62)


## [0.2.0] Initial published version
