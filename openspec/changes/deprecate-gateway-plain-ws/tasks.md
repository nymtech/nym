# Tasks: Deprecate Plain ws:// Between Clients and Gateways

Detail, files, tests and commands for each task are in [phase-5-ws-deprecation.md](../../../docs/design/web-pki-mlkem/plans/phase-5-ws-deprecation.md). The task numbers match the plan.

## 1. Client behaviour that needs no coverage decision

Task 1 (fall back only when TCP cannot connect) was removed on 2026-12-08: there is no TCP-only stage.

- [ ] 1.2 Task 2: Deprecation warning for `ws://`
- [ ] 1.3 Task 3: Gateway selection prefers gateways that announce WSS

## 2. Gates

- [ ] 2.1 Confirm the coverage condition: 80% or more of entry gateways pass the IP address certificate check for 4 weeks in a row, and the changelog has announced the dates (blocks 3.1 and 3.2)
- [ ] 2.2 Confirm that tasks 9 and 10 of `add-gateway-tls-config-score` are live (blocks 3.2)

## 3. Breaking steps

- [ ] 3.1 Task 4: Clients stop using `ws://`
- [ ] 3.2 Task 5: `ws://` on localhost by default in ansible and the setup scripts
- [ ] 3.3 Task 6: Operator upgrade guide and docs

## 4. Acceptance

- [ ] 4.1 Run the acceptance map of the plan
