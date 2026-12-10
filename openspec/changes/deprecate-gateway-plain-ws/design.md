# Design: Deprecate Plain ws:// Between Clients and Gateways

The full design is [2026-12-07-gateway-pq-tls-design.md](../../../docs/design/web-pki-mlkem/2026-12-07-gateway-pq-tls-design.md), section "Phase 5". This file records the decisions for this change.

## Context

Operator distro mix (self-reported by 733 nodes): Ubuntu 24.04 460, Ubuntu 22.04 106, Ubuntu 26.04 90, Ubuntu 25.04 5, Debian 13 37, Debian 12 32, Debian 11 2, none reported 1. OpenSSL 3.5 or later (Ubuntu 26.04 and Debian 13) covers 127 nodes, 17.3%. IP certificates do not depend on the distro: a pinned lego release binary from upstream works on all of them.

Every hostless gateway can get an IP certificate, on any supported distro. A gateway whose operator has not taken one keeps `ws://` as its only client path, and drops out for new clients when they stop using `ws://`. This is why the breaking steps wait for a measured coverage level and are not tied to a release.

## Decisions

- **Two states, no TCP-only stage** (decided 2026-12-08). During the transition a client goes to the next entry of its list after any error, TLS or TCP, and the `ws://` entries come after all `wss://` entries. So during the transition an attacker who blocks TCP to the WSS port or tampers with TLS gets a `ws://` connection, as with clients today; the warning on each `ws://` connection is the signal. Phase 5 removes the `ws://` entries, which ends that downgrade. A step from `wss://<ip>` to `wss://<hostname>` after a TLS failure stays, because it is not a downgrade. A rule that allows `ws://` only after a TCP failure is not needed once the gateways serve `wss://<ip>`, so there is no such stage, and nothing of it ships early. A consent prompt does not fit: most clients run without a user.
- **The coverage condition** (decided 2026-12-08). Phase 5 starts when 80% or more of entry gateways pass the IP address certificate check on every announced IP address for 4 weeks in a row. The measure is the check result that the orchestrator reports, not the number of gateways that announce WSS.
- **WSS is required in phase 5.** A gateway without a WSS port cannot be an entry gateway after the breaking step. Before that it takes the main penalty of `add-gateway-tls-config-score`.
- **NymVPN requires a minimum network version** once `ws://` and the authenticator are both removed. There is no gate on NymVPN app versions. The check is built in the nym-vpn-client repository.
- **Warn on every `ws://` connection**, both on a fallback and for a gateway whose only listener is `ws://`.
- **Preference by filter.** When at least one gateway announces WSS, selection returns only those. When none does, it returns all, so a network with no WSS still works while `allow_plain_ws` is true. A gateway the user names is used as named.
- **A setting, not a removal.** `allow_plain_ws` keeps local and test networks working after the default changes.
- **A stored `ws://` registration is not used over `ws://`.** The client builds its connect list from the topology at start, so it moves to `wss://` when the gateway now announces WSS. Otherwise the start fails with `NoUsableListener`, which names the gateway (changed on 2026-12-10: the first version had a separate error that named the address).
- **The uncovered-address check stays a failure under the new default.** Every announced address must be covered by the certificate. A gateway with an IPv4-only certificate and an announced IPv6 address fails its run until the operator covers the address or stops announcing it. A silent public listener would hide an inventory that announces an address clients cannot use.
- **The operator default flips with the client default.** The phase 4 guard stays: the listener moves to localhost only when nginx serves a valid WSS certificate.
- **Firewall changes follow the listener address.** The role, `nym-node-cli.py` and the Network Tunnel Manager close `tcp/9000` only when `nym-node` listens on `127.0.0.1:9000`. The Network Tunnel Manager sets the INPUT policy to DROP, so an unconditional removal would block a gateway that keeps a public listener.

## Network monitor liveness (resolved 2026-12-07)

The network-monitor-v3 agent measures gateways over `wss://` through nginx, as `add-gateway-tls-config-score` specifies. A gateway on the new default therefore keeps its liveness results. The default flip waits until that agent and a nym-node release that reads `X-Real-IP` are live.

## Open questions

- **Dates.** The dates of the breaking steps are not set; the changelog announces them. The coverage condition is decided (above).
