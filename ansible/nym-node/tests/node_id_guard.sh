#!/usr/bin/env bash
# Runs the nym role's node id checks (roles/nym/tasks/node_id.yml) against stand-ins for
# systemctl and getent, on this machine, without root: the node folders live in a temporary
# directory (nym_nodes_dir). Each case says whether the play passes or stops, and with what.
# Needs ansible-playbook. Run from anywhere: ansible/nym-node/tests/node_id_guard.sh
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
tasks="${here}/../roles/nym/tasks/node_id.yml"
command -v ansible-playbook >/dev/null || { echo "ansible-playbook not found" >&2; exit 2; }

tmp="$(mktemp -d)"
trap 'rm -rf "${tmp}"' EXIT
mkdir -p "${tmp}/bin"

# systemctl show -p LoadState -p User -p ExecStart -p Environment nym-node, from ${tmp}/unit
cat > "${tmp}/bin/systemctl" <<'EOF'
#!/usr/bin/env bash
LOAD=not-found USER_= EXEC= ENVIRONMENT=
. "${STUB_UNIT}"
echo "LoadState=${LOAD}"
echo "User=${USER_}"
if [[ -n "${EXEC}" ]]; then
  echo "ExecStart={ path=/root/nym-binaries/nym-node ; argv[]=${EXEC} ; ignore_errors=no ; start_time=[n/a] ; stop_time=[n/a] ; pid=0 ; code=(null) ; status=0/0 }"
else
  echo "ExecStart="
fi
echo "Environment=${ENVIRONMENT}"
EOF
# getent passwd USER: every user's home is ${STUB_HOMES}/USER
cat > "${tmp}/bin/getent" <<'EOF'
#!/usr/bin/env bash
[[ "$1" == passwd && -n "$2" ]] || exit 2
echo "$2:x:1000:1000::${STUB_HOMES}/$2:/bin/bash"
EOF
chmod +x "${tmp}/bin/systemctl" "${tmp}/bin/getent"

cat > "${tmp}/play.yml" <<EOF
- hosts: all
  gather_facts: false
  tasks:
    - import_tasks: ${tasks}
EOF

nodes="${tmp}/nodes"
failures=0

# check NAME EXPECT(pass|stop) TEXT UNIT NYM_NODE_ID [DIR...]
# TEXT must appear in the stop message; UNIT holds LOAD, USER_, EXEC and ENVIRONMENT
check() {
  local name="$1" expect="$2" text="$3" unit="$4" id="$5" out rc got
  shift 5
  rm -rf "${nodes}" "${tmp}/homes"
  mkdir -p "${nodes}" "${tmp}/homes/nymuser/.nym/nym-nodes/default-nym-node" "${tmp}/homes/ubuntu"
  for dir in "$@"; do mkdir -p "${nodes}/${dir}"; done
  printf '%s\n' "${unit}" > "${tmp}/unit"
  # the INI inventory gives the id as Ansible reads it from inventory/all, a number included
  printf 'node ansible_connection=local ansible_python_interpreter=%s nym_node_id=%s nym_nodes_dir=%s\n' \
    "$(command -v python3)" "${id}" "${nodes}" > "${tmp}/inventory"
  rc=0
  out="$(PATH="${tmp}/bin:${PATH}" STUB_UNIT="${tmp}/unit" STUB_HOMES="${tmp}/homes" \
    ANSIBLE_NOCOLOR=1 ansible-playbook -i "${tmp}/inventory" "${tmp}/play.yml" 2>&1)" || rc=$?
  if [[ ${rc} -eq 0 ]]; then got=pass; else got=stop; fi
  if [[ "${got}" == "${expect}" && ( "${expect}" == pass || "${out}" == *"${text}"* ) ]]; then
    printf 'ok    %s\n' "${name}"
  else
    printf 'FAIL  %s: expected %s %s\n%s\n' "${name}" "${expect}" "${text}" "${out}" | head -n 40
    failures=$((failures + 1))
  fi
}

loaded='LOAD=loaded'
check "fresh host" pass "" "" default-nym-node
check "no service, custom folder, nym_node_id=custom" pass "" "" custom custom
check "service without --id, default folder" pass "" "${loaded}
EXEC='/root/nym-binaries/nym-node run --mode exit-gateway'" default-nym-node default-nym-node
check "service without --id, both folders, nym_node_id=custom" stop "runs as default-nym-node" "${loaded}
EXEC='/root/nym-binaries/nym-node run --mode exit-gateway'" custom default-nym-node custom
check "--id custom, both folders, nym_node_id=custom" pass "" "${loaded}
EXEC='/root/nym-binaries/nym-node run --id custom --mode exit-gateway'" custom default-nym-node custom
check "--id custom, nym_node_id default" stop "runs as custom" "${loaded}
EXEC='/root/nym-binaries/nym-node run --id custom --mode exit-gateway'" default-nym-node custom
check "NYMNODE_ID=custom, nym_node_id=custom" pass "" "${loaded}
EXEC='/root/nym-binaries/nym-node run --mode exit-gateway'
ENVIRONMENT='NYMNODE_ID=custom'" custom custom
check "--config-file in the custom folder, nym_node_id=custom" pass "" "${loaded}
EXEC='/root/nym-binaries/nym-node run --config-file ${nodes}/custom/config/config.toml'" custom custom
check "--config-file in the custom folder, nym_node_id default" stop "runs as custom" "${loaded}
EXEC='/root/nym-binaries/nym-node run --config-file ${nodes}/custom/config/config.toml'" default-nym-node custom
check "--config-file outside the node folders" stop "runs with the config file /etc/nym/node.toml" "${loaded}
EXEC='/root/nym-binaries/nym-node run --config-file=/etc/nym/node.toml'" default-nym-node
check "NYMNODE_CONFIG in the environment, nym_node_id=custom" stop "sets NYMNODE_CONFIG=" "${loaded}
EXEC='/root/nym-binaries/nym-node run'
ENVIRONMENT='NYMNODE_CONFIG=${nodes}/custom/config/config.toml'" custom custom
check "NYMNODE_CONFIG of default-nym-node, nym_node_id default" pass "" "${loaded}
EXEC='/root/nym-binaries/nym-node run'
ENVIRONMENT='NYMNODE_CONFIG=${nodes}/default-nym-node/config/config.toml'" default-nym-node default-nym-node
check "runs as a user with node data in its home" stop "runs as nymuser" "${loaded}
USER_=nymuser
EXEC='/home/nymuser/nym-node run'" default-nym-node
check "runs as a user without node data (older Ansible unit)" pass "" "${loaded}
USER_=ubuntu
EXEC='/root/nym-binaries/nym-node run --mode exit-gateway'" default-nym-node default-nym-node
check "nym_node_id with a space" stop "may only hold" "" '"my node"'
check "numeric nym_node_id, existing node" pass "" "${loaded}
EXEC='/root/nym-binaries/nym-node run --id 1 --mode exit-gateway'" 1 1

if [[ ${failures} -gt 0 ]]; then
  echo "${failures} case(s) failed" >&2
  exit 1
fi
echo "all cases passed"
