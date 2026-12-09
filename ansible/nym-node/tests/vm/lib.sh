# shellcheck shell=bash disable=SC2034
# Shared parts of run.sh and run-phase2.sh: the QEMU VM, Pebble, SSH and the tool checks.
# It reads VMTEST_DIR, PEBBLE_VERSION, KEEP_VM and QEMU_FIRMWARE_DIR. See README.md.

work="${VMTEST_DIR:-${TMPDIR:-/tmp}/nym-nginx-vmtest}"
pebble_version="${PEBBLE_VERSION:-v2.10.3}"
keep_vm="${KEEP_VM:-0}"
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

# the VM's address in QEMU user networking, which the node announces, and Pebble in the VM
ipv4=10.0.2.15
acme_server=https://localhost:14000/dir

# OpenSSL 3.5 or later, so ML-KEM is expected
expect_for() {
  case "$1" in
    debian-13|ubuntu-26.04) echo pq ;;
    *) echo classical ;;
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

current_out=""
delete_vm() {
  if [[ -n "$current_out" && "$keep_vm" != 1 ]]; then
    stop_vm "$current_out"
  fi
  current_out=""
}

# the tools, the work directory, an empty results.tsv, the SSH key and the collections
prepare() {
  local tool
  for tool in qemu-system-aarch64 qemu-img hdiutil uvx openssl curl; do
    command -v "$tool" >/dev/null || { echo "$tool not found" >&2; exit 1; }
  done
  mkdir -p "$work"
  : > "$work/results.tsv"
  [[ -f "$ssh_key" ]] || ssh-keygen -q -t ed25519 -N '' -C nymtls-vmtest -f "$ssh_key"
  [[ -d "$ANSIBLE_COLLECTIONS_PATH/ansible_collections/community/general" ]] ||
    "${ansible_galaxy[@]}" collection install -p "$ANSIBLE_COLLECTIONS_PATH" community.general
}
