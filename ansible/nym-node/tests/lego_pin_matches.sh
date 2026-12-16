#!/usr/bin/env bash
# Checks that the ansible nginx role and setup-nginx-proxy-wss.sh pin the same lego
# release and checksums, and that each value is a version or a SHA-256 (not a plan marker).
# Run from anywhere: ansible/nym-node/tests/lego_pin_matches.sh
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
defaults="${here}/../roles/nginx/defaults/main.yml"
script="${here}/../../../scripts/nym-node-setup/setup-nginx-proxy-wss.sh"

# value of a top-level or nested YAML key such as `lego_version:` or `  amd64:`
role_value() {
  local key="$1"
  sed -nE "s/^${key}:[[:space:]]*\"?([^\"]*)\"?[[:space:]]*$/\1/p" "$defaults" | head -n1
}

# default of `NAME="${NAME:-value}"` in the script
script_value() {
  local name="$1"
  sed -nE "s/^${name}=\"\\\$\{${name}:-([^}]*)\}\"$/\1/p" "$script" | head -n1
}

status=0
compare() {
  local what="$1" role="$2" script_default="$3" pattern="$4"
  if [[ -z "$role" || -z "$script_default" ]]; then
    echo "FAIL ${what}: role '${role}', script '${script_default}' (missing)" >&2
    status=1
  elif [[ ! "$role" =~ $pattern ]]; then
    echo "FAIL ${what}: '${role}' does not match ${pattern}" >&2
    status=1
  elif [[ "$role" != "$script_default" ]]; then
    echo "FAIL ${what}: role '${role}', script '${script_default}'" >&2
    status=1
  else
    echo "PASS ${what}: ${role}"
  fi
}

version='^[0-9]+\.[0-9]+\.[0-9]+$'
sha256='^[0-9a-f]{64}$'
compare "version" "$(role_value lego_version)" "$(script_value LEGO_VERSION)" "$version"
compare "amd64 SHA-256" "$(role_value '[[:space:]]+amd64')" "$(script_value LEGO_SHA256_AMD64)" "$sha256"
compare "arm64 SHA-256" "$(role_value '[[:space:]]+arm64')" "$(script_value LEGO_SHA256_ARM64)" "$sha256"
exit "$status"
