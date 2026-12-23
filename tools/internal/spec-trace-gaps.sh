#!/usr/bin/env bash
# Lists the gaps in the spec trace as Markdown (documentation/TRACEY.md).
# Exits 1 on a requirement with no impl marker, or with no r[id] line that matches the id in its heading.
# Tracey cannot see a requirement with no r[id] line, so this script reads the traced specs for them.
# Lists the requirements with no verify marker, and does not fail on them yet.
# When that list is empty or each entry has an accepted reason, add "$untested" to the exit condition.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

ids() { tracey query --json "$1" | jq -r '.bySection[].rules[].id.base' | sort -u; }
uncovered=$(ids uncovered)
untested=$(ids untested)

no_id=$(grep -rl --include=spec.md '^r\[' openspec/specs | sort | xargs awk '
  function flush() { if (req != "") print req; req = "" }
  FNR == 1 { flush() }
  /^### Requirement:/ { flush(); req = substr($0, 18); id = $3; next }
  req != "" && $0 ~ "^r\\[" id "(\\+[0-9]+)?\\]$" { req = "" }
  END { flush() }
')

list() { if [ -n "$2" ]; then printf '### %s\n' "$1"; echo "$2" | sed 's/^/- /'; fi; }
list "Requirements with no impl marker" "$uncovered"
list "Requirements with no matching r[id] line" "$no_id"
list "Requirements with no verify marker (not a failure yet)" "$untested"
[ -z "$uncovered$no_id" ]
