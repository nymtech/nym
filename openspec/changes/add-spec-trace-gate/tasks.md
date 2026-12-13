Sections 1, 2, 3 and 6 come first. Sections 4, 5 and 7 come in later pull requests.

## 1. Check what the gate fails on

- [x] 1.1 With Tracey 1.4.0, on a scratch branch: add a marker that names an unknown id, and a requirement with no marker. Run `tracey query validate --deny warnings`. Record which of the two fails the run, in `design.md` T2. Also check what version Tracey gives a marker with no `+N`: `tracey.mts` reads it as version 1, so a marker with no version fails after the spec moves to `+2`. (A person runs this task: Tracey is not in the sandbox, and on 2026-11-09 the sandbox could not download the release.) Done 2026-11-10: the uncovered requirements pass, the unknown id fails, and Tracey reads a marker with no version as version 1. `design.md` T2 has the results.
- [x] 1.2 If an uncovered requirement fails the run and no Tracey setting separates the two, write a reader of our own as the gate. Not needed: task 1.1 shows that Tracey separates the two.

## 2. The markers as the only code links

- [x] 2.1 `coverage.mts` takes the code and the tests of each requirement with a Tracey id from `tracey query --json rule <id>`. Done 2026-11-10. The same work deletes the spike `tracey.mts`, which read the markers a second time.
- [x] 2.2 Remove the code entries from `openspec/changes/add-mixnet-core-specs/edges.proposed.json`. Keep the threat-model entries. Done 2026-11-09: 64 edges to 14.
- [x] 2.3 The records check fails on a hand-written `realises` edge from code to a requirement in the scope. Done 2026-11-09. The trial copy shows the error for an old hand edge.

## 3. The config and the gate

- [x] 3.1 `.config/tracey/config.styx`: the three core specs with the code paths of T3, including `gateway/**`. Done 2026-11-09. Tasks 4.2 and 5.3 add the SDK and Network Monitor V3 paths.
- [x] 3.2 `.github/workflows/ci-spec-trace.yml`, as in T6, with Tracey 1.4.0 and its SHA-256. Written 2026-11-10. The first runs on GitHub showed that the canary must run before the gate (T8).
- [x] 3.3 The canary of T8: the CI job plants an unknown id in its checkout and expects Tracey to fail and name it. Done 2026-11-10. Task 1.1 run 2 is the same check by hand. The canary also plants a requirement with no marker and one with no `r[id]` line, and expects the gaps script to name both.
- [ ] 3.4 Ask a repository admin to make `ci-spec-trace` a required check on `develop`.
- [x] 3.5 `tools/internal/spec-trace-gaps.sh` lists each gap of T2, including a requirement block with no `r[id]` line. The gaps step, the canary and lefthook run it.

## 4. The SDK spec

- [x] 4.1 Add an `r[sdk.<name>]` line to each of the 12 requirements in `openspec/specs/sdk-mixnet-stream/spec.md`. Run `openspec validate --specs --strict`. Done 2026-12-10.
- [x] 4.2 Add the spec to the config with `sdk/rust/nym-sdk/**`. Done 2026-12-10.
- [x] 4.3 Add `impl` markers in `sdk/rust/nym-sdk`, and `verify` markers on the tests that check a requirement. 2026-12-10: all 12 have an `impl` marker and a `verify` marker. Three new tests are witnesses for `sdk.open-ack`, `sdk.keepalive-surbs` and `sdk.keepalive-timing`. `sdk.liveness-docs` has a content test: it checks that `ARCHITECTURE.md` keeps the phrases of the liveness model, not that the text is correct. Weak witnesses: the `sdk.keepalive-timing` test checks the constants, not that the router uses them. The `sdk.wait-established` tests drive the watch, not `wait_established`. No test checks the nonce echo of `sdk.pong-registered`. On 2026-12-10 the text of `sdk.arm-on-proof` changed to match the code: a `Pong` never arms a stream, because `on_pong` needs an outstanding nonce.

## 5. The Network Monitor V3 specs

