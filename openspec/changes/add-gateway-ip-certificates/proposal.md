# Add IP Address Certificates for Gateways

## Why

A gateway without a hostname has no certificate today, so clients reach it over plain `ws://`. Many operators have no domain name, because a domain often needs KYC or a payment card. Let's Encrypt now issues certificates for IP addresses. The approved design ([design](../../../docs/design/web-pki-mlkem/2026-12-07-gateway-pq-tls-design.md), phase 2) gives hostless gateways a trusted certificate and lets clients connect to them over `wss://<ip>`.

## What Changes

- The ansible nginx role and `setup-nginx-proxy-wss.sh` give every node an IP certificate, with or without a hostname. A hostname certificate is an optional extra. They add a default port 80 vhost for the node's IP addresses with its own web root. nginx serves the IP certificate from the `default_server` blocks and the hostname certificate from a `server_name <hostname>` block.
- They request a Let's Encrypt `shortlived` certificate (160 hours, P-384 key, http-01) for the node's public IP addresses, on every supported distro. The ACME client is a pinned lego release binary from the official GitHub releases (https://github.com/go-acme/lego/releases). The tooling checks its SHA-256 against the pinned value from the release's published checksums file and installs it into `/usr/local/bin`. The version and the checksums are variables. Hostname certificates stay on the distro certbot.
- The request covers IPv4 and IPv6 first, and falls back to IPv4 only.
- Renewal runs without operator action and stays inside the Let's Encrypt rate limits.
- nym-node announces two new self-described fields in `mixnet_websockets`: `wss_covered_ips` and `https_port`, set with `--announce-wss-covered-ips` and `--announce-https-port`.
- nym-api serves the new fields on new routes, `/v4/unstable/nym-nodes/skimmed` and `/v4/unstable/nym-nodes/skimmed/entry-gateways`, with a new model `SkimmedNodeV3`. The existing skimmed models and routes do not change.
- Clients build `wss://` candidates in this order: one covered IP address, then the hostname. IPv6 addresses get brackets. `GatewayListeners` keeps its two slots. Behind `wss://<covered ip>`, the fallback is `wss://<hostname>` for a gateway with a hostname and `ws://<ip>` for a gateway without one.
- nym-node-status-api tries `https://<ip>:8443` after `https://<ip>` and brackets IPv6 hosts.
- The operator docs gain an upgrade guide with "Manual steps" and "Ansible" tabs.

## Non-goals

- Transport TLS only. This change covers the TLS connection between a client and nginx on a gateway. Elliptic-curve cryptography in ed25519 identity keys, in Sphinx packet headers, in the client-gateway shared-key handshake and in Nyx signatures is out of scope.
- No custom nginx or OpenSSL build. Gateways use the distro packages.
- No ML-DSA or other post-quantum signatures or certificates.
- No change to the nym-bridge TLS listener on 443 or to the QUIC transport.
- No new on-chain bond fields.
- No ACME client from an unofficial source, and no install of a binary that fails its checksum.
- No change to how hostname certificates are issued. They stay on the distro certbot.
- No change to how a client falls back between listeners. `deprecate-gateway-plain-ws` changes that rule.

## Decision on the ACME source

An earlier version of the design allowed only distro-packaged ACME clients, which limited this change to Debian 13 with backports (at most 37 of 733 self-reported nodes). The owner resolved this on 2026-12-07: the ACME client may come from official upstream sources. Only specially linked nginx or OpenSSL packages stay ruled out. The pinned lego binary is the builder's call under that decision. Every gateway can now get an IP certificate, and there is no detection of a distro ACME client and no skip path.

## Capabilities

### New Capabilities

- `gateway-ip-certificates`: how the ansible roles and the manual setup script obtain, serve and renew an IP address certificate on every gateway, next to an optional hostname certificate.
- `gateway-tls-announcement`: the self-described fields that tell clients and monitors which addresses the WSS certificate covers and which port serves HTTPS, and how nym-api carries them.
- `client-gateway-transport`: how a client builds and orders the listener addresses of a gateway.

### Modified Capabilities

- `node-status-api-monitoring`: the candidate contact URLs gain `https://{ip}:8443` and brackets for IPv6 hosts.
- `network-monitor-five-hop-liveness`: a route session follows the client's new listener order, so it uses `wss://` where a default client does.

## Impact

- Code: `ansible/nym-node/roles/nginx`, `ansible/nym-node/roles/nym`, `scripts/nym-node-setup` (`setup-nginx-proxy-wss.sh`, `nym-node-install.sh`, `nym-node-cli.py`), `nym-node` and `nym-node-requests`, `nym-api` and `nym-api-requests`, `nym-validator-client`, `common/topology`, `common/client-libs/gateway-client`, `common/client-core` (with a gateways-storage migration), `nym-node-status-api`.
- APIs: two new optional fields in the nym-node `mixnet_websockets` response; two new nym-api routes under `/v4`; a new nullable column in the client's gateway store. Old nodes, old nym-api instances and old clients keep working.
- Scope beyond the design: the design's phase 2 scope does not list nym-api. Clients fetch skimmed nodes with bincode, which is positional, so the existing models cannot gain fields (`nym-api/nym-api-requests/src/models/described/type_translation.rs:139-142`). The new model and routes are required.
- Operators: port 80 must be reachable on every address in the certificate, and the host must reach github.com over HTTPS for the lego download. A new binary appears in `/usr/local/bin`, outside the package manager; the pinned version moves with the role and the script.
- Plan: [phase-2-ip-certificates.md](../../../docs/design/web-pki-mlkem/plans/phase-2-ip-certificates.md). Shared names: [plans/README.md](../../../docs/design/web-pki-mlkem/plans/README.md).
