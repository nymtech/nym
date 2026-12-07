# Design: Deprecate Plain ws:// Between Clients and Gateways

The full design is [2026-12-07-gateway-pq-tls-design.md](../../../docs/design/web-pki-mlkem/2026-12-07-gateway-pq-tls-design.md), section "Phase 5". This file records the decisions for this change.

## Context

Operator distro mix (self-reported by 733 nodes): Ubuntu 24.04 460, Ubuntu 22.04 106, Ubuntu 26.04 90, Ubuntu 25.04 5, Debian 13 37, Debian 12 32, Debian 11 2, none reported 1. OpenSSL 3.5 or later (Ubuntu 26.04 and Debian 13) covers 127 nodes, 17.3%. IP certificates do not depend on the distro: a pinned lego release binary from upstream works on all of them.

Every hostless gateway can get an IP certificate, on any supported distro. A gateway whose operator has not taken one keeps `ws://` as its only client path, and drops out for new clients when they stop using `ws://`. This is why the breaking steps wait for a measured WSS coverage level and are not tied to a release.

## Decisions

- **Fallback only when TCP cannot connect.** A refused, unreachable or timed-out connection, or a DNS failure, moves the client to the next listener. Anything after the TCP connection is open does not. An attacker who can tamper with TLS cannot then force a downgrade. The rule holds between every pair of listeners.
- **The fallback rule ships early.** It needs no WSS coverage, so it goes out with the client release of `add-gateway-ip-certificates`.
- **Warn on every `ws://` connection**, both on a fallback and for a gateway whose only listener is `ws://`.
- **Preference by filter.** When at least one gateway announces WSS, selection returns only those. When none does, it returns all, so a network with no WSS still works while `allow_plain_ws` is true. A gateway the user names is used as named.
- **A setting, not a removal.** `allow_plain_ws` keeps local and test networks working after the default changes.
- **A stored `ws://` registration is refused, not silently used.** The error names the address and tells the user to choose a gateway that announces WSS.
- **The uncovered-address check stays a failure under the new default.** Every announced address must be covered by the certificate. A gateway with an IPv4-only certificate and an announced IPv6 address fails its run until the operator covers the address or stops announcing it. A silent public listener would hide an inventory that announces an address clients cannot use.
- **The operator default flips with the client default.** The phase 4 guard stays: the listener moves to localhost only when nginx serves a valid WSS certificate.

## Network monitor liveness (resolved 2026-12-07)

The network-monitor-v3 agent measures gateways over `wss://` through nginx, as `add-gateway-tls-config-score` specifies. A gateway on the new default therefore keeps its liveness results. The default flip waits until that agent and a nym-node release that reads `X-Real-IP` are live.

## Open questions

- **Coverage level and dates.** Decided when `add-gateway-ip-certificates` is live. Supplied during building.
