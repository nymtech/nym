# Add Post-Quantum TLS on Gateways

## Why

An attacker who records gateway WSS (port 9001) and REST API (port 8443, or 443 on a node that has not moved) traffic today can decrypt it later if the key exchange falls to a quantum computer. Recent advisories also put classical 256-bit curves in doubt. The approved design ([design](../../../docs/design/web-pki-mlkem/2026-12-07-gateway-pq-tls-design.md), phase 1) makes gateways prefer ML-KEM key exchange where the distro's OpenSSL supports it, and moves every gateway certificate to ECDSA P-384.

Today the Nym SSL snippet sets no `ssl_ecdh_curve`, so nginx uses the OpenSSL default list. On OpenSSL 3.5 that list has `X25519MLKEM768` but does not require it ahead of a classical share for every client, and it omits the larger ML-KEM groups. Certbot issues RSA or P-256 keys, and the certbot task hides its errors.

## What Changes

- On hosts where nginx runs with OpenSSL 3.5 or later, the nginx role and `setup-nginx-proxy-wss.sh` set `ssl_ecdh_curve` in `/etc/nginx/snippets/nym-ssl-options.conf` to the tuple list the design pins. The first tuple holds only ML-KEM groups.
- On hosts below OpenSSL 3.5, `ssl_ecdh_curve` stays unset, as today, and the operator sees a message that the host has no post-quantum key exchange.
- Certbot requests an ECDSA P-384 key. A host with an RSA or P-256 certificate re-issues it once.
- A certbot failure is reported. The role no longer hides it.
- TLS 1.2 stays enabled.
- The node HTTPS site (landing page and node API) moves to port 8443 on every node, so it never conflicts with nym-bridge on 443 (decided 2026-12-08). The 443 opt-out (`nginx_https_port: 443`, `HTTPS_PORT=443`, `--https-port 443`) and the 443 handover between nginx and the bridge are removed. Port 80 redirects to `https://<host>:8443`.
- The operator docs gain an upgrade guide in the format of the bridges guide, with "Manual steps" and "Ansible" tabs.

## Non-goals

- Transport TLS only. This change covers the TLS connection between a client and nginx on a gateway. Elliptic-curve cryptography in ed25519 identity keys, in Sphinx packet headers, in the client-gateway shared-key handshake and in Nyx signatures is out of scope.
- No custom nginx or OpenSSL build. Gateways use the distro packages.
- No ML-DSA or other post-quantum signatures or certificates.
- No change to the nym-bridge TLS listener on 443 or to the QUIC transport.
- No new on-chain bond fields.
- No ML-KEM on hosts below OpenSSL 3.5. The operator upgrades the OS.

## Capabilities

### New Capabilities

- `gateway-web-tls`: how the ansible nginx role and the manual setup script configure TLS key-exchange groups and the certificate key type on a gateway, and how they report what the host cannot do.

### Modified Capabilities

<!-- none -->

## Impact

- Code: `ansible/nym-node/roles/nginx` (new `tasks/openssl.yml`, `tasks/certificate.yml`, the snippet template, defaults), `ansible/nym-node/playbooks/deploy.yml` (`post_tasks`), `ansible/nym-node/roles/nym/defaults/main.yml` (UFW 8443), `ansible/nym-node/roles/quic`, `scripts/nym-node-setup/setup-nginx-proxy-wss.sh`, `nym-node-cli.py`, `quic_bridge_deployment.sh`. No Rust code; the node-status-api scraper change for 8443 is in `add-gateway-ip-certificates`.
- APIs: none.
- Operators: one certificate re-issue per host. A node that serves HTTPS on 443 today (a mixnode or a gateway without WireGuard) moves it to 8443 and opens 8443 at its provider. Port 80 stays open for certbot and lego. Hosts on Ubuntu 26.04 or Debian 13 get ML-KEM after one run of the nginx role or the script. Other hosts get the P-384 certificate only.
- Plan: [phase-1-gateway-tls.md](../../../docs/design/web-pki-mlkem/plans/phase-1-gateway-tls.md).
