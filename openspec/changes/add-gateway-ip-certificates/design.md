# Design: Add IP Address Certificates for Gateways

The full design is [2026-12-07-gateway-pq-tls-design.md](../../../docs/design/web-pki-mlkem/2026-12-07-gateway-pq-tls-design.md), section "Phase 2". This file records the decisions for this change.

## Context

Operator distro mix (self-reported by 733 nodes): Ubuntu 24.04 460, Ubuntu 22.04 106, Ubuntu 26.04 90, Ubuntu 25.04 5, Debian 13 37, Debian 12 32, Debian 11 2, none reported 1. OpenSSL 3.5 or later (Ubuntu 26.04 and Debian 13) covers 127 nodes, 17.3%. IP certificates do not depend on the distro: a pinned lego release binary from upstream works on all of them.

So this change can reach every hostless gateway, whatever its distro.

## Decisions

- **A pinned lego release binary from upstream, on every distro.** The distro-only rule now covers nginx and OpenSSL only. Distro ACME clients cannot issue IP certificates on any Ubuntu release that operators run, and only Debian 13 backports ship a capable lego. One binary for all distros also means one code path and one set of flags to verify.
- **Verified before install.** The tooling compares the tarball's SHA-256 with a pinned value that the builder copies from the release's published checksums file. A mismatch stops the run before anything is installed. The version and the checksums are variables, so a new pin is a reviewed change.
- **Hostname certificates stay on the distro certbot.** They work today, and the certbot nginx plugin cannot issue IP certificates anyway.
- **Nym becomes responsible for moving the pin.** A lego security release needs a new pin in the role and the script. This is the cost of the decision.
- **`shortlived` profile, P-384 key, http-01 through a web root.** Let's Encrypt issues IP certificates only on that profile, and the certbot nginx plugin cannot issue them.
- **The acme-challenge location stays ahead of the landing-page proxy.** On WireGuard gateways the port 80 server block proxies to `127.0.0.1:8080` and does not redirect. The `location ^~ /.well-known/acme-challenge/` prefix match keeps http-01 working.
- **Announced addresses match reachable addresses.** After an IPv4-only fallback the IPv6 address stays announced and reachable over `ws://`. The run warns and names it. `add-gateway-tls-config-score` refuses to close public `ws://` while such an address exists.
- **Dual-stack first, IPv4 only as fallback.** An IPv6 challenge can fail, and a shared IPv6 /64 can reach the limit of 50 orders per week.
- **Renewal by share of lifetime.** A plain `lego renew` renews on every run, because its default threshold is 30 days and the certificate lives 160 hours. A daily timer would pass 5 certificates per week. The timer therefore uses `--dynamic` with ARI.
- **Covered addresses are announced.** rustls sends no SNI for an IP address, so nginx serves its default certificate. Without the `wss_covered_ips` signal a `wss://<ip>` attempt fails on every hostname gateway.
- **Both new fields live in `mixnet_websockets`.** nym-api and the monitor already fetch that section. No bond change.
- **New nym-api model and routes.** bincode is positional, so `BasicEntryInformation`, `SkimmedNodeV1` and `SkimmedNodeV2` are frozen. A new client falls back to the v2 routes when a nym-api has no `/v4` routes yet.
- **Two listener slots, as before.** `GatewayListeners` keeps `primary` and `fallback`. Behind `wss://<covered ip>`, `fallback` is `wss://<hostname>` when the gateway has a hostname, so an upgraded client does not use `ws://` for that gateway, and `ws://<ip>` when it has none. A third slot, `tls_fallback`, was built and removed on 2026-12-07: it needed a store migration and a third step in the connection code.
- **The node announces after the certificate exists.** The nym role runs before the nginx role, so a hostless node announces through a later task, never before nginx serves the certificate.
- **nym-node-status-api tries 443, then 8443.** It reads a frozen nym-api model and cannot see the announced HTTPS port.

## Risks

- The lego flags and the release asset names are not verified. The plan starts each with a verification step.
- A host that cannot reach github.com gets no lego binary. The run fails for that host and the node keeps `ws://`.
