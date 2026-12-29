#!/usr/bin/env bash
# Checks the node lookup of setup-nginx-proxy-wss.sh, quic_bridge_deployment.sh and
# setup-systemd-service-file.sh:
# - all scripts carry the same resolve_nym_node_config (operators download each script on
#   its own, so the function is copied, not sourced)
# - it finds the config of the node on this host, against a stand-in for systemctl
# - every nym-node call of setup-nginx-proxy-wss.sh passes --config-file "${NYM_CONFIG}" and no id
# - the test stand-in for nym-node (ansible/nym-node/tests/vm/nym-node-stub.py) writes only
#   the config it is given, and, like nym-node, makes no node from a config path alone
# Runs without root: HOME and the stand-ins live in a temporary directory.
# Run from anywhere: scripts/nym-node-setup/tests/node_config_lookup.sh
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
nginx="${here}/../setup-nginx-proxy-wss.sh"
bridge="${here}/../quic_bridge_deployment.sh"
service="${here}/../setup-systemd-service-file.sh"
stub="${here}/../../../ansible/nym-node/tests/vm/nym-node-stub.py"

lookup_of() { awk '/^resolve_nym_node_config\(\) \{/,/^\}/' "$1"; }

failures=0
fail() { printf 'FAIL  %s\n' "$*"; failures=$((failures + 1)); }
pass() { printf 'ok    %s\n' "$*"; }

if [[ -z "$(lookup_of "${nginx}")" ]]; then
  fail "resolve_nym_node_config not found in setup-nginx-proxy-wss.sh"
fi
for other in "${bridge}" "${service}"; do
  if diff <(lookup_of "${nginx}") <(lookup_of "${other}"); then
    pass "setup-nginx-proxy-wss.sh and ${other##*/} carry the same resolve_nym_node_config"
  else
    fail "resolve_nym_node_config differs between setup-nginx-proxy-wss.sh and ${other##*/}"
  fi
done

# the nginx script's own nym-node calls: each one names the node by its config file. A call
# with --id could create a second node; ansible/nym-node/tests/vm/run-phase2.sh (case
# 5g-script-custom-id) runs the calls on a VM
calls="$(grep -nE '^[[:space:]]*"\$\{NYM_NODE\}" ' "${nginx}" || true)"
if [[ -z "${calls}" ]]; then
  fail "no nym-node call found in setup-nginx-proxy-wss.sh"
elif bad="$(grep -vF 'run --config-file "${NYM_CONFIG}" ' <<<"${calls}")"; then
  fail "a nym-node call in setup-nginx-proxy-wss.sh does not pass --config-file \"\${NYM_CONFIG}\":"$'\n'"${bad}"
elif grep -qE -- '--id[ =]' <<<"${calls}"; then
  fail "a nym-node call in setup-nginx-proxy-wss.sh passes --id"
else
  pass "the $(grep -c . <<<"${calls}") nym-node calls of setup-nginx-proxy-wss.sh pass --config-file and no id"
fi

tmp="$(mktemp -d)"
trap 'rm -rf "${tmp}"' EXIT
mkdir -p "${tmp}/bin"
# systemctl show -p ExecStart|Environment --value nym-node, from ${tmp}/unit
cat > "${tmp}/bin/systemctl" <<'EOF'
#!/usr/bin/env bash
EXEC= ENVIRONMENT=
. "${STUB_UNIT}"
case "$*" in
  *"-p ExecStart"*) echo "${EXEC}" ;;
  *"-p Environment"*) echo "${ENVIRONMENT}" ;;
esac
EOF
chmod +x "${tmp}/bin/systemctl"
nodes="${tmp}/home/.nym/nym-nodes"

