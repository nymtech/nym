# Tasks: Add IP Address Certificates for Gateways

Detail, files, tests and commands for each task are in [phase-2-ip-certificates.md](../../../docs/design/web-pki-mlkem/plans/phase-2-ip-certificates.md). The task numbers match the plan.

## 1. Ansible

- [ ] 1.1 Task 1: Install the pinned lego release binary
- [ ] 1.2 Task 2: Run the nginx role without a hostname, with a port 80 vhost for the IP addresses
- [ ] 1.3 Task 3: IP certificate with lego, SAN fallback and renewal
- [ ] 1.4 Task 4: lego in `setup-nginx-proxy-wss.sh`, and how to move the pin
- [ ] 1.5 Task 5: Announce WSS, the covered addresses and the HTTPS port

## 2. nym-node and nym-api

- [ ] 2.1 Task 6: nym-node announces `wss_covered_ips` and `https_port`
- [ ] 2.2 Task 7: nym-api carries the fields and serves `SkimmedNodeV3` on `/v4`
- [ ] 2.3 Task 8: validator-client methods for the v4 routes

## 3. Clients and monitors

- [ ] 3.1 Task 9: Topology builds `wss://` candidates with covered IPs
- [ ] 3.2 Task 10: `GatewayListeners` gains `tls_fallback`, and the client tries the candidates in order
- [ ] 3.3 Task 11: Clients and monitors use the v4 nodes and the new listeners
- [ ] 3.4 Task 12: nym-node-status-api, docs and `scripts/nym-node-setup`

## 4. Manual setup and operator guide

- [ ] 4.1 Task 13: Manual-setup scripts for hostless gateways, and the operator upgrade guide

## 5. Acceptance

- [ ] 5.1 Run the acceptance map of the plan, including three renewal cycles, on each supported distro
