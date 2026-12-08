#!/usr/bin/env bash
# Phase 1 acceptance run of the nginx role and setup-nginx-proxy-wss.sh on QEMU VMs, with
# Pebble as the ACME server. See README.md.
#
# Usage: run.sh [DISTRO...]   (default: all five)
# Exits non-zero when a check fails or a VM does not start.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../../../.." && pwd)"
playbooks="$repo/ansible/nym-node/playbooks"
phase1="$repo/ansible/nym-node/tests/acceptance/phase1.sh"
setup_script="$repo/scripts/nym-node-setup/setup-nginx-proxy-wss.sh"

work="${VMTEST_DIR:-${TMPDIR:-/tmp}/nym-nginx-vmtest}"
pebble_version="${PEBBLE_VERSION:-v2.10.3}"
script_distros="${SCRIPT_DISTROS:-debian-13 ubuntu-22.04}"
keep_vm="${KEEP_VM:-0}"
test_hostname=gw.nymtls.test
ansible_playbook=(uvx --from 'ansible-core==2.18.*' ansible-playbook)
ansible_galaxy=(uvx --from 'ansible-core==2.18.*' ansible-galaxy)
# deploy.yml uses the ufw module from community.general, which ansible-core does not bundle
export ANSIBLE_COLLECTIONS_PATH="$work/collections"

# host ports forwarded into the VM; phase1.sh always checks 9001, so one VM runs at a time
ssh_port=10022
host_https_port=10443
firmware_dir="${QEMU_FIRMWARE_DIR:-/opt/homebrew/share/qemu}"
ssh_key="$work/id_ed25519"
# no ControlMaster: it needs a Unix socket, and plain connections are enough here
ssh_opts=(-i "$ssh_key" -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null
  -o LogLevel=ERROR -o ControlMaster=no -o ConnectTimeout=5)

all_distros=(debian-12 debian-13 ubuntu-22.04 ubuntu-24.04 ubuntu-26.04)
if [[ $# -gt 0 ]]; then distros=("$@"); else distros=("${all_distros[@]}"); fi
# a kept VM holds the forwarded ports, so the next VM could not start
if [[ "$keep_vm" == 1 && ${#distros[@]} -gt 1 ]]; then
  echo "KEEP_VM=1 needs exactly one distro, got: ${distros[*]}" >&2
  exit 2
fi
failures=0

# OpenSSL 3.5 or later, so ML-KEM is expected
expect_for() {
  case "$1" in
    debian-13|ubuntu-26.04) echo pq ;;
    *) echo classical ;;
  esac
}

# the node HTTPS site is on 8443 on every node
https_port=8443

# one distro runs as a WireGuard gateway, the others as entry gateways managed by ufw
wireguard_for() {
  case "$1" in
    ubuntu-26.04) echo true ;;
    *) echo false ;;
  esac
}

# the arm64 cloud images that Lima's templates use
image_url() {
  case "$1" in
    debian-12) echo https://cloud.debian.org/images/cloud/bookworm/latest/debian-12-genericcloud-arm64.qcow2 ;;
    debian-13) echo https://cloud.debian.org/images/cloud/trixie/latest/debian-13-genericcloud-arm64.qcow2 ;;
    ubuntu-22.04) echo https://cloud-images.ubuntu.com/releases/jammy/release/ubuntu-22.04-server-cloudimg-arm64.img ;;
    ubuntu-24.04) echo https://cloud-images.ubuntu.com/releases/noble/release/ubuntu-24.04-server-cloudimg-arm64.img ;;
    ubuntu-26.04) echo https://cloud-images.ubuntu.com/releases/resolute/release/ubuntu-26.04-server-cloudimg-arm64.img ;;
    *) return 1 ;;
  esac
}

base_image() {
  local file="$work/images/$1.qcow2" url
  url="$(image_url "$1")" || return 1
  if [[ ! -s "$file" ]]; then
    mkdir -p "$work/images"
    curl -fsSL -o "$file.part" "$url" && mv "$file.part" "$file" || return 1
  fi
  echo "$file"
}

pebble_binary() {
  local dir="$work/pebble-$pebble_version"
  if [[ ! -x "$dir/pebble" ]]; then
    mkdir -p "$dir"
    curl -fsSL "https://github.com/letsencrypt/pebble/releases/download/${pebble_version}/pebble-linux-arm64.tar.gz" \
      | tar -xz -C "$dir" --strip-components 3 pebble-linux-arm64/linux/arm64/pebble
  fi
  echo "$dir/pebble"
}