# check NAME EXPECTED UNIT VARS [DIR...]: VARS are NAME=value words for the lookup's environment
check() {
  local name="$1" expected="$2" unit="$3" vars="$4" got
  shift 4
  rm -rf "${tmp:?}/home"
  for dir in "$@"; do mkdir -p "${nodes}/${dir}/config"; done
  printf '%s\n' "${unit}" > "${tmp}/unit"
  # shellcheck disable=SC2086
  got="$(env -i PATH="${tmp}/bin:${PATH}" HOME="${tmp}/home" STUB_UNIT="${tmp}/unit" ${vars} \
    bash -c 'set -euo pipefail; eval "$(cat)"; resolve_nym_node_config' < <(lookup_of "${nginx}"))"
  expected="${expected//NODES/${nodes}}"
  if [[ "${got}" == "${expected}" ]]; then pass "${name}"; else fail "${name}: got ${got}, expected ${expected}"; fi
}

svc="EXEC='/root/nym-binaries/nym-node run --mode exit-gateway'"
check "NYMNODE_CONFIG wins" /etc/nym/node.toml "${svc}" "NYMNODE_CONFIG=/etc/nym/node.toml NYM_NODE_ID=custom" custom
check "NYM_NODE_ID over the service" NODES/custom/config/config.toml "EXEC='/root/nym-binaries/nym-node run --id other'" "NYM_NODE_ID=custom" other
check "nym-node's own NYMNODE_ID" NODES/custom/config/config.toml "${svc}" "NYMNODE_ID=custom"
check "service --config-file" /etc/nym/node.toml "EXEC='/root/nym-binaries/nym-node run --config-file /etc/nym/node.toml'" ""
check "service NYMNODE_CONFIG" /etc/nym/node.toml "${svc}
ENVIRONMENT='NYMNODE_CONFIG=/etc/nym/node.toml'" ""
check "service --id custom next to an old default-nym-node" NODES/custom/config/config.toml "EXEC='/root/nym-binaries/nym-node run --id custom'" "" default-nym-node custom
check "service --id=custom" NODES/custom/config/config.toml "EXEC='/root/nym-binaries/nym-node run --id=custom'" "" custom
check "service NYMNODE_ID" NODES/custom/config/config.toml "${svc}
ENVIRONMENT='NYMNODE_ID=custom'" "" custom
check "service without an id" NODES/default-nym-node/config/config.toml "${svc}" "" custom
check "no service, one node folder" NODES/custom/config/config.toml "" "" custom
check "no service, two node folders" NODES/default-nym-node/config/config.toml "" "" custom other
check "no service, no node" NODES/default-nym-node/config/config.toml "" ""

# the stand-in writes only the config it is given
if command -v python3 >/dev/null; then
  rm -rf "${tmp:?}/home"
  mkdir -p "${nodes}/default-nym-node/config" "${nodes}/custom/config"
  echo old > "${nodes}/default-nym-node/config/config.toml"
  echo old > "${nodes}/custom/config/config.toml"
  run_stub() { env -i PATH="${PATH}" HOME="${tmp}/home" NYM_STUB_LOG_DIR="${tmp}/log" python3 "${stub}" run "$@"; }
  run_stub --config-file "${nodes}/custom/config/config.toml" --mode exit-gateway -w --init-only --public-ips 192.0.2.10
  if grep -q 192.0.2.10 "${nodes}/custom/config/config.toml" && [[ "$(cat "${nodes}/default-nym-node/config/config.toml")" == old ]]; then
    pass "stub: --config-file writes only that node's config"
  else
    fail "stub: --config-file wrote the wrong config"
  fi
  if run_stub --config-file "${nodes}/missing/config/config.toml" -w --init-only 2>/dev/null; then
    fail "stub: a config path alone made a node"
  elif [[ -e "${nodes}/missing" ]]; then
    fail "stub: a config path alone left a node folder"
  else
    pass "stub: a config path alone makes no node"
  fi
  if run_stub --id custom --config-file "${nodes}/custom/config/config.toml" -w --init-only 2>/dev/null; then
    fail "stub: took --id next to --config-file"
  else
    pass "stub: refuses --id next to --config-file"
  fi
  run_stub --id other -w --init-only --public-ips 192.0.2.11
  if grep -q 192.0.2.11 "${nodes}/other/config/config.toml"; then pass "stub: --id creates that node"; else fail "stub: --id"; fi
fi

if [[ ${failures} -gt 0 ]]; then
  echo "${failures} check(s) failed" >&2
  exit 1
fi
echo "all checks passed"
