#!/usr/bin/env bash
# Phase 2 acceptance run on QEMU VMs: the IP address certificate from lego with Pebble as the
# ACME server, lego-renew.service and its lock, the coverage check and the write-back, for
# the nginx role and setup-nginx-proxy-wss.sh. nym-node is a stub (nym-node-stub.py). See
# README.md.
#
# Usage: run-phase2.sh [DISTRO...]   (default: debian-13 ubuntu-24.04)
# Exits non-zero when a check fails or a VM does not start.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../../../.." && pwd)"
playbooks="$repo/ansible/nym-node/playbooks"
phase2="$repo/ansible/nym-node/tests/acceptance/phase2.sh"
setup_script="$repo/scripts/nym-node-setup/setup-nginx-proxy-wss.sh"

test_hostname=gw.nymtls.test
# shellcheck source=lib.sh
. "$here/lib.sh"

# an address in the VM's IPv6 prefix that no host holds, so that an http-01 challenge for
# it fails
unreachable_ipv6=fec0::dead:beef
lego_version=5.10.3

if [[ $# -gt 0 ]]; then distros=("$@"); else distros=(debian-13 ubuntu-24.04); fi
if [[ "$keep_vm" == 1 && ${#distros[@]} -gt 1 ]]; then
  echo "KEEP_VM=1 needs exactly one distro, got: ${distros[*]}" >&2
  exit 2
fi
failures=0

run_distro() {
  local distro="$1"
  local vm="nymtls-${distro//./}"
  local out="$work/$distro"
  local expect ipv6 ipv6_noncanonical inventory
  expect="$(expect_for "$distro")"
  [[ -f "$out/qemu.pid" ]] && stop_vm "$out"
  rm -rf "$out"
  mkdir -p "$out"

  record() {
    [[ "$2" == FAIL ]] && failures=$((failures + 1))
    printf '%s\t%s\t%s\t%s\n' "$distro" "$1" "$2" "$3" | tee -a "$work/results.tsv"
  }
  check() { # check NAME CONDITION_RESULT DETAIL
    if [[ "$2" == 0 ]]; then record "$1" PASS "$3"; else record "$1" FAIL "$3"; fi
  }
  ok() { if "$@"; then echo 0; else echo 1; fi; }
  g() { vm_ssh sudo TEST_HOSTNAME="$test_hostname" bash /tmp/guest.sh "$@"; }
  one_line() { tr '\n' ' ' <<<"$1"; }
  field() { awk -v k="$2" '$1 == k { print $'"$3"' }' <<<"$1"; } # field CERT_INFO ROW COLUMN
  kv() { tr ' ' '\n' <<<"$1" | sed -n "s/^$2=//p"; }              # kv "a=1 b=2" a
  line() { sed -n "s/^$2=//p" <<<"$1"; }                 # line MULTILINE_TEXT KEY

  # write_inventory PUBLIC_IPV6: the role as an operator runs it, with Pebble as the ACME server
  write_inventory() {
    inventory="$out/inventory"
    cat > "$inventory" <<EOF
[nym_nodes]
$vm ansible_host=127.0.0.1 ansible_port=$ssh_port ansible_user=nymtest ansible_ssh_private_key_file=$ssh_key ansible_ssh_common_args='-o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null' hostname=$test_hostname email=ops@nymtls.test mode=entry-gateway wireguard_enabled=false public_ip=$ipv4 public_ipv6=$1 lego_server=$acme_server
EOF
  }
  # play NAME [ARGS]: deploy.yml -t nginx; prints the recap's failed= count
  play() {
    local name="$1"
    shift
    (cd "$playbooks" && ANSIBLE_NOCOLOR=1 ANSIBLE_SSH_ARGS="-o ControlMaster=no" \
      "${ansible_playbook[@]}" deploy.yml -v -i "$inventory" -t nginx "$@") > "$out/$name.log" 2>&1 || true
    awk -v h="$vm" '$1 == h && /failed=/' "$out/$name.log" | grep -oE 'failed=[0-9]+' | cut -d= -f2
  }
  task() { # task LOG TASK_NAME: ok, changed, skipping or fatal
    awk -v t="TASK [nginx : $2]" 'index($0, t) == 1 { f = 1; next }
      f && /^(ok|changed|skipping|fatal|failed):/ { sub(/:.*/, ""); print; exit }' "$out/$1.log"
  }
  script() { # script NAME PUBLIC_IPV6: the setup script as the docs run it; prints its exit code
    local rc=0
    g run_script /tmp/setup-nginx-proxy-wss.sh PUBLIC_IP="$ipv4" PUBLIC_IPV6="$2" \
      LEGO_SERVER="$acme_server" MODE=entry-gateway > "$out/$1.log" 2>&1 || rc=$?
    echo "$rc"
  }
  # every address serves the live certificate on 8443 and 9001 without SNI, and it is P-384
  served_p384() {
    local info="$1" fp address port
    fp="$(field "$info" file 3)"
    [[ "$(field "$info" file 2)" == secp384r1 && -n "$fp" && "$fp" != none ]] || return 1
    for address in "$ipv4" "$ipv6"; do
      for port in 8443 9001; do
        [[ "$(field "$info" "$address:$port" 3)" == "$fp" ]] || return 1
      done
    done
  }
  # both addresses (sorted), and the 40-day lifetime of the shortlived profile in guest.sh setup
  covers_both() { [[ "$(field "$1" file 4)" == "$ipv4,$ipv6" && "$(field "$1" file 5)" == 40 ]]; }
  # ML-KEM without SNI, from this machine's OpenSSL 3.5 through the forwarded 8443
  groups_ok() {
    local output
    if [[ "$expect" == pq ]]; then
      output="$(openssl s_client -connect "127.0.0.1:$host_https_port" -noservername -tls1_3 -groups X25519MLKEM768 </dev/null 2>&1 || true)"
      grep -q 'Negotiated TLS1.3 group: X25519MLKEM768' <<<"$output"
    else
      output="$(openssl s_client -connect "127.0.0.1:$host_https_port" -noservername -tls1_3 -groups X25519MLKEM768:X25519 </dev/null 2>&1 || true)"
      grep -q 'Peer Temp Key: X25519' <<<"$output"
    fi
  }
  phase2_check() { # phase2_check NAME: phase2.sh in the VM, against the VM's own addresses
    vm_ssh "sudo bash /tmp/guest.sh pebble_root > /tmp/pebble-root.pem && CA_FILE=/tmp/pebble-root.pem GATEWAY_HOSTNAME=$test_hostname bash /tmp/phase2.sh $ipv4 $ipv6 8443" > "$out/$1.txt" 2>&1
  }
  wait_lock_released() {
    for _ in $(seq 1 60); do
      [[ -n "$(g lock_released)" ]] && return 0
      sleep 1
    done
  }
  lego_installed() { vm_ssh "/usr/local/bin/lego --version 2>/dev/null || echo absent"; }
  issued() { g pebble_issued; }

  echo "== $distro ($vm, expect $expect)"
  current_out="$out"
  if ! start_vm "$distro" "$out" 8443 "$vm"; then
    record vm FAIL "the VM did not start, see $out/console.log"
    return 1
  fi

  vm_copy "$here/guest.sh" /tmp/guest.sh
  vm_copy "$(pebble_binary)" /tmp/pebble
  vm_copy "$setup_script" /tmp/setup-nginx-proxy-wss.sh
  vm_copy "$here/nym-node-stub.py" /tmp/nym-node-stub.py
  vm_copy "$phase2" /tmp/phase2.sh
  if ! g setup /tmp/pebble > "$out/guest-setup.log" 2>&1; then
    record vm FAIL "Pebble setup failed, see $out/guest-setup.log"
    return 1
  fi
  ipv6="$(g ipv6_address)"
  ipv6_noncanonical="$(python3 -I -c 'import ipaddress, sys; print(ipaddress.ip_address(sys.argv[1]).exploded.upper())' "$ipv6")"
  # nginx is in the role's and the script's package list; the stub needs nothing else
  g stub_install /tmp/nym-node-stub.py "$ipv4,$ipv6" > "$out/stub-install.log" 2>&1
  record addresses INFO "ipv4=$ipv4 ipv6=$ipv6 noncanonical=$ipv6_noncanonical"

  local failed info before after state units r rc n released mtime calls new_calls ok1

  # 1b. a wrong pinned SHA-256: the download fails and nothing is installed
  write_inventory "$ipv6"
  failed="$(play 1b-pin-mismatch -e '{"lego_sha256": {"arm64": "0000000000000000000000000000000000000000000000000000000000000000", "amd64": "0000000000000000000000000000000000000000000000000000000000000000"}}')"
  r="$(lego_installed)"
  ok1="$(task 1b-pin-mismatch 'Download the lego release tarball and check its SHA-256')"
  check 1b-pin-mismatch "$({ [ "$failed" -ge 1 ] && [[ "$ok1" == fatal && "$r" == absent ]]; } && echo 0 || echo 1)" \
    "failed=$failed download=$ok1 lego=$r"

  # 1. first run: lego from the pin, the IP certificate from Pebble, served without SNI
  failed="$(play 1-first)"
  info="$(g ip_cert_info "$ipv4" "$ipv6")"
  echo "$info" > "$out/1-cert.txt"
  g versions > "$out/versions.txt" 2>&1
  r="$(lego_installed)"
  state="$(g stub_state)"
  ok1=0
  [[ "$failed" == 0 && "$(task 1-first 'Download the lego release tarball and check its SHA-256')" == changed && "$r" == "lego version $lego_version "* ]] || ok1=1
  # no other lego run holds the lock, so no wait message
  [[ "$(task 1-first 'Report the wait for the lego lock')" == skipping ]] || ok1=1
  served_p384 "$info" && covers_both "$info" || ok1=1
  groups_ok || ok1=1
  [[ "$(g ip_redirect "$ipv4")" == "https://$ipv4:8443/" && "$(g ip_redirect "$ipv6")" == "https://[$ipv6]:8443/" ]] || ok1=1
  [[ "$(g nginx_ports)" != *" 443 "* && "$(g nginx_ports)" == *" 8443 "* ]] || ok1=1
  [[ "$(kv "$state" config_wss)" == 9001 && "$(kv "$state" api_wss)" == 9001 && "$(kv "$state" starts)" == 2 ]] || ok1=1
  check 1-ip-cert "$ok1" "failed=$failed lego=${r%% linux*} $(one_line "$info") groups=$(ok groups_ok) redirect=$(g ip_redirect "$ipv4") ports=[$(g nginx_ports)] $state"

  # 6a. phase2.sh passes on the good setup
  phase2_check 6a-phase2-good; rc=$?
  check 6a-phase2-good "$rc" "phase2.sh rc=$rc, see $out/6a-phase2-good.txt"

  # 3a. second run with the same addresses: no new order, no restart
  before="$(issued)"
  units="$(g renew_units)"
  n="$(kv "$state" starts)"
  failed="$(play 3a-second-run)"
  after="$(issued)"
  state="$(g stub_state)"
  check 3a-second-run "$({ [ "$failed" == 0 ] && [[ "$(task 3a-second-run 'Request the IP address certificate for all addresses')" == skipping && "$after" == "$before" && "$(g renew_units)" == "$units" && "$(kv "$state" starts)" == "$n" ]]; } && echo 0 || echo 1)" \
    "failed=$failed request=$(task 3a-second-run 'Request the IP address certificate for all addresses') issued=$before->$after $state"

  # 3b. the same IPv6 address in upper case and uncompressed, as an extra var, which set_fact
  # cannot override: still no new order
  failed="$(play 3b-noncanonical -e "public_ipv6=$ipv6_noncanonical")"
  after="$(issued)"
  state="$(g stub_state)"
  check 3b-noncanonical "$({ [ "$failed" == 0 ] && [[ "$(task 3b-noncanonical 'Request the IP address certificate for all addresses')" == skipping && "$after" == "$before" && "$(g renew_units)" == "$units" && "$(kv "$state" config_ips)" == "$ipv4,$ipv6" && "$(kv "$state" starts)" == "$n" ]]; } && echo 0 || echo 1)" \
    "failed=$failed extra_var=$ipv6_noncanonical request=$(task 3b-noncanonical 'Request the IP address certificate for all addresses') issued=$before->$after $state"

  # 2. lego-renew.service: the unit, a run, a forced renewal, and a run while the lock is held
  units="$(g renew_units)"
  echo "$units" > "$out/2-units.txt"
  local r_run r_force r_held
  r_run="$(g renew_unit 2> "$out/2-run.log")"
  before="$(g ip_cert_info "$ipv4" "$ipv6")"
  g renew_force on
  r_force="$(g renew_unit 2> "$out/2-force.log")"
  g renew_force off
  after="$(g ip_cert_info "$ipv4" "$ipv6")"
  g lock_hold 30
  r_held="$(g renew_unit 2> "$out/2-held.log")"
  ok1=0
  [[ "$(line "$units" exec)" == "flock -n -E 0 /run/lock/lego.lock /usr/local/bin/lego run "*" -d $ipv4 -d $ipv6" ]] || ok1=1
  [[ "$(sed -n 's/^post=//p' <<<"$units")" == "systemctl reload nginx" && "$(sed -n 's/^timer=//p' <<<"$units")" == enabled/active ]] || ok1=1
  [[ "$(kv "$r_run" rc)" == 0 && "$(kv "$r_run" lego_lines)" -gt 0 && "$(kv "$r_run" nginx_reloads)" -ge 1 ]] || ok1=1
  [[ "$(kv "$r_force" rc)" == 0 && "$(field "$after" file 3)" != "$(field "$before" file 3)" ]] || ok1=1
  served_p384 "$after" && covers_both "$after" || ok1=1
  [[ "$(kv "$r_held" rc)" == 0 && "$(kv "$r_held" result)" == success && "$(kv "$r_held" lego_lines)" == 0 ]] || ok1=1
  check 2-renew-unit "$ok1" "$(one_line "$(sed -n 's/^exec=.*run /exec=... /p; /^post=/p; /^timer=/p' <<<"$units")") run:[$r_run] forced:[$r_force] new_cert=$([[ "$(field "$after" file 3)" != "$(field "$before" file 3)" ]] && echo yes || echo no) served_p384=$(ok served_p384 "$after") held:[$r_held]"
  wait_lock_released

  # 2b. the role waits for the lock: an order while another process holds it
  g lock_hold 25
  g remove_ip_cert
  failed="$(play 2b-role-waits)"
  released="$(g lock_released)"
  mtime="$(g cert_mtime)"
  info="$(g ip_cert_info "$ipv4" "$ipv6")"
  # the role reports the wait before it blocks on the lock
  local wait_task wait_message=no
  wait_task="$(task 2b-role-waits 'Report the wait for the lego lock')"
  grep -q "Waiting for the lego lock /run/lock/lego.lock" "$out/2b-role-waits.log" && wait_message=yes
  check 2b-role-waits "$({ [ "$failed" == 0 ] && [[ "$wait_task" == ok && "$wait_message" == yes ]] && [[ -n "$released" ]] && awk -v m="$mtime" -v r="$released" 'BEGIN { exit !(m > r) }' && served_p384 "$info"; } && echo 0 || echo 1)" \
    "failed=$failed wait_report=$wait_task wait_message=$wait_message lock_released=$released cert_written=$mtime served_p384=$(ok served_p384 "$info")"

  # 6b. phase2.sh fails on a wrong certificate and with nginx stopped
  local rc_wrong rc_stopped rc_back
  g break_cert on "$ipv4"
  phase2_check 6b-phase2-wrong-cert; rc_wrong=$?
  g break_cert off
  vm_ssh sudo systemctl stop nginx
  phase2_check 6b-phase2-nginx-stopped; rc_stopped=$?
  vm_ssh sudo systemctl start nginx
  phase2_check 6b-phase2-restored; rc_back=$?
  check 6b-phase2-broken "$({ [ "$rc_wrong" != 0 ] && [[ "$rc_stopped" != 0 && "$rc_back" == 0 ]]; } && echo 0 || echo 1)" \
    "wrong_cert_rc=$rc_wrong ($(grep -m1 FAIL "$out/6b-phase2-wrong-cert.txt" || true)) nginx_stopped_rc=$rc_stopped restored_rc=$rc_back"

  # 4. partial coverage on a gateway that announces WSS: an IPv6 address that cannot be
  # validated. The play fails with the coverage error and the lego error, the covered address
  # is written back, and nym-node is restarted so that it announces only that address
  calls="$(kv "$(g stub_state)" calls)"
  n="$(kv "$(g stub_state)" starts)"
  write_inventory "$unreachable_ipv6"
  failed="$(play 4-partial)"
  state="$(g stub_state)"
  new_calls="$(g stub_calls "$calls")"
  check 4-partial "$({ [ "$failed" == 1 ] && grep -q "does not cover .*$unreachable_ipv6" "$out/4-partial.log" && grep -q 'wrote the covered addresses back' "$out/4-partial.log" \
    && [[ "$(kv "$state" config_ips)" == "$ipv4" && "$(kv "$state" config_wss)" == 9001 && "$(kv "$state" starts)" == "$((n + 1))" && "$(kv "$state" api_ips)" == "$ipv4" ]] \
    && [[ "$(grep -c . <<<"$new_calls")" == 1 && "$new_calls" == *"--public-ips $ipv4" && "$new_calls" != *announce-wss-port* ]]; } && echo 0 || echo 1)" \
    "failed=$failed error=$(grep -o 'The IP address certificate does not cover[^"]*' "$out/4-partial.log" | head -n1 | cut -c1-200) $state stub_calls=[$(one_line "$new_calls")]"
  write_inventory "$ipv6"

  # 5. the setup script on a reset host, with the same steps
  g reset_phase2 > "$out/5-reset.log" 2>&1
  g stub_install /tmp/nym-node-stub.py "$ipv4,$ipv6" >> "$out/5-reset.log" 2>&1

  rc="$(script 5a-script-first "$ipv6")"
  info="$(g ip_cert_info "$ipv4" "$ipv6")"
  r="$(lego_installed)"
  state="$(g stub_state)"
  phase2_check 5a-phase2; local acc=$?
  ok1=0
  [[ "$rc" == 0 && "$r" == "lego version $lego_version "* ]] || ok1=1
  served_p384 "$info" && covers_both "$info" || ok1=1
  groups_ok || ok1=1
  [[ "$(g ip_redirect "$ipv4")" == "https://$ipv4:8443/" && "$(g nginx_ports)" != *" 443 "* && "$(g nginx_ports)" == *" 8443 "* ]] || ok1=1
  [[ "$(kv "$state" config_wss)" == 9001 && "$(kv "$state" api_wss)" == 9001 && "$(kv "$state" starts)" == 2 && $acc == 0 ]] || ok1=1
  check 5a-script-first "$ok1" "rc=$rc lego=${r%% linux*} $(one_line "$info") groups=$(ok groups_ok) redirect=$(g ip_redirect "$ipv4") ports=[$(g nginx_ports)] $state phase2=$acc"

  before="$(issued)"
  units="$(g renew_units)"
  n="$(kv "$state" starts)"
  rc="$(script 5b-script-noncanonical "$ipv6_noncanonical")"
  after="$(issued)"
  state="$(g stub_state)"
  check 5b-script-noncanonical "$({ [ "$rc" == 0 ] && [[ "$after" == "$before" && "$(g renew_units)" == "$units" && "$(kv "$state" config_ips)" == "$ipv4,$ipv6" && "$(kv "$state" starts)" == "$n" ]] && ! grep -q 'Requesting Let.s Encrypt certificate for 10' "$out/5b-script-noncanonical.log"; } && echo 0 || echo 1)" \
    "rc=$rc issued=$before->$after $state"

  units="$(g renew_units)"
  r_run="$(g renew_unit 2> "$out/5c-run.log")"
  g lock_hold 30
  r_held="$(g renew_unit 2> "$out/5c-held.log")"
  check 5c-script-renew-unit "$({ [ "$(kv "$r_run" rc)" == 0 ] && [[ "$(line "$units" exec)" == "flock -n -E 0 /run/lock/lego.lock /usr/local/bin/lego run "*" -d $ipv4 -d $ipv6" \
    && "$(sed -n 's/^post=//p' <<<"$units")" == "systemctl reload nginx" && "$(sed -n 's/^timer=//p' <<<"$units")" == enabled/active \
    && "$(kv "$r_run" lego_lines)" -gt 0 && "$(kv "$r_run" nginx_reloads)" -ge 1 && "$(kv "$r_held" rc)" == 0 && "$(kv "$r_held" lego_lines)" == 0 ]]; } && echo 0 || echo 1)" \
    "run:[$r_run] held:[$r_held]"
  wait_lock_released

  g lock_hold 25
  g remove_ip_cert
  rc="$(script 5d-script-waits "$ipv6")"
  released="$(g lock_released)"
  mtime="$(g cert_mtime)"
  info="$(g ip_cert_info "$ipv4" "$ipv6")"
  wait_message=no
  grep -q "Waiting for the lego lock /run/lock/lego.lock" "$out/5d-script-waits.log" && wait_message=yes
  check 5d-script-waits "$({ [ "$rc" == 0 ] && [[ "$wait_message" == yes ]] && [[ -n "$released" ]] && awk -v m="$mtime" -v r="$released" 'BEGIN { exit !(m > r) }' && served_p384 "$info"; } && echo 0 || echo 1)" \
    "rc=$rc wait_message=$wait_message lock_released=$released cert_written=$mtime served_p384=$(ok served_p384 "$info")"

  calls="$(kv "$(g stub_state)" calls)"
  n="$(kv "$(g stub_state)" starts)"
  rc="$(script 5e-script-partial "$unreachable_ipv6")"
  state="$(g stub_state)"
  new_calls="$(g stub_calls "$calls")"
  check 5e-script-partial "$({ [ "$rc" == 1 ] && grep -q "does not cover .*$unreachable_ipv6" "$out/5e-script-partial.log" \
    && [[ "$(kv "$state" config_ips)" == "$ipv4" && "$(kv "$state" config_wss)" == 9001 && "$(kv "$state" starts)" == "$((n + 1))" && "$(kv "$state" api_ips)" == "$ipv4" ]] \
    && [[ "$(grep -c . <<<"$new_calls")" == 1 && "$new_calls" == *"--public-ips $ipv4" && "$new_calls" != *announce-wss-port* ]]; } && echo 0 || echo 1)" \
    "rc=$rc $state stub_calls=[$(one_line "$new_calls")]"

  # a fresh gateway with no WSS port: no write-back, no announcement
  g reset_phase2 >> "$out/5-reset.log" 2>&1
  g stub_install /tmp/nym-node-stub.py "$ipv4,$unreachable_ipv6" >> "$out/5-reset.log" 2>&1
  rc="$(script 5f-script-partial-fresh "$unreachable_ipv6")"
  state="$(g stub_state)"
  new_calls="$(g stub_calls 0)"
  info="$(g ip_cert_info "$ipv4")"
  check 5f-script-partial-fresh "$({ [ "$rc" == 1 ] && grep -q 'did not announce WSS' "$out/5f-script-partial-fresh.log" \
    && [[ "$(kv "$state" config_wss)" == 0 && "$(kv "$state" config_ips)" == "$ipv4,$unreachable_ipv6" && -z "$new_calls" && "$(field "$info" file 4)" == "$ipv4" ]]; } && echo 0 || echo 1)" \
    "rc=$rc sans=$(field "$info" file 4) $state stub_calls=[$(one_line "$new_calls")]"

  # 5g. a node with its own id next to an old default-nym-node folder: the script announces
  # WSS on the node's own config, by --config-file, and leaves the other folder as it is
  g reset_phase2 >> "$out/5-reset.log" 2>&1
  g stub_install /tmp/nym-node-stub.py "$ipv4,$ipv6" custom >> "$out/5-reset.log" 2>&1
  local default_before default_after
  default_before="$(g stub_config_sum default-nym-node)"
  rc="$(script 5g-script-custom-id "$ipv6")"
  state="$(g stub_state custom)"
  new_calls="$(g stub_calls 0)"
  default_after="$(g stub_config_sum default-nym-node)"
  check 5g-script-custom-id "$({ [ "$rc" == 0 ] && [[ "$(kv "$state" config_ips)" == "$ipv4,$ipv6" && "$(kv "$state" config_wss)" == 9001 && "$(kv "$state" api_wss)" == 9001 ]] \
    && [[ -n "$default_before" && "$default_after" == "$default_before" ]] \
    && [[ -n "$new_calls" && "$new_calls" != *"--id "* ]] && ! grep -qv -e "--config-file /root/.nym/nym-nodes/custom/config/config.toml " <<<"$new_calls"; } && echo 0 || echo 1)" \
    "rc=$rc $state default_config=$([[ "$default_after" == "$default_before" ]] && echo unchanged || echo CHANGED) stub_calls=[$(one_line "$new_calls")]"

  record versions INFO "$(one_line "$(cat "$out/versions.txt")") lego=$lego_version"
}

trap delete_vm EXIT
prepare
for distro in "${distros[@]}"; do
  # a failed step must not stop the checks that follow it
  set +e
  run_distro "$distro"
  set -e
  delete_vm
done
echo
echo "results: $work/results.tsv"
if [[ "$failures" -gt 0 ]]; then
  echo "$failures check(s) failed" >&2
  exit 1
fi
