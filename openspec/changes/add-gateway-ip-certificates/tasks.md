# Tasks: Add IP Address Certificates for Gateways

Detail, files, tests and commands for each task are in [phase-2-ip-certificates.md](../../../docs/design/web-pki-mlkem/plans/phase-2-ip-certificates.md). The task numbers match the plan.

## 1. Ansible

- [x] 1.1 Task 1: Install the pinned lego release binary
- [x] 1.2 Task 2: Run the nginx role without a hostname, with a port 80 vhost for the IP addresses
- [x] 1.3 Task 3: IP certificate with lego, SAN fallback and renewal
- [x] 1.4 Task 4: lego in `setup-nginx-proxy-wss.sh`, and how to move the pin
- [x] 1.5 Task 5: Announce WSS once the certificate covers every announced address (changed on 2026-12-08: the WSS port only, and a certificate that leaves out an announced address fails the run)

## 2. nym-node and nym-api

Tasks 6, 7 and 8 (the nym-node fields `wss_covered_ips` and `https_port`, the nym-api `/v4` routes and the validator-client methods for them) were removed on 2026-12-08. nym-node and nym-api do not change in this change.

## 3. Clients and monitors

- [x] 3.1 Task 9: Topology builds the ordered listener list from the address family setting (changed on 2026-12-08: no covered list, no two slots)
- [x] 3.2 Task 10: `GatewayListeners` becomes an ordered list, with a connect loop, a timeout for each entry, the wasm path and storage (changed on 2026-12-08)
- [x] 3.3 Task 11: The `address family` setting, and clients use the list (changed on 2026-12-08: no v4 nodes; the network monitor TLS checks are in `add-gateway-tls-config-score`; the wasm client keeps `IPv4 only`, and its option comes in a follow-up change)
- [x] 3.4 Task 12: nym-node-status-api on 8443 then 443, docs and `scripts/nym-node-setup`

## 4. Manual setup and operator guide

- [x] 4.1 Task 13: Manual-setup scripts for hostless gateways, and the operator upgrade guide

## 5. Acceptance

- [ ] 5.1 Run the acceptance map of the plan, including three renewal cycles, on each supported distro
