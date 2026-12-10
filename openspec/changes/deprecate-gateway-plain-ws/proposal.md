# Deprecate Plain ws:// Between Clients and Gateways

## Why

While a client accepts plain `ws://`, an attacker who blocks or tampers with a gateway's WSS port can push the client to a connection with no TLS. The mixnet packets inside keep their own layered encryption, but the transport does not. The approved design ([design](../../../docs/design/web-pki-mlkem/2026-12-07-gateway-pq-tls-design.md), phase 5) removes that path in steps, once every gateway can have a certificate (`add-gateway-ip-certificates`) and clients negotiate strong key exchange (`migrate-client-tls-aws-lc-rs`).

## What Changes

- Two states only (decided 2026-12-08). During the transition a client goes to the next entry of its listener list after any error, and the `ws://` entries come after all `wss://` entries. Phase 5 removes the `ws://` entries. There is no stage in which a client uses `ws://` only after a TCP failure; the first version of this change had one and shipped it early, and both are removed.
- A client logs a deprecation warning each time it connects over `ws://`.
- Gateway selection prefers gateways that announce WSS: when any exists, the client chooses among those only.
- **BREAKING**, when 80% or more of entry gateways pass the IP address certificate check of `add-gateway-tls-config-score` on every announced IP address for 4 weeks in a row, at a date that the changelog announces: clients stop using `ws://`, and a gateway that announces no WSS port cannot be an entry gateway. The default of the client setting `allow_plain_ws` becomes `false`; setting it to true turns `ws://` back on for local and test networks. It applies to registration, to the connect list at start and to key refresh. A stored registration whose gateway announces no WSS port is refused with `ClientCoreError::NoUsableListener`.
- **BREAKING** for operators, at the same date: `ws_localhost_only` defaults to `true` in ansible, `WS_LOCALHOST_ONLY` and `--ws-localhost-only` default to on in the scripts (`--public-ws` turns it off), and the firewall rules for `tcp/9000` are removed from the role, `nym-node-cli.py` and the Network Tunnel Manager only on a gateway whose listener is on `127.0.0.1:9000`. A gateway that keeps a public listener (no certificate, or `--public-ws`, `ws_localhost_only: false`) keeps its `tcp/9000` rule.
- The operator docs gain an upgrade guide with "Manual steps" and "Ansible" tabs.

- When `ws://` and the authenticator are both removed from NymVPN, NymVPN requires a minimum network version. The check is built in the nym-vpn-client repository. There is no gate on NymVPN app versions.

The coverage condition that starts the breaking steps is decided (above). At more than 50% coverage, NymVPN mixnet mode can rely on `wss://<ip>`. The dates of the breaking steps are not set; the changelog announces them.

## Non-goals

- Transport TLS only. This change covers the TLS connection between a client and nginx on a gateway. Elliptic-curve cryptography in ed25519 identity keys, in Sphinx packet headers, in the client-gateway shared-key handshake and in Nyx signatures is out of scope.
- No custom nginx or OpenSSL build. Gateways use the distro packages.
- No ML-DSA or other post-quantum signatures or certificates.
- No change to the nym-bridge TLS listener on 443 or to the QUIC transport.
- No new on-chain bond fields.
- No removal of the plain listener from nym-node. nginx still reaches it on `127.0.0.1:9000`.
- No change for a gateway the user names explicitly, other than the `ws://` rules above.

## Network monitor liveness (resolved)

The network monitor measured gateways over plain `ws://` only, which this change would close on every gateway that has a certificate. The owner resolved this on 2026-12-07 in `add-gateway-tls-config-score`: the network-monitor-v3 agent connects over `wss://` through nginx, and nym-node takes the client address from `X-Real-IP` when the TCP peer is a loopback address. The default flip of `ws_localhost_only` MUST NOT be released before those two parts are live.

The announced-address rule of `add-gateway-tls-config-score` stays in force under the new default: a hostless gateway that announces an address its WSS certificate does not cover is refused a localhost-only listener, and its run fails with a message that names the address.


## Capabilities

### New Capabilities

<!-- none -->

### Modified Capabilities

- `client-gateway-transport` (created by `add-gateway-ip-certificates`): the two states of the listener list, the deprecation warning, the selection preference, and the end of `ws://` use.
- `gateway-plain-ws-listener` (created by `add-gateway-tls-config-score`): the default changes from public to localhost.

## Impact

- Code: `common/client-libs/gateway-client` (`websockets.rs`, the warning), `common/client-core` (`init/helpers.rs`, `init/types.rs`, `init/mod.rs`, `base_client`), `nym-client-core-config-types`, the SDK, the wasm client, `nym-registration-client`, `ansible/nym-node/roles/nym`, `scripts/nym-node-setup` (`nym-node-install.sh`, `nym-node-cli.py`, `network-tunnel-manager.sh`).
- APIs: a new client configuration field `allow_plain_ws` with a default. No new error variant.
- Clients: after the breaking step a client cannot use a gateway that has no WSS, unless `allow_plain_ws` is set. NymVPN releases built before the phase 2 client have no `wss://` path and need the existing app update policy.
- Operators: a gateway without a certificate keeps its public listener, and new clients stop choosing it. Every hostless gateway can get an IP certificate (`add-gateway-ip-certificates`), so a gateway drops out only when its operator takes no certificate.
- Depends on: `add-gateway-ip-certificates`, `migrate-client-tls-aws-lc-rs`, `add-gateway-tls-config-score`.
- Plan: [phase-5-ws-deprecation.md](../../../docs/design/web-pki-mlkem/plans/phase-5-ws-deprecation.md).
