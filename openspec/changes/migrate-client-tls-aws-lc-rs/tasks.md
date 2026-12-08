# Tasks: Migrate Client TLS to aws-lc-rs

Detail, files, tests and commands for each task are in [phase-3-client-aws-lc-rs.md](../../../docs/design/web-pki-mlkem/plans/phase-3-client-aws-lc-rs.md). The task numbers match the plan.

## 1. Provider and configurations

- [ ] 1.1 Task 1: The Nym `CryptoProvider` and the two client configurations
- [ ] 1.2 Task 2: reqwest and tungstenite both send the Nym group list

## 2. Hosts and manifests

- [ ] 2.1 Task 3: Check every host the client reaches for `secp384r1` or `X25519MLKEM768`
- [ ] 2.2 Task 4: Remove `tls-ring` from every manifest and the `ring` installers from the code

## 3. Checks

- [ ] 3.1 Task 5: Negotiation checks against real gateways
- [ ] 3.2 Task 6: Build check on iOS, Android and Windows

## 4. Documentation

- [ ] 4.1 Task 7: Operator explanation page for client TLS key exchange
- [ ] 4.2 Task 8: Operator changelog entry
- [ ] 4.3 Task 9: Rust SDK note on the TLS provider and build requirements
- [ ] 4.4 Task 10: Build and check the docs site

## 5. Other repositories

- [ ] 5.1 Work through the "Other repositories" checklist of the plan for nym-vpn-client and nym-bridges
