#!/usr/bin/env bash
# Usage: reserve-ports.sh <path to the node's config.toml>
set -euo pipefail

# Keeps the kernel from giving nym-node's ports to outgoing connections. Reads the ports from
# the node's config.toml: every bind address, and the WireGuard metadata port, which nym-node
# binds on the tunnel address. Only ports inside ip_local_port_range need it.
# The kernel has one list for the whole host and the last value set replaces the others, so
# the ports that are already on the list, or that another sysctl file sets, are kept.
# Safe to run again; a running node is not touched. NYM_SYSCTL_ROOT is for the tests.
# Kept identical in scripts/nym-node-setup/setup-systemd-service-file.sh and
# ansible/nym-node/roles/nym/files/reserve-ports.sh
# (scripts/nym-node-setup/tests/reserve_ports.sh checks)
reserve_nym_node_ports() {
  local config="$1" root="${NYM_SYSCTL_ROOT:-}" key="net.ipv4.ip_local_reserved_ports"
  local file="${root}/etc/sysctl.d/99-zz-nym-node-ports.conf" proc="${root}/proc/sys/net/ipv4"
  local low high ports live others merged content
  if [[ ! -f "${config}" ]]; then
    echo "WARNING: no nym-node config at ${config}, its ports are not reserved"
    return 0
  fi
  if ! read -r low high < "${proc}/ip_local_port_range"; then
    echo "WARNING: cannot read ip_local_port_range, the nym-node ports are not reserved"
    return 0
  fi

  ports="$(sed -nE "s/^[[:space:]]*([a-z_]*bind_address[[:space:]]*=[[:space:]]*['\"].*:|announced_metadata_port[[:space:]]*=[[:space:]]*)([0-9]+).*/\2/p" "${config}" \
    | awk -v low="${low}" -v high="${high}" '$1 >= low && $1 <= high')"
  if [[ -z "${ports}" ]]; then
    echo "No nym-node port is inside the outgoing port range ${low}-${high}, nothing to reserve"
    return 0
  fi

  live="$(cat "${proc}/ip_local_reserved_ports" 2>/dev/null || true)"
  others="$(sed -nE 's|^[[:space:]]*-?[[:space:]]*net[./]ipv4[./]ip_local_reserved_ports[[:space:]]*=||p' \
    "${root}"/{etc,run,usr/local/lib,usr/lib,lib}/sysctl.d/*.conf "${root}/etc/sysctl.conf" 2>/dev/null || true)"
  # sorted, with overlapping and adjacent ranges joined, as the kernel prints the list
  merged="$(printf '%s\n' "${ports}" "${live}" "${others}" | tr -s ', \t' '\n' \
    | awk -F- '/^[0-9]+(-[0-9]+)?$/ { print $1, $NF }' | sort -n | awk '
      function add() { list = list sep (first == last ? first : first "-" last); sep = "," }
      NR > 1 && $1 <= last + 1 { if ($2 > last) last = $2; next }
      NR > 1 { add() }
      { first = $1; last = $2 }
      END { add(); print list }')"

  content="# Written by the nym-node setup: keeps outgoing connections off the ports nym-node listens on
${key} = ${merged}"
  if [[ "$(cat "${file}" 2>/dev/null || true)" != "${content}" ]]; then
    if ! { mkdir -p "${file%/*}" && printf '%s\n' "${content}" > "${file}" && chmod 0644 "${file}"; }; then
      echo "WARNING: cannot write ${file}, the nym-node ports are not reserved"
      return 0
    fi
    echo "Wrote ${file}: ${merged}"
  fi
  if [[ "${live}" != "${merged}" ]]; then
    # /proc/sys is read-only on container-backed VPS (LXC/OpenVZ)
    if sysctl -q -p "${file}"; then
      echo "Applied ${key} = ${merged}"
    else
      echo "WARNING: cannot apply ${file} now, it is read again at the next boot"
    fi
  fi
}

reserve_nym_node_ports "$1"
