# Tasks: Add Post-Quantum TLS on Gateways

Detail, files, tests and commands for each task are in [phase-1-gateway-tls.md](../../../docs/design/web-pki-mlkem/plans/phase-1-gateway-tls.md). The task numbers match the plan.

## 1. Ansible nginx role

- [ ] 1.1 Task 1: Detect the OpenSSL version that nginx runs with
- [ ] 1.2 Task 2: ML-KEM tuples in the SSL snippet and the upgrade message
- [ ] 1.3 Task 3: P-384 certificate and visible certbot failures

## 2. Manual setup and docs

- [ ] 2.1 Task 4: `scripts/nym-node-setup` and the operator docs
- [ ] 2.2 Task 5: Operator upgrade guide

## 3. Acceptance

- [ ] 3.1 Run the acceptance map of the plan on Ubuntu 26.04, Debian 13, Ubuntu 24.04 and Debian 12
