# Tracey: links from requirements to code and tests

A spec in `openspec/specs/` is a list of requirements, and each one has a number. A comment above the code that keeps a requirement names its number, and so does a comment above the test that checks it. [Tracey](https://github.com/bearcove/tracey) reads the specs and the comments, and matches them.

```
openspec/specs/<spec>/spec.md      ### Requirement: NYM-REQ-00604 — Cover packets and real packets ...
                                   r[NYM-REQ-00604]
code                               // r[impl NYM-REQ-00604]
test                               // r[verify NYM-REQ-00604]
```

Tracey reads the links and not the meaning of the code. If the code changes its behaviour under a valid marker, only the test finds the change.

## Add a requirement

1. Add the requirement through an OpenSpec change. After the archive, run `check_ids.py assign` ([`openspec/README.md`](../openspec/README.md)).
2. Put `r[<number>]` on its own line below the heading. Tracey does not read the number from the heading.
3. Put `// r[impl <number>]` above the code, and `// r[verify <number>]` above a test that fails when the behaviour changes. Put the marker above the attributes of the item.
4. If the spec or the code is in a path that `.config/tracey/config.styx` does not name, add the path.

To trace a spec for the first time, give each of its requirements an `r[...]` line and an `impl` marker.

## Change a requirement

Change the text and add a version to the `r[...]` line: `r[NYM-REQ-00604+2]`. The heading keeps its number. Each marker without `+2` is now out of date, and `tracey query stale` lists them. Check that code and those tests against the new text, then add `+2` to their markers.

## What CI checks

`.github/workflows/ci-spec-trace.yml` runs on each pull request.

| Case | Result |
|---|---|
| A marker names an unknown number or an old version | Fails |
| A requirement in a traced spec has no code, or no `r[...]` line that matches its heading | Fails |
| The first paragraph of a requirement changed and its version did not | Fails |
| A requirement has no test | Listed in the job summary. `tools/internal/spec-trace-gaps.sh` says when to make it fail |
| A later paragraph, a scenario or the title changed | Not found. Raise the version by hand |

## Run it

Install the version and check the SHA-256 that the workflow names, and put `tracey` on your `PATH`. The scripts also need `jq`.

| Question | Command, from the repository root |
|---|---|
| Where are the code and the tests of a requirement? | `tracey query rule NYM-REQ-00604` |
| Is a marker broken or out of date? | `tracey query validate --deny warnings` |
| Which requirements have no code or no test? | `tools/internal/spec-trace-gaps.sh` |
| Did I change a requirement without a new version? | `tracey pre-commit`, on staged files |
| Which requirements link code to the threat model? | `node lib/snippets/coverage.mts`, in `documentation/docs` |

If a result is old, run `tracey kill`. The background process does not see a new file at once.
