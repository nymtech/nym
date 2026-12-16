# Add IP Address Certificates for Gateways

## Why

A gateway without a hostname has no certificate today, so clients reach it over plain `ws://`. Many operators have no domain name, because a domain often needs KYC or a payment card. Let's Encrypt now issues certificates for IP addresses. The approved design ([design](../../../docs/design/web-pki-mlkem/2026-12-07-gateway-pq-tls-design.md), phase 2) gives hostless gateways a trusted certificate and lets clients connect to them over `wss://<ip>`.

## What Changes

- The ansible nginx role and `setup-nginx-proxy-wss.sh` give every node an IP certificate, with or without a hostname. A hostname certificate is an optional extra. They add a default port 80 vhost for the node's IP addresses with its own web root. nginx serves the IP certificate from the `default_server` blocks and the hostname certificate from a `server_name <hostname>` block.
- They request a Let's Encrypt `shortlived` certificate (160 hours, P-384 key, http-01) for the node's public IP addresses, on every supported distro. The ACME client is a pinned lego release binary from the official GitHub releases (https://github.com/go-acme/lego/releases). The tooling checks its SHA-256 against the pinned value from the release's published checksums file and installs it into `/usr/local/bin`. The version and the checksums are variables; the pin is lego 5.9.0, used with the lego 5 command line. Hostname certificates stay on the distro certbot.
- The request covers IPv4 and IPv6 first, and falls back to IPv4 only.
- Renewal runs without operator action and stays inside the Let's Encrypt rate limits. The renewal unit, the ansible task and the script share the lock `/run/lock/lego.lock`.
- Once the certificate covers every announced address, the tooling announces the WSS port with `--announce-wss-port`. nym-node gains no new self-described field, and nym-api gains no new route or model (changed on 2026-12-08, see below).
- A node announces its IP addresses and has no certificate, or has a certificate for all of them. When the certificate covers only some of them, the ansible play and `setup-nginx-proxy-wss.sh` write the covered addresses back with `--public-ips`, do not announce the WSS port in that run, and fail with an error that names the uncovered addresses. Only these two announce WSS; `nym-node-install.sh` does not.
- Clients build one ordered list of up to six listeners for each gateway, selected by a new client setting `address family` (`IPv4 only` by default, `IPv4 and IPv6`, `IPv6 only`): `wss://` on the announced IP addresses, then `wss://<hostname>`, then the same entries over `ws://` during the transition. Any error moves to the next entry, and each entry has its own connect limit of 2 seconds by default, the same for every address family. IPv6 addresses get brackets. The wasm client uses the same list. At connect time the client builds the list from the gateway's current topology entry with the current settings. The stores keep the first entry in `gateway_listener` and the others in `fallback_listener`, separated by single spaces, with no new column (changed on 2026-12-08; the first version held two slots. Changed on 2026-12-10: the first build added a nullable column for entries 3 to 6).
- nym-node-status-api tries `https://<ip>:8443` before `https://<ip>`, because every node moves its node HTTPS site to 8443 (`add-gateway-pq-tls`), and brackets IPv6 hosts.
- The operator docs gain an upgrade guide with "Manual steps" and "Ansible" tabs.

## Non-goals

- Transport TLS only. This change covers the TLS connection between a client and nginx on a gateway. Elliptic-curve cryptography in ed25519 identity keys, in Sphinx packet headers, in the client-gateway shared-key handshake and in Nyx signatures is out of scope.
- No custom nginx or OpenSSL build. Gateways use the distro packages.
- No ML-DSA or other post-quantum signatures or certificates.
- No change to the nym-bridge TLS listener on 443 or to the QUIC transport.
- No new on-chain bond fields.
- No ACME client from an unofficial source, and no install of a binary that fails its checksum.
- No change to how hostname certificates are issued. They stay on the distro certbot.
- No removal of the `ws://` entries. `deprecate-gateway-plain-ws` removes them.

## Decision on the ACME source

An earlier version of the design allowed only distro-packaged ACME clients, which limited this change to Debian 13 with backports (at most 37 of 733 self-reported nodes). The owner resolved this on 2026-12-07: the ACME client may come from official upstream sources. Only specially linked nginx or OpenSSL packages stay ruled out. The pinned lego binary is the builder's call under that decision. Every gateway can now get an IP certificate, and there is no detection of a distro ACME client and no skip path.

## Decision on the announced fields

The first version of this change made nym-node announce two new fields, `wss_covered_ips` and `https_port`, and made nym-api serve them on new `/v4` skimmed routes. Changed on 2026-12-08: the owner removed both fields, the `/v4` routes and their models. Clients already have each gateway's announced IP addresses and WSS port. The operator rule makes the covered list redundant: a node with a certificate must have it for every announced address, the tooling fails when it does not, and the network monitor penalises a gateway whose announced address fails a validated `wss://` handshake. Monitors find the HTTPS port by trying 8443, then 443. A gateway with a hostname that has no IP certificate costs a new client one failed TLS handshake before `wss://<hostname>`. This lasts until the gateway has an IP address certificate, and the config score penalty is the lever.

## Decision on the listener order

Decided on 2026-12-08: IP address first, then hostname, in one ordered list for every client, set by the `address family` setting. The reasons: NymVPN mixnet mode sets `no_hostname(true)`, connects to `wss://<announced ip>` with the IP address certificate and makes no DNS query; the NymVPN firewall permits only the announced entry addresses; NymVPN fast mode uses only the LP registration endpoint once the authenticator is removed; and the target state is an IP address certificate on most gateways.

## Capabilities

### New Capabilities

- `gateway-ip-certificates`: how the ansible roles and the manual setup script obtain, serve and renew an IP address certificate on every gateway, next to an optional hostname certificate, and the rule that the certificate covers every announced address of a node that announces WSS.
- `client-gateway-transport`: how a client builds and orders the listener list of a gateway, the `address family` setting, and how the list is stored.

### Modified Capabilities

- `node-status-api-monitoring`: the candidate contact URLs gain `https://{ip}:8443` before `https://{ip}`, and brackets for IPv6 hosts.
- `network-monitor-five-hop-liveness`: a route session follows the client's new listener order, so it uses `wss://` where a default client does.

## Impact

- Code: `ansible/nym-node/playbooks/deploy.yml`, `ansible/nym-node/roles/nginx`, `ansible/nym-node/roles/nym`, `scripts/nym-node-setup` (`setup-nginx-proxy-wss.sh`, `nym-node-install.sh`, `nym-node-cli.py`), `common/topology`, `common/client-libs/gateway-client`, `common/client-core` and its gateway stores, the wasm client, the client configuration types and the SDK builder, `nym-registration-client`, `common/network-defaults`, `nym-node-status-api`.
- APIs: no new nym-node field and no new nym-api route or model. The client gateway store keeps its schema, and `fallback_listener` can hold more than one URL. A move back to an earlier client version is not supported. The client configuration gains the `address family` setting. Old nodes, old nym-api instances and old clients keep working. Released clients older than develop commit `508ca5bf9a` that set `must_use_tls` stop with `UnsupportedWssProtocol` on a gateway without a hostname that announces a WSS port; this is accepted, and the changelog names the minimum client versions.
- Operators: port 80 must be reachable on every address in the certificate, and the host must reach github.com over HTTPS for the lego download. A new binary appears in `/usr/local/bin`, outside the package manager; the pinned version moves with the role and the script.
- Plan: [phase-2-ip-certificates.md](../../../docs/design/web-pki-mlkem/plans/phase-2-ip-certificates.md). Shared names: [plans/README.md](../../../docs/design/web-pki-mlkem/plans/README.md).
