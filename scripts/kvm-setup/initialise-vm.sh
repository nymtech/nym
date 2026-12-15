#!/bin/bash

usage() {
    local code="${1:-0}"
    cat <<EOF
Usage: $0 [OPTIONS]

Options:
  -n, --name      VM name (required)
  -p, --password  Root password (required)
  -c, --cpus      Number of vCPUs (required)
  -r, --ram       RAM in MB (required); e.g. 2048, 4096, 8192
  -s, --size      Disk size to add in GB (required); e.g. 50, 100, 200
  -o, --os        OS of the VM (optional): ubuntu-26.04 (default), debian-13 or ubuntu-24.04
                  Ubuntu 26.04 and Debian 13 ship OpenSSL 3.5, which nginx on a gateway
                  needs for post-quantum key exchange
  -h, --help      Show this help message

Example:
  $0 --name myvm --password secret --cpus 4 --ram 8192 --size 100
  $0 --name myvm --password secret --cpus 4 --ram 8192 --size 100 --os debian-13
EOF
    exit "$code"
}

# --- parse flags ---
VM_NAME=""
PASSWORD=""
VCPUS=""
RAM=""
SIZE=""
VM_OS="ubuntu-26.04"

while [[ $# -gt 0 ]]; do
    case "$1" in
        -n|--name)
          [[ -n "${2:-}" && "${2:0:1}" != "-" ]] || { echo "Error: --name requires a value."; exit 1; }
          VM_NAME="$2"; shift 2 ;;
        -p|--password)
          [[ -n "${2:-}" && "${2:0:1}" != "-" ]] || { echo "Error: --password requires a value."; exit 1; }
          PASSWORD="$2"; shift 2 ;;
        -c|--cpus)
          [[ -n "${2:-}" && "${2:0:1}" != "-" ]] || { echo "Error: --cpus requires a value."; exit 1; }
          VCPUS="$2"; shift 2 ;;
        -r|--ram)
          [[ -n "${2:-}" && "${2:0:1}" != "-" ]] || { echo "Error: --ram requires a value."; exit 1; }
          RAM="$2"; shift 2 ;;
        -s|--size)
          [[ -n "${2:-}" && "${2:0:1}" != "-" ]] || { echo "Error: --size requires a value."; exit 1; }
          SIZE="$2"; shift 2 ;;
        -o|--os)
          [[ -n "${2:-}" && "${2:0:1}" != "-" ]] || { echo "Error: --os requires a value."; exit 1; }
          VM_OS="$2"; shift 2 ;;
        -h|--help)     usage ;;
        *)
            echo "Error: Unknown option: $1"
            usage 1
            ;;
    esac
done

# --- validate required flags ---
MISSING=()
[[ -z "$VM_NAME"   ]] && MISSING+=("--name")
[[ -z "$PASSWORD"  ]] && MISSING+=("--password")
[[ -z "$VCPUS"     ]] && MISSING+=("--cpus")
[[ -z "$RAM"       ]] && MISSING+=("--ram")
[[ -z "$SIZE"      ]] && MISSING+=("--size")

