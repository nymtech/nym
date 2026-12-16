# Design: Add Post-Quantum TLS on Gateways

The full design is [2026-12-07-gateway-pq-tls-design.md](../../../docs/design/web-pki-mlkem/2026-12-07-gateway-pq-tls-design.md), section "Phase 1". This file records the decisions for this change.

## Context

Operator distro mix (self-reported by 733 nodes): Ubuntu 24.04 460, Ubuntu 22.04 106, Ubuntu 26.04 90, Ubuntu 25.04 5, Debian 13 37, Debian 12 32, Debian 11 2, none reported 1. OpenSSL 3.5 or later (Ubuntu 26.04 and Debian 13) covers 127 nodes, 17.3%. IP certificates do not depend on the distro: a pinned lego release binary from upstream works on all of them.

Ubuntu 25.04 ships OpenSSL 3.4 and Debian 11 ships OpenSSL 1.1.1. Both take the "leave `ssl_ecdh_curve` unset" path, together with Ubuntu 22.04, Ubuntu 24.04 and Debian 12. The rule is therefore a version comparison against 3.5, not a list of distro names.

## Decisions

- **Distro packages only.** Nym ships no nginx or OpenSSL build, because it would make Nym responsible for their security updates. The cost: 82.5% of nodes get no ML-KEM until the operator upgrades the OS.
- **Detect the OpenSSL that nginx runs with.** `nginx -V` reports "built with" and, when it differs, "running with". The role uses the "running with" version when present. nginx rejects a group name the linked OpenSSL does not know, so a wrong detection breaks `nginx -t`.
- **The first tuple holds only ML-KEM groups.** OpenSSL 3.5 works through tuples in order. A client that supports any group in the first tuple gets ML-KEM, with a HelloRetryRequest if it sent only a classical share. The other tuples are the OpenSSL 3.5 default, unchanged, so a client without ML-KEM negotiates what it negotiates today.
- **`?` prefix on every group.** OpenSSL ignores an unknown group with this prefix, which protects against a later OpenSSL that drops a group.
- **P-384 certificate on every host.** The key type does not depend on the OpenSSL version. One forced renewal per host, under the host's own ACME account, stays far from the Let's Encrypt rate limits.
- **Certbot failures are visible.** The role continues without a certificate, as today, so that WSS is not deployed without one, and reports the failure at the end of the play.
- **TLS 1.2 stays.** ML-KEM groups apply only to TLS 1.3. Old clients must still connect.
- **The node HTTPS site is on 8443 on every node** (decided 2026-12-08). nym-bridge holds 443 on WireGuard gateways. With one port on every node, nginx and the bridge never want the same port, so the 443 opt-out and the handover code (`BRIDGE_HOLDS_443`, the staged 443 vhosts, exit code 3, the role's "bridge holds 443" tasks, the `nym-node-cli.py` `rc == 3` branch, the `HTTPS_PORT=443` path of `quic_bridge_deployment.sh`) go. Cost: every node that serves HTTPS on 443 today moves, and each published `https://<hostname>/` link changes to `:8443`. Port 80 redirects to `https://$host:8443$request_uri`. Probes and the node-status-api scraper try 8443 first and keep 443 while nodes have not moved.

## Risks

- nginx quoting of a value with spaces and `/`. The plan starts with a verification step.
