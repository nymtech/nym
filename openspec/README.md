# OpenSpec specifications

This folder holds the [OpenSpec](https://github.com/Fission-AI/OpenSpec) specifications of this repository.

| Path | Content |
|---|---|
| `specs/<spec>/spec.md` | The current specifications. Each `### Requirement:` block is one requirement, with its `#### Scenario:` blocks |
| `changes/<change>/` | Open changes: a proposal, a design, tasks, and spec deltas (`ADDED`, `MODIFIED`, `REMOVED` requirements) |
| `changes/archive/` | Changes that are applied to `specs/` |
| `config.yaml` | Context that the OpenSpec tools give to agents, including the id rules below |
| `ids.lock.json` | The highest requirement number given |
| `scripts/check_ids.py` | The id check and the id tool |

## Requirement ids

Each requirement title starts with its id:

```md
### Requirement: NYM-REQ-00042 — Canonical, replay-resistant attestation format
```

The id is `NYM-REQ-` and five digits, then a space, an em dash and a space, then the title. Other tools address a requirement by this id, so it must not change while the requirement covers the same subject. The rules:

| Rule | Detail |
|---|---|
| A number is given once | `check_ids.py assign` gives the next number above `ids.lock.json` and raises the lock. Never pick a number by hand |
| A number is never reused | A removed requirement retires its number. Gaps in the sequence are normal |
| The number follows the subject | A reworded requirement, or one moved to another spec, keeps its number. A requirement whose subject changes is a removal and an addition, with a new number |
| Numbers are unique across all specs | Not only within one spec |

Only requirements have ids. Scenarios have none.

## Change a specification

Changes go through an OpenSpec change, as usual. The ids add one step after the archive.

| Task | In the change | After `openspec archive` |
|---|---|---|
| Add a requirement | An `ADDED` block with no number: `### Requirement: <title>` | Run `python3 openspec/scripts/check_ids.py assign` and commit the spec and `ids.lock.json`. In a traced spec, also add the `r[...]` line and the markers |
| Reword a requirement | A `MODIFIED` block with the numbered title as the main spec has it. In a traced spec, keep the `r[...]` line and raise its version | In a traced spec, check and update the markers |
| Remove a requirement | A `REMOVED` block with the numbered title | Nothing. The number is retired |
| Split a requirement | A `MODIFIED` block for the part that keeps the subject, and `ADDED` blocks with no number for the rest. Move each scenario to the block whose claim it tests | Run `assign` |

`MODIFIED` and `REMOVED` blocks match the main spec by title, so they must use the full numbered title.

A new requirement gets its number only after the archive. Two open changes can then never take the same number.

## One claim for each requirement

Each requirement states one claim: one condition and the behaviour it requires. Several MUST clauses that describe one action are one claim. Rationale and history go in the change's design, not in the requirement. A requirement with several claims is split as in the table above. The codex checks warn on a requirement with 4 or more sentences that hold an RFC 2119 keyword before its first scenario. The warning does not fail anything.

## Checks

| Command | Fails on |
|---|---|
| `python3 openspec/scripts/check_ids.py check` | A requirement with no id or a malformed one, a number used twice, or a number above `ids.lock.json` |
| `python3 openspec/scripts/check_ids.py report` | Nothing. Prints the count and the lock |
| `openspec validate --specs --strict` | The OpenSpec structure rules |

The `ci-codex-snippets` workflow runs `check_ids.py check` on each pull request that changes `openspec/specs/`, `ids.lock.json` or the script.

A traced spec has an `r[...]` line below each requirement heading, which links the requirement to its code and tests. [`documentation/TRACEY.md`](../documentation/TRACEY.md) gives the rules, and the `ci-spec-trace` workflow checks them.

## In codex

The codex push (`documentation/docs/lib/snippets/push.mts`) copies `specs/` to `openspec/nym/specs/` in codex, and writes one record for each requirement to `records/nym/openspec.jsonl`. The record id is `nym/openspec/<number>`, for example `nym/openspec/NYM-REQ-00042`. codex builds the records again from the specs and fails when they differ. The push refuses a spec with a requirement that has no number.

Links from a requirement to the threat model, and from code to a requirement, are authored edges in `documentation/docs/.nym-codex/edges.json`. In a traced spec, markers in the code replace the edges from code. Edges name the requirement by its record id.