vm_ssh() { ssh "${ssh_opts[@]}" -p "$ssh_port" nymtest@127.0.0.1 "$@"; }
vm_copy() { scp -q "${ssh_opts[@]}" -P "$ssh_port" "$1" "nymtest@127.0.0.1:$2"; }

# boot a VM from an overlay on the cloud image; cloud-init reads its seed from a "cidata"
# ISO (the HTTP NoCloud seed does not work with the cloud-init 22.4 of Debian 12)
start_vm() {
  local distro="$1" out="$2" guest_https_port="$3" name="$4" image
  image="$(base_image "$distro")" || return 1
  qemu-img create -q -f qcow2 -F qcow2 -b "$image" "$out/disk.qcow2" 20G || return 1
  cp "$firmware_dir/edk2-arm-vars.fd" "$out/vars.fd"

  mkdir -p "$out/seed"
  printf 'instance-id: %s\nlocal-hostname: %s\n' "$name" "$name" > "$out/seed/meta-data"
  : > "$out/seed/vendor-data"
  cat > "$out/seed/user-data" <<EOF
#cloud-config
users:
  - name: nymtest
    sudo: ALL=(ALL) NOPASSWD:ALL
    shell: /bin/bash
    ssh_authorized_keys:
      - $(cat "$ssh_key.pub")
ssh_pwauth: false
EOF
  hdiutil makehybrid -quiet -o "$out/seed.iso" -iso -joliet -default-volume-name cidata "$out/seed" || return 1

  qemu-system-aarch64 -M virt -accel hvf -cpu host -smp 4 -m 4096 \
    -display none -monitor none -serial "file:$out/console.log" \
    -drive "if=pflash,format=raw,readonly=on,file=$firmware_dir/edk2-aarch64-code.fd" \
    -drive "if=pflash,format=raw,file=$out/vars.fd" \
    -drive "if=virtio,format=qcow2,file=$out/disk.qcow2" \
    -drive "if=virtio,format=raw,readonly=on,file=$out/seed.iso" \
    -nic "user,model=virtio-net-pci,hostfwd=tcp:127.0.0.1:${ssh_port}-:22,hostfwd=tcp:127.0.0.1:${host_https_port}-:${guest_https_port},hostfwd=tcp:127.0.0.1:9001-:9001" \
    -daemonize -pidfile "$out/qemu.pid" || return 1

  for _ in $(seq 1 120); do
    vm_ssh true 2>/dev/null && break
    sleep 5
  done
  vm_ssh cloud-init status --wait > /dev/null 2>&1
  vm_ssh true
}

stop_vm() {
  local out="$1"
  [[ -f "$out/qemu.pid" ]] && kill "$(cat "$out/qemu.pid")" 2>/dev/null
  sleep 2
  rm -f "$out/disk.qcow2" "$out/vars.fd" "$out/qemu.pid" "$out/seed.iso"
}