if [[ ${#MISSING[@]} -gt 0 ]]; then
    echo "Error: Missing required flags: ${MISSING[*]}"
    echo "Run '$0 --help' for usage."
    exit 1
fi

if [[ ! "$VCPUS" =~ ^[0-9]+$ || "$VCPUS" -lt 1 ]]; then
    echo "Error: --cpus must be a positive integer."
    exit 1
fi

if [[ ! "$RAM" =~ ^[0-9]+$ || "$RAM" -lt 256 ]]; then
    echo "Error: --ram must be a positive integer (minimum 256 MB)."
    exit 1
fi

if [[ ! "$SIZE" =~ ^[0-9]+$ || "$SIZE" -lt 1 ]]; then
    echo "Error: --size must be a positive integer in GB."
    exit 1
fi

# --- choose the cloud image ---
# OSINFO_IDS: virt-install OS ids, newest first. A host's osinfo database can be older than
# the release (no host knows ubuntu26.04 yet), and then the newest one it knows is used: it
# takes the same virtio devices
case "$VM_OS" in
    ubuntu-26.04)
        IMAGE_FILE="resolute-server-cloudimg-amd64.img"
        IMAGE_URL="https://cloud-images.ubuntu.com/resolute/current/$IMAGE_FILE"
        SUMS_URL="https://cloud-images.ubuntu.com/resolute/current/SHA256SUMS"
        SUM_TOOL="sha256sum"
        OSINFO_IDS="ubuntu26.04 ubuntu25.10 ubuntu25.04 ubuntu24.04 linux2024 linux2022 generic" ;;
    ubuntu-24.04)
        IMAGE_FILE="noble-server-cloudimg-amd64.img"
        IMAGE_URL="https://cloud-images.ubuntu.com/noble/current/$IMAGE_FILE"
        SUMS_URL="https://cloud-images.ubuntu.com/noble/current/SHA256SUMS"
        SUM_TOOL="sha256sum"
        OSINFO_IDS="ubuntu24.04 ubuntu22.04 linux2022 generic" ;;
    debian-13)
        IMAGE_FILE="debian-13-genericcloud-amd64.qcow2"
        IMAGE_URL="https://cloud.debian.org/images/cloud/trixie/latest/$IMAGE_FILE"
        SUMS_URL="https://cloud.debian.org/images/cloud/trixie/latest/SHA512SUMS"
        SUM_TOOL="sha512sum"
        OSINFO_IDS="debian13 debian12 linux2024 linux2022 generic" ;;
    *)
        echo "Error: --os must be ubuntu-26.04, debian-13 or ubuntu-24.04."
        exit 1 ;;
esac

# the published checksum list covers the current image; a cached image that no longer
# matches it is downloaded again
verify_image() {
    local sums
    sums="$(wget -qO- "$SUMS_URL")" || { echo "Error: could not download $SUMS_URL"; return 1; }
    grep -E "[ *]${IMAGE_FILE}\$" <<< "$sums" | "$SUM_TOOL" -c --status -
}

# --- check / download base image ---
if [[ -f "$IMAGE_FILE" ]] && verify_image; then
    echo "Using $IMAGE_FILE (checksum matches $SUMS_URL)"
else
    echo "Downloading $IMAGE_URL..."
    rm -f "$IMAGE_FILE"
    if ! wget -O "$IMAGE_FILE" "$IMAGE_URL"; then
        rm -f "$IMAGE_FILE"
        echo "Error: Failed to download the base image. Exiting."
        exit 1
    fi
    if ! verify_image; then
        rm -f "$IMAGE_FILE"
        echo "Error: $IMAGE_FILE does not match the checksum in $SUMS_URL. Exiting."
        exit 1
    fi
    echo "Checksum of $IMAGE_FILE matches $SUMS_URL"
fi

IMAGE_PATH="/var/lib/libvirt/images/${VM_NAME}.img"


if [[ -e "$IMAGE_PATH" ]]; then
  echo "Error: $IMAGE_PATH already exists. Choose a different --name or remove the old image first."
  exit 1
fi

echo "Copying the base image to $IMAGE_PATH..."
cp "$IMAGE_FILE" "$IMAGE_PATH"

echo "Checking and installing guestfs-tools if needed..."
if ! dpkg -l | grep -q guestfs-tools; then
    sudo apt update && sudo apt install guestfs-tools -y
fi

echo "Setting root password inside the VM image..."
virt-customize -a "$IMAGE_PATH" --root-password password:"$PASSWORD"

echo "Resizing the image by +${SIZE}G..."
qemu-img resize "$IMAGE_PATH" +${SIZE}G

OSINFO="generic"
KNOWN_OSINFO="$(virt-install --osinfo list 2>/dev/null | tr -d ' ' | tr ',' '\n')"
for id in $OSINFO_IDS; do
    if grep -qx "$id" <<< "$KNOWN_OSINFO"; then
        OSINFO="$id"
        break
    fi
done
echo "Using virt-install OS id: $OSINFO"

echo "Starting VM installation..."
virt-install \
    --name "$VM_NAME" \
    --ram="$RAM" \
    --vcpus="$VCPUS" \
    --cpu host \
    --hvm \
    --disk bus=virtio,path="$IMAGE_PATH" \
    --network bridge=br0 \
    --graphics none \
    --console pty,target_type=serial \
    --osinfo "$OSINFO" \
    --import

echo "VM $VM_NAME has been successfully installed!"