- [x] 5.1 Add id lines to `nym-network-monitor` (46), `network-monitor-config-score` (9) and `network-monitor-epoch-performance` (12), with the prefixes of T5. Done 2026-12-10.
- [x] 5.2 Write the `## Purpose` of `network-monitor-config-score` and `network-monitor-epoch-performance`, which are still placeholders and fail strict validation. Done 2026-12-10.
- [x] 5.3 Add the three specs to the config with the paths of T3. Done 2026-12-10.
- [ ] 5.4 Add `impl` and `verify` markers in `nym-network-monitor-v3`, and in the other paths of T3. 2026-12-11: all 67 have an `impl` marker, and 59 have a `verify` marker. Six new tests are witnesses for `nmv3.epoch.window-config`, `nmv3.telemetry-required-rate`, `nmv3.telemetry-stall`, `nmv3.gateway-ws`, `nmv3.http-surfaces` with `nmv3.agent-auth`, and `nmv3.epoch.boundaries`. The `nmv3.epoch.boundaries` test is partial: it shows that a pass with no interval reading materialises nothing, but no test can show that code never uses the wall clock. This PR adds tests and comments only, and changes no production code. The 8 gaps in 5.6 need more than that, so we report them to the owners. No requirement is exempt.
- [ ] 5.5 Finding, for the spec owner and the code owner to resolve: `nmv3.score.version-freshness` says the config score MUST be zero when the node does not run the `nym-node` binary. The code does not apply this rule. `NodeConfigInputs` in `common/nym-config-score` has no binary field, so `score()` cannot apply it, and the orchestrator writes `runs_nym_node_binary: true` for each node (comment: "every bonded node runs nym-node; the field stays for wire compat"). No witness test has a node with another binary, so the tests pass. Found 2026-12-10 while the markers were placed. Either the spec drops the rule or the code applies it again.
- [ ] 5.6 Report the 8 requirements that no test checks, for the code owners. Each row says what a test needs, why the code does not allow it now, and whether the gap shows a problem. "Test-only route" means a test can reach the requirement with no production change. Nobody has written those tests yet. Found 2026-12-11.
- [ ] 5.7 Finding, for the spec owner and the code owner to resolve: `nmv3.score.shared-logic` says that a difference between the orchestrator's config score and the nym-api score points to a difference in data, never to a difference in scoring. Both systems call one `ConfigScoreCalculator`, but each system sets the minimum balance and the penalty that the calculator uses from its own configuration. In nym-api, `NodeStatusAPIDebug::DEFAULT_MINIMUM_ON_CHAIN_BALANCE` is `1_000000` and `DEFAULT_CHAIN_INTERACTIONS_PENALTY` is `0.2`. In the orchestrator, the CLI defaults are `1000000unym` and `0.2`. The defaults are equal now, but no code keeps them equal. If an operator changes one value, the two systems give different scores for the same data. Either the spec names these two values as inputs that must match, or one source (`common/nym-config-score` or a contract) supplies them to both systems. Found 2026-12-11.

| Requirement | What a test needs | Why the code does not allow a test now | Does the gap show a problem? |
|---|---|---|---|
| `nmv3.api-ingest-checks` | A test constructor for `NetworkMonitorsCache` that sets the authorised keys, or a trait over the chain read. Then a request through the handler with `build_app_state` and `TestServer`, as `src/node_families/tests.rs` does. Test-only route for step 1 (staleness) only, because it runs before the cache read. | Step 2 reads the authorised set from the chain through `ChainSharedCacheWithTtl`, which has no setter. Steps 3 to 6 run only after step 2 passes. | Yes. The signer, replay and signature checks on the stress ingest path have no test, and a test cannot reach them without a production change. |
| `nmv3.api-entry-validation` | The same seam as above, or a move of the per-entry `[0.0, 1.0]` filter into its own function. Test-only route for the insert-or-ignore part: call `insert_nym_node_stress_testing_results` twice in a storage test. The liveness table has this test, and the stress table does not. | The filter runs inside the handler, after step 2. | Yes, for the same reason as `nmv3.api-ingest-checks`. |
| `nmv3.startup-gates` | A fake chain for the balance, contract, performance and identity-key gates, and a fake nym-api for the self-check. Test-only route for the retry budget only: call `await_chain_authorisation` with a closure that returns `Ok(None)`, and with one that returns `NoContractAddressAvailable`. | `new()` builds a concrete `SigningClient` over HTTP RPC. No trait or argument lets a test replace it. | No behaviour problem found. No test checks the order of the gates or that startup stops on a failure. |
| `nmv3.orchestrator-tasks` | An integration harness: a fake chain, or a trait over the client, so that `run()` can rebuild the agent set. Then a check that the seven tasks start. | `run()` reads the agents from the contract through the concrete client before it starts any task. | No behaviour problem found. This is a wiring rule, and the repository has no integration test for the orchestrator. |
| `nmv3.agent-one-shot` | A local fake orchestrator HTTP server, which adds a dev-dependency such as `axum`. Test-only route for the empty assignment. The non-empty path also needs fake nodes to test. | `execute()` builds a concrete `OrchestratorClient` from the CLI arguments. | No behaviour problem found. The agent has no fake orchestrator. |
| `nmv3.sent-count-forced` | Test-only route: a loopback TCP listener that runs `upgrade_noise_responder` from `common/nymnoise`, then stops reading, with a profile whose send window ends before all packets go out. The send-error path needs a listener that closes the connection, and that test can be unreliable over real TCP. | `send_load_test` writes through a real `EgressConnection`, Noise over TCP, and the agent has no fake peer. | No behaviour problem found. |
| `nmv3.gateway-send-window` | Delivery phase, test-only route: the same loopback listener. Ingest phase: a fake gateway that accepts the client session (websocket and registration handshake). | `measure_client_ingest` and `measure_client_delivery` put a `timeout` around real connections. Nothing in the repository fakes a gateway session. | No behaviour problem found. The ingest half needs a fake gateway, which is a large piece of work. |
| `nmv3.score.shared-logic` | No test can check this rule. It is about how the code is built: both systems call `ConfigScoreCalculator::score`, so a test that compares them is circular. nym-api is a binary crate with no library target, so an orchestrator test cannot call nym-api code. | The rule is about code structure, not behaviour. | Yes, see 5.7. The formula is shared, but its two parameters are not. |

## 6. The check at commit time

- [x] 6.1 A lefthook pre-commit job runs `tracey query validate --deny warnings` and the gaps script on staged Rust and Markdown files. It always exits 0, and it prints one line and exits 0 when `tracey` is missing. Done 2026-11-10.

## 7. When add-mixnet-core-specs is archived

- [ ] 7.1 In the archive commit, change the three config paths to `openspec/specs/<capability>/spec.md` (T4).
- [ ] 7.2 Write the `## Purpose` of `sphinx-packet-format`, `client-cover-traffic` and `mix-node-delay`. Run `openspec validate --specs --strict`.
