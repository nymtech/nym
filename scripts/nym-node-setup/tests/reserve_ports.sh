#!/usr/bin/env bash
# Checks how setup-systemd-service-file.sh and the Ansible nym role reserve nym-node's ports:
# - both carry the same reserve_nym_node_ports (operators download the script on its own and
#   copy the Ansible folder, so the function is copied, not sourced)
# - the list it writes, from sample configs, sysctl files and kernel values
# Runs without root: the sysctl files and kernel values live in a temporary directory, and
# a stand-in for sysctl writes there.
# Run from anywhere: scripts/nym-node-setup/tests/reserve_ports.sh
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
script="${here}/../setup-systemd-service-file.sh"
role="${here}/../../../ansible/nym-node/roles/nym/files/reserve-ports.sh"

failures=0
fail() { printf 'FAIL  %s\n' "$*"; failures=$((failures + 1)); }
pass() { printf 'ok    %s\n' "$*"; }
same() { if [[ "$2" == "$3" ]]; then pass "$1"; else fail "$1: got '$2', expected '$3'"; fi; }

function_of() { awk '/^reserve_nym_node_ports\(\) \{/,/^\}/' "$1"; }
if [[ -n "$(function_of "${script}")" ]] && diff <(function_of "${script}") <(function_of "${role}"); then
  pass "both files carry the same reserve_nym_node_ports"
else
  fail "reserve_nym_node_ports is missing or differs between the two files"
fi

tmp="$(mktemp -d)"
trap 'rm -rf "${tmp}"' EXIT
root="${tmp}/root"
proc="${root}/proc/sys/net/ipv4"
conf="${root}/etc/sysctl.d/99-zz-nym-node-ports.conf"
mkdir -p "${tmp}/bin"
# sysctl -q -p FILE
cat > "${tmp}/bin/sysctl" <<'STUB'
#!/usr/bin/env bash
[[ -z "${STUB_READ_ONLY:-}" ]] || exit 1
sed -n 's/^net.ipv4.ip_local_reserved_ports = //p' "$3" > "${NYM_SYSCTL_ROOT}/proc/sys/net/ipv4/ip_local_reserved_ports"
STUB
chmod +x "${tmp}/bin/sysctl"

# the lines of nym-node/src/config/template.rs that hold ports
cat > "${tmp}/config.toml" <<'TOML'
[mixnet]
# default: `[::]:1789`
bind_address = '[::]:1789'
announce_port = 0
nym_api_urls = ['https://validator.nymtech.net:45000/api/',]
[http]
bind_address = '0.0.0.0:8080'
[wireguard]
# default: `[::]:51822`
bind_address = '[::]:51822'
private_ipv4 = '10.1.0.1'
announced_tunnel_port = 55555
announced_metadata_port = 51830
[lp]
control_bind_address = '[::]:41264'
data_bind_address = "[2001:db8::1]:51264" # by hand
announce_control_port = 44444
[verloc]
bind_address = '[::]:1790'
[gateway_tasks]
ws_bind_address = '[::]:9000'
announce_ws_port = 0
TOML
default=41264,51264,51822,51830

# a host with the kernel value $1 for the list
host() {
  rm -rf "${root}"
  mkdir -p "${proc}" "${root}/etc/sysctl.d" "${root}/usr/lib/sysctl.d"
  printf '32768\t60999\n' > "${proc}/ip_local_port_range"
  printf '%s\n' "$1" > "${proc}/ip_local_reserved_ports"
}
reserve() { PATH="${tmp}/bin:${PATH}" NYM_SYSCTL_ROOT="${root}" bash "${role}" "${1:-${tmp}/config.toml}"; }
file_list() { sed -n 's/^net.ipv4.ip_local_reserved_ports = //p' "${conf}"; }
kernel_list() { cat "${proc}/ip_local_reserved_ports"; }

host ""
reserve >/dev/null
same "the bound ports inside the outgoing range, and no announced or URL port" "$(file_list)" "${default}"
same "applied to the kernel" "$(kernel_list)" "${default}"
before="$(stat -c '%Y %i' "${conf}")"
same "a second run says nothing" "$(reserve)" ""
same "a second run does not write the file" "$(stat -c '%Y %i' "${conf}")" "${before}"

host "8000-8010,40000,51263"
reserve >/dev/null
same "ports the kernel already holds are kept" "$(file_list)" "8000-8010,40000,41264,51263-51264,51822,51830"

host ""
printf 'net.ipv4.ip_local_reserved_ports = 40000-42000, 50000' > "${root}/etc/sysctl.d/10-other.conf"
printf 'net/ipv4/ip_local_reserved_ports=30000\n' > "${root}/usr/lib/sysctl.d/50-other.conf"
printf '# net.ipv4.ip_local_reserved_ports = 1\n-net.ipv4.ip_local_reserved_ports = 30001\n' > "${root}/etc/sysctl.conf"
reserve >/dev/null
same "ports of other sysctl files are kept" "$(file_list)" "30000-30001,40000-42000,50000,51264,51822,51830"
same "a second run next to other files says nothing" "$(reserve)" ""

host "${default}"
reserve >/dev/null
same "a kernel value set by hand gets a file" "$(file_list)" "${default}"

host ""
printf '1024\t65535\n' > "${proc}/ip_local_port_range"
reserve >/dev/null
same "a wider outgoing range covers more of the node's ports" "$(file_list)" "1789-1790,8080,9000,${default}"

host "40000"
printf '20000\t30000\n' > "${proc}/ip_local_port_range"
reserve >/dev/null
if [[ ! -e "${conf}" && "$(kernel_list)" == 40000 ]]; then pass "no node port in the range: nothing is written"; else fail "no node port in the range"; fi

host ""
out="$(reserve "${tmp}/missing.toml")"
if [[ "${out}" == WARNING* && ! -e "${conf}" ]]; then pass "no config yet: a warning and no file"; else fail "no config yet: ${out}"; fi

host ""
out="$(STUB_READ_ONLY=1 reserve)"
if [[ "${out}" == *"WARNING: cannot apply"* && "$(file_list)" == "${default}" ]]; then
  pass "read-only kernel settings: the file is written, with a warning"
else
  fail "read-only kernel settings: ${out}"
fi

if [[ ${failures} -gt 0 ]]; then
  echo "${failures} check(s) failed" >&2
  exit 1
fi
echo "all checks passed"
