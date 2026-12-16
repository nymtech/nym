# Tasks: Add Gateway TLS Penalties to the Config Score

Detail, files, tests and commands for each task are in [phase-4-config-score.md](../../../docs/design/web-pki-mlkem/plans/phase-4-config-score.md). The task numbers match the plan.

## 1. Scoring

- [ ] 1.1 Task 1: `nym-config-score` inputs and penalties (IP address certificate, ML-KEM, key type and plain `ws://`; hostname certificate recorded)

## 2. Orchestrator

- [ ] 2.1 Task 2: Orchestrator storage for probe targets, probe results and the breakdown
- [ ] 2.2 Task 3: The TLS checks, the sweep that runs them and the coverage share (the orchestrator runs them; the interval and vantage points are not decided)
- [ ] 2.3 Task 4: The materialiser applies the penalties and stores the factors

## 3. nym-api

- [ ] 3.1 Task 5: nym-api configuration, breakdown output and the probe results from the orchestrator

## 4. Operators

- [ ] 4.1 Task 9: nym-node takes the client address from a loopback proxy
- [ ] 4.2 Task 10: The monitor agent opens gateway sessions over `wss://`
- [ ] 4.3 Task 6: Ansible setting that binds `ws://` to localhost (after 4.1 and 4.2 are released)
- [ ] 4.4 Task 7: Docs and `scripts/nym-node-setup`
- [ ] 4.5 Task 8: `nym-node-cli.py` flag and the operator upgrade guide
- [ ] 4.6 Task 11: Explanation of the gateway TLS penalties
- [ ] 4.7 Task 12: Operator announcement of the penalty schedule
- [ ] 4.8 Task 13: Verify the operator docs

## 5. Acceptance

- [ ] 5.1 Run the acceptance map of the plan