run_distro() {
  local distro="$1"
  local vm="nymtls-${distro//./}"
  local out="$work/$distro"
  local expect port="$https_port" inventory
  expect="$(expect_for "$distro")"
  # a VM that an earlier KEEP_VM=1 run left up still holds the forwarded ports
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
  g() { vm_ssh sudo TEST_HOSTNAME="$test_hostname" bash /tmp/guest.sh "$@"; }

  # the role, as an operator runs it with -t nginx; prints the recap's failed= count
  play() {
    local name="$1"
    (cd "$playbooks" && ANSIBLE_NOCOLOR=1 ANSIBLE_SSH_ARGS="-o ControlMaster=no" \
      "${ansible_playbook[@]}" deploy.yml -v -i "$inventory" -t nginx) > "$out/$name.log" 2>&1 || true
    awk -v h="$vm" '$1 == h && /failed=/' "$out/$name.log" | grep -oE 'failed=[0-9]+' | cut -d= -f2
  }
  task() { # task LOG TASK_NAME: ok, changed, skipping or fatal
    awk -v t="TASK [nginx : $2]" 'index($0, t) == 1 { f = 1; next }
      f && /^(ok|changed|skipping|fatal|failed):/ { sub(/:.*/, ""); print; exit }' "$out/$1.log"
  }
  field() { awk -v k="$2" '$1 == k { print $'"$3"' }' <<<"$1"; } # field CERT_INFO ROW COLUMN
  phase1_check() {
    bash "$phase1" 127.0.0.1 "$host_https_port" "$expect" > "$out/$1.txt" 2>&1
  }
  served_p384() { # every port serves the live certificate, and it is P-384
    local info="$1"
    [[ "$(field "$info" file 2)" == secp384r1 ]] &&
      [[ "$(field "$info" "$port" 3)" == "$(field "$info" file 3)" ]] &&
      [[ "$(field "$info" 9001 3)" == "$(field "$info" file 3)" ]]
  }
  one_line() { tr '\n' ' ' <<<"$1"; }

  echo "== $distro ($vm, expect $expect, HTTPS port $port)"
  current_out="$out"
  if ! start_vm "$distro" "$out" "$port" "$vm"; then
    record vm FAIL "the VM did not start, see $out/console.log"
    return 1
  fi

  vm_copy "$here/guest.sh" /tmp/guest.sh
  vm_copy "$(pebble_binary)" /tmp/pebble
  vm_copy "$setup_script" /tmp/setup-nginx-proxy-wss.sh
  if ! g setup /tmp/pebble > "$out/guest-setup.log" 2>&1; then
    record vm FAIL "Pebble setup failed, see $out/guest-setup.log"
    return 1
  fi

  inventory="$out/inventory"
  cat > "$inventory" <<EOF
[nym_nodes]
$vm ansible_host=127.0.0.1 ansible_port=$ssh_port ansible_user=nymtest ansible_ssh_private_key_file=$ssh_key ansible_ssh_common_args='-o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null' hostname=$test_hostname email=ops@nymtls.test mode=entry-gateway wireguard_enabled=$(wireguard_for "$distro")
EOF

  local failed info before after poll status p384 acc

  # 1. first deploy
  failed="$(play 1-first-deploy)"
  info="$(g cert_info "$port" 9001)"
  echo "$info" > "$out/1-cert.txt"
  g versions | tee "$out/versions.txt" | sed "s/^/  /"
  served_p384 "$info"; p384=$?
  phase1_check 1-phase1; acc=$?
  check 1-first-deploy "$([[ "$failed" == 0 && $p384 == 0 && $acc == 0 ]] && echo 0 || echo 1)" \
    "failed=$failed request=$(task 1-first-deploy 'Obtain or keep the certificate') $(one_line "$info") phase1=$acc"

  # 6. group negotiation and the upgrade message
  local message=1 snippet=1
  grep -q 'This host has no post-quantum key exchange' "$out/1-first-deploy.log" && message=0
  g has_pq_snippet && snippet=0
  if [[ "$expect" == pq ]]; then
    check 6-groups "$([[ $acc == 0 && $message == 1 && $snippet == 0 ]] && echo 0 || echo 1)" \
      "phase1.sh pq=$acc message_printed=$((1 - message)) ssl_ecdh_curve=$((1 - snippet))"
  else
    check 6-groups "$([[ $acc == 0 && $message == 0 && $snippet == 1 ]] && echo 0 || echo 1)" \
      "phase1.sh classical=$acc message_printed=$((1 - message)) ssl_ecdh_curve=$((1 - snippet))"
  fi

  # 2a. second run on a P-384 certificate: no renewal
  before="$(field "$info" file 3)"
  failed="$(play 2a-second-run)"
  info="$(g cert_info "$port" 9001)"
  status="$(task 2a-second-run 'Obtain or keep the certificate')/$(task 2a-second-run 'Re-issue the certificate once with a P-384 key')"
  check 2a-second-run "$([[ "$failed" == 0 && "$status" == ok/skipping && "$(field "$info" file 3)" == "$before" ]] && echo 0 || echo 1)" \
    "failed=$failed request/reissue=$status not_yet_due=$(grep -c 'not yet due for renewal' "$out/2a-second-run.log")"

  # 3. forced renewal, as the distro timer runs it
  before="$(field "$info" file 3)"
  local renew_rc
  g renew > "$out/3-renew.log" 2>&1; renew_rc=$?
  info="$(g cert_info "$port" 9001)"
  served_p384 "$info"; p384=$?
  check 3-renewal "$([[ $renew_rc == 0 && $p384 == 0 && "$(field "$info" file 3)" != "$before" ]] && echo 0 || echo 1)" \
    "renew_rc=$renew_rc $(one_line "$info")"

  # 2b. RSA certificate from the distro certbot, then the new role while TLS is probed
  g make_rsa "$port" 9001 > "$out/2b-make-rsa.log" 2>&1
  info="$(g cert_info "$port" 9001)"
  echo "$info" > "$out/2b-rsa-cert.txt"
  g poll_start "$port" 9001
  failed="$(play 2b-reissue)"
  poll="$(g poll_stop)"
  echo "$poll" > "$out/2b-poll.txt"
  after="$(g cert_info "$port" 9001)"
  served_p384 "$after"; p384=$?
  status="$(task 2b-reissue 'Obtain or keep the certificate')/$(task 2b-reissue 'Re-issue the certificate once with a P-384 key')"
  phase1_check 2b-phase1; acc=$?
  check 2b-reissue "$([[ "$(field "$info" file 2)" == rsa && "$failed" == 0 && "$status" == skipping/changed && $p384 == 0 && $acc == 0 && "$(head -n1 <<<"$poll")" == *" down_during_certbot=0" ]] && echo 0 || echo 1)" \
    "before=$(field "$info" file 2) failed=$failed request/reissue=$status $(one_line "$after") $(head -n1 <<<"$poll") phase1=$acc"

  before="$(field "$after" file 3)"
  failed="$(play 2c-after-reissue)"
  info="$(g cert_info "$port" 9001)"
  status="$(task 2c-after-reissue 'Obtain or keep the certificate')/$(task 2c-after-reissue 'Re-issue the certificate once with a P-384 key')"
  check 2c-no-second-reissue "$([[ "$failed" == 0 && "$status" == ok/skipping && "$(field "$info" file 3)" == "$before" ]] && echo 0 || echo 1)" \
    "failed=$failed request/reissue=$status not_yet_due=$(grep -c 'not yet due for renewal' "$out/2c-after-reissue.log")"

  # 8. a node from before the move to 8443: HTTPS on 443 and a port 80 redirect to 443
  local ports_before ports location ufw ufw_ok=1
  g make_443_site > "$out/8-make-443.log" 2>&1
  ports_before="$(g nginx_ports)"
  failed="$(play 8-move-to-8443)"
  ports="$(g nginx_ports)"
  location="$(g redirect_location)"
  ufw="$(g ufw_allows "$port")"
  phase1_check 8-phase1; acc=$?
  # the role opens 8443 in ufw only on nodes that the Network Tunnel Manager does not manage
  if [[ "$(wireguard_for "$distro")" == true ]]; then [[ "$ufw" != yes ]] && ufw_ok=0; else [[ "$ufw" != no ]] && ufw_ok=0; fi
  check 8-move-to-8443 "$([[ "$ports_before" == *" 443 "* && "$failed" == 0 && "$ports" == *" 8443 "* && "$ports" != *" 443 "* \
    && "$location" == "https://$test_hostname:8443/" && $ufw_ok == 0 && $acc == 0 ]] && echo 0 || echo 1)" \
    "before=[$ports_before] failed=$failed after=[$ports] location=$location ufw=$ufw phase1=$acc"

  # 7. a re-issue that keeps the old key: one forced renewal, then the reported problem on
  # every run, until the cause is fixed and the marker deleted
  local kept_msg='certbot kept the old key' r7 status_b info_b marker marker_b failed_b ok7
  g make_rsa "$port" 9001 > "$out/7-make-rsa.log" 2>&1
  g keep_key on
  before="$(g cert_info "$port" 9001)"
  failed="$(play 7a-kept-key)"
  info="$(g cert_info "$port" 9001)"
  status="$(task 7a-kept-key 'Re-issue the certificate once with a P-384 key')"
  marker="$(g marker_exists && echo yes || echo no)"
  failed_b="$(play 7b-kept-key-again)"
  info_b="$(g cert_info "$port" 9001)"
  status_b="$(task 7b-kept-key-again 'Obtain or keep the certificate')/$(task 7b-kept-key-again 'Re-issue the certificate once with a P-384 key')"
  marker_b="$(g marker_exists && echo yes || echo no)"
  ok7="$(grep -q "FAILED.*$kept_msg" "$out/7a-kept-key.log" && [[ "$failed" == 1 && "$status" == changed && "$(field "$info" file 2)" == rsa && "$(field "$info" "$port" 2)" == rsa && "$marker" == yes \
    && "$failed_b" == 1 && "$status_b" == skipping/skipping && "$info_b" == "$info" && "$marker_b" == yes ]] \
    && grep -q "FAILED.*$kept_msg" "$out/7b-kept-key-again.log"; echo $?)"
  r7="first: failed=$failed reissue=$status key=$(field "$info" file 2) served=$(field "$info" "$port" 2) marker=$marker; second: failed=$failed_b request/reissue=$status_b same_cert=$([[ "$info_b" == "$info" ]] && echo yes || echo no) marker=$marker_b"
  g keep_key off
  g marker_remove
  failed="$(play 7c-fixed)"
  info="$(g cert_info "$port" 9001)"
  status="$(task 7c-fixed 'Re-issue the certificate once with a P-384 key')"
  marker="$(g marker_exists && echo yes || echo no)"
  served_p384 "$info"; p384=$?
  [[ "$failed" == 0 && "$status" == changed && $p384 == 0 && "$marker" == no ]] || ok7=1
  check 7-kept-key "$ok7" "$r7; fixed: failed=$failed reissue=$status p384=$p384 marker=$marker"

  # 4. certbot fails during the re-issue: the old certificate stays and nginx serves it
  local active
  g make_rsa "$port" 9001 > "$out/4-make-rsa.log" 2>&1
  before="$(g cert_info "$port" 9001)"
  echo "$before" > "$out/4-before.txt"
  g pebble_stop
  failed="$(play 4-failure)"
  after="$(g cert_info "$port" 9001)"
  echo "$after" > "$out/4-cert.txt"
  active="$(g nginx_active || true)"
  check 4-failure "$([[ "$failed" == 1 && "$after" == "$before" && "$(field "$after" "$port" 2)" == rsa && "$(field "$after" 9001 2)" == rsa && "$active" == active ]] \
    && grep -q "certbot failed on $vm" "$out/4-failure.log"; echo $?)" \
    "failed=$failed nginx=$active $(one_line "$after")"
  g pebble_start

  # 5. the setup script, on a reset host
  if [[ " $script_distros " == *" $distro "* ]]; then
    local rc message_ok=1 results ok
    g reset > "$out/5-reset.log" 2>&1
    g run_script /tmp/setup-nginx-proxy-wss.sh > "$out/5a-script-first.log" 2>&1; rc=$?
    info="$(g cert_info "$port" 9001)"
    served_p384 "$info"; p384=$?
    phase1_check 5a-phase1; acc=$?
    message=1
    grep -q 'This host has no post-quantum key exchange' "$out/5a-script-first.log" && message=0
    if [[ "$expect" == pq ]]; then [[ $message == 1 ]] && message_ok=0; else [[ $message == 0 ]] && message_ok=0; fi
    results="first: rc=$rc $(one_line "$info") phase1=$acc message_ok=$message_ok"
    ok=$(( rc != 0 || p384 != 0 || acc != 0 || message_ok != 0 ))

    before="$(field "$info" file 3)"
    g run_script /tmp/setup-nginx-proxy-wss.sh > "$out/5b-script-second.log" 2>&1; rc=$?
    info="$(g cert_info "$port" 9001)"
    results+="; second: rc=$rc same_cert=$([[ "$(field "$info" file 3)" == "$before" ]] && echo yes || echo no)"
    [[ $rc == 0 && "$(field "$info" file 3)" == "$before" ]] || ok=1

    g renew > "$out/5c-renew.log" 2>&1; rc=$?
    info="$(g cert_info "$port" 9001)"
    served_p384 "$info"; p384=$?
    results+="; renew: rc=$rc p384=$p384"
    [[ $rc == 0 && $p384 == 0 ]] || ok=1

    g make_rsa "$port" 9001 > "$out/5d-make-rsa.log" 2>&1
    info="$(g cert_info "$port" 9001)"
    g poll_start "$port" 9001
    g run_script /tmp/setup-nginx-proxy-wss.sh > "$out/5d-script-reissue.log" 2>&1; rc=$?
    poll="$(g poll_stop)"
    echo "$poll" > "$out/5d-poll.txt"
    after="$(g cert_info "$port" 9001)"
    served_p384 "$after"; p384=$?
    phase1_check 5d-phase1; acc=$?
    results+="; reissue: before=$(field "$info" file 2) rc=$rc p384=$p384 $(head -n1 <<<"$poll") phase1=$acc"
    [[ "$(field "$info" file 2)" == rsa && $rc == 0 && $p384 == 0 && $acc == 0 && "$(head -n1 <<<"$poll")" == *" down_during_certbot=0" ]] || ok=1

    # 7s. the script with a re-issue that keeps the old key
    local ok7s rc_b r7s
    g make_rsa "$port" 9001 > "$out/7s-make-rsa.log" 2>&1
    g keep_key on
    before="$(g cert_info "$port" 9001)"
    g run_script /tmp/setup-nginx-proxy-wss.sh > "$out/7s-a-script.log" 2>&1; rc=$?
    info="$(g cert_info "$port" 9001)"
    marker="$(g marker_exists && echo yes || echo no)"
    g run_script /tmp/setup-nginx-proxy-wss.sh > "$out/7s-b-script.log" 2>&1; rc_b=$?
    info_b="$(g cert_info "$port" 9001)"
    marker_b="$(g marker_exists && echo yes || echo no)"
    ok7s="$(grep -q "$kept_msg" "$out/7s-a-script.log" && [[ $rc == 1 && "$(field "$info" file 2)" == rsa && "$(field "$info" "$port" 2)" == rsa && "$marker" == yes \
      && $rc_b == 1 && "$info_b" == "$info" && "$marker_b" == yes ]] \
      && grep -q "$kept_msg" "$out/7s-b-script.log" && grep -q 'not forcing another one' "$out/7s-b-script.log"; echo $?)"
    r7s="first: rc=$rc key=$(field "$info" file 2) marker=$marker; second: rc=$rc_b same_cert=$([[ "$info_b" == "$info" ]] && echo yes || echo no) marker=$marker_b"
    g keep_key off
    g marker_remove
    g run_script /tmp/setup-nginx-proxy-wss.sh > "$out/7s-c-script.log" 2>&1; rc=$?
    info="$(g cert_info "$port" 9001)"
    marker="$(g marker_exists && echo yes || echo no)"
    served_p384 "$info"; p384=$?
    [[ $rc == 0 && $p384 == 0 && "$marker" == no ]] || ok7s=1
    check 7s-script-kept-key "$ok7s" "$r7s; fixed: rc=$rc p384=$p384 marker=$marker"

    # 8s. the move from 443 to 8443 with the script
    g make_443_site > "$out/8s-make-443.log" 2>&1
    ports_before="$(g nginx_ports)"
    g run_script /tmp/setup-nginx-proxy-wss.sh > "$out/8s-script.log" 2>&1; rc=$?
    ports="$(g nginx_ports)"
    location="$(g redirect_location)"
    phase1_check 8s-phase1; acc=$?
    check 8s-script-move-to-8443 "$([[ "$ports_before" == *" 443 "* && $rc == 0 && "$ports" == *" 8443 "* && "$ports" != *" 443 "* \
      && "$location" == "https://$test_hostname:8443/" && $acc == 0 ]] && echo 0 || echo 1)" \
      "before=[$ports_before] rc=$rc after=[$ports] location=$location phase1=$acc"

    g make_rsa "$port" 9001 > "$out/5e-make-rsa.log" 2>&1
    before="$(g cert_info "$port" 9001)"
    echo "$before" > "$out/5e-before.txt"
    g pebble_stop
    g run_script /tmp/setup-nginx-proxy-wss.sh > "$out/5e-script-failure.log" 2>&1; rc=$?
    after="$(g cert_info "$port" 9001)"
    active="$(g nginx_active || true)"
    results+="; failure: rc=$rc same_cert=$([[ "$after" == "$before" ]] && echo yes || echo no) served=$(field "$after" "$port" 2) nginx=$active"
    { [[ $rc != 0 && "$after" == "$before" && "$(field "$after" "$port" 2)" == rsa && "$active" == active ]] \
      && grep -q 'certbot failed (exit code' "$out/5e-script-failure.log"; } || ok=1
    g pebble_start

    check 5-script "$ok" "$results"
  else
    record 5-script SKIP "not one of SCRIPT_DISTROS"
    record 7s-script-kept-key SKIP "not one of SCRIPT_DISTROS"
    record 8s-script-move-to-8443 SKIP "not one of SCRIPT_DISTROS"
  fi

  record versions INFO "$(one_line "$(cat "$out/versions.txt")")"
}

current_out=""
delete_vm() {
  if [[ -n "$current_out" && "$keep_vm" != 1 ]]; then
    stop_vm "$current_out"
  fi
  current_out=""
}
trap delete_vm EXIT

for tool in qemu-system-aarch64 qemu-img hdiutil uvx openssl curl; do
  command -v "$tool" >/dev/null || { echo "$tool not found" >&2; exit 1; }
done
mkdir -p "$work"
: > "$work/results.tsv"
[[ -f "$ssh_key" ]] || ssh-keygen -q -t ed25519 -N '' -C nymtls-vmtest -f "$ssh_key"
[[ -d "$ANSIBLE_COLLECTIONS_PATH/ansible_collections/community/general" ]] ||
  "${ansible_galaxy[@]}" collection install -p "$ANSIBLE_COLLECTIONS_PATH" community.general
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
