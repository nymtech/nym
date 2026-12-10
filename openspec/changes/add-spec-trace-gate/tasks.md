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
- [ ] 4.3 Add `impl` markers in `sdk/rust/nym-sdk`, and `verify` markers on the tests that check a requirement. 2026-12-10: all 12 have an `impl` marker, and 11 have a `verify` marker. Three new tests are witnesses for `sdk.open-ack`, `sdk.keepalive-surbs` and `sdk.keepalive-timing`. Open: `sdk.liveness-docs` has no test, because `ARCHITECTURE.md` keeps it. Weak witnesses: the `sdk.keepalive-timing` test checks the constants, not that the router uses them. The `sdk.wait-established` tests drive the watch, not `wait_established`. No test checks the nonce echo of `sdk.pong-registered`. On 2026-12-10 the text of `sdk.arm-on-proof` changed to match the code: a `Pong` never arms a stream, because `on_pong` needs an outstanding nonce.

## 5. The Network Monitor V3 specs

- [ ] 5.1 Add id lines to `nym-network-monitor` (46), `network-monitor-config-score` (9) and `network-monitor-epoch-performance` (12), with the prefixes of T5.
- [ ] 5.2 Write the `## Purpose` of `network-monitor-config-score` and `network-monitor-epoch-performance`, which are still placeholders and fail strict validation.
- [ ] 5.3 Add the three specs to the config with the paths of T3.
- [ ] 5.4 Add `impl` and `verify` markers in `nym-network-monitor-v3`.

## 6. The check at commit time

- [x] 6.1 A lefthook pre-commit job runs `tracey query validate --deny warnings` and the gaps script on staged Rust and Markdown files. It always exits 0, and it prints one line and exits 0 when `tracey` is missing. Done 2026-11-10.

## 7. When add-mixnet-core-specs is archived

- [ ] 7.1 In the archive commit, change the three config paths to `openspec/specs/<capability>/spec.md` (T4).
- [ ] 7.2 Write the `## Purpose` of `sphinx-packet-format`, `client-cover-traffic` and `mix-node-delay`. Run `openspec validate --specs --strict`.
