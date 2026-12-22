## Why

No OpenSpec spec defined the three mechanisms that give the mixnet its privacy properties: the Sphinx packet format, client cover traffic, and the delay that a mix node adds to each packet. Without them, no requirement could link the code to the threat model. This is task 6e.5 of `add-codex-snippets`.

## What Changes

- Add three specs that describe the code: `sphinx-packet-format`, `client-cover-traffic` and `mix-node-delay`.
- Link each requirement to its code and its tests with Tracey markers.
- Link the requirements that serve a threat-model property or vector to it, in `.nym-codex/edges.json`.
- Record what the specs do not promise, and five findings for the code owners, in `design.md`.

## Capabilities

### New Capabilities

- `sphinx-packet-format`
- `client-cover-traffic`
- `mix-node-delay`

### Modified Capabilities

None.

## Impact

New specs, marker comments and tests. No product behaviour changes. Outfox, the two-hop mode and application-layer delays (`nym-swizzle`) are out of scope.
