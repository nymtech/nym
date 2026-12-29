#!/bin/bash
# service_config_sh
set -euo pipefail

SERVICE_PATH="/etc/systemd/system/nym-node.service"

normalize_mode() {
  local input="${1,,}"
  case "$input" in
    1|"mixnode") echo "mixnode" ;;
    2|"entry-gateway"|"entrygateway"|"entry") echo "entry-gateway" ;;
    3|"exit-gateway"|"exitgateway"|"exit") echo "exit-gateway" ;;
    *) echo "" ;;
  esac
}

ensure_mode() {
  local m="${MODE:-}"
  if [[ -z "$m" ]]; then
    read -rp "Select mode: " m
  fi
  m="$(normalize_mode "$m")"
  while [[ -z "$m" ]]; do
    echo "Invalid mode. Allowed: mixnode, entry-gateway, exit-gateway (or 1/2/3)."
    read -rp "Select mode: " m
    m="$(normalize_mode "$m")"
  done
  MODE="$m"
}

create_service_file() {
  cat > "$SERVICE_PATH" <<EOF
[Unit]
Description=Nym Node
StartLimitInterval=350
StartLimitBurst=10

[Service]
User=root
LimitNOFILE=65536
ExecStart=/root/nym-binaries/nym-node run --mode ${MODE} --accept-operator-terms-and-conditions
KillSignal=SIGINT
Restart=on-failure
RestartSec=30
# If you want memory caps, uncomment and tune:
# MemoryHigh=800M
# MemoryMax=1G
# MemorySwapMax=1G
# OOMScoreAdjust=500

[Install]
WantedBy=multi-user.target
EOF

  echo "Service file saved in $SERVICE_PATH, printing it below for control:"
  cat "$SERVICE_PATH"
  echo "* * * Reloading systemd and enabling service..."
  systemctl daemon-reload
  systemctl enable nym-node.service
}

# the config file of the node on this host: NYMNODE_CONFIG if set; else the config of
# NYM_NODE_ID (or nym-node's own NYMNODE_ID); else what the nym-node service runs: its
# --config-file or NYMNODE_CONFIG, else the config of its --id or NYMNODE_ID, else
# default-nym-node's; with no service, the only node under ~/.nym/nym-nodes, else
# default-nym-node's. Kept identical in setup-nginx-proxy-wss.sh, quic_bridge_deployment.sh
# and setup-systemd-service-file.sh (scripts/nym-node-setup/tests/node_config_lookup.sh checks)
resolve_nym_node_config() {
  local nodes="${HOME:-/root}/.nym/nym-nodes" exec_start env id="" cfg="" dirs=()
  if [[ -n "${NYMNODE_CONFIG:-}" ]]; then echo "${NYMNODE_CONFIG}"; return; fi
  id="${NYM_NODE_ID:-${NYMNODE_ID:-}}"
  if [[ -z "${id}" ]]; then
    exec_start="$(systemctl show -p ExecStart --value nym-node 2>/dev/null || true)"
    if [[ "${exec_start}" == *nym-node* ]]; then
      env="$(systemctl show -p Environment --value nym-node 2>/dev/null | tr ' ' '\n' || true)"
      cfg="$(sed -nE 's/.*--config-file[ =]([^ ;]+).*/\1/p' <<<"${exec_start}" | head -n1)"
      [[ -n "${cfg}" ]] || cfg="$(sed -n 's/^NYMNODE_CONFIG=//p' <<<"${env}" | head -n1)"
      if [[ -n "${cfg}" ]]; then echo "${cfg}"; return; fi
      id="$(sed -nE 's/.*--id[ =]([^ ;]+).*/\1/p' <<<"${exec_start}" | head -n1)"
      [[ -n "${id}" ]] || id="$(sed -n 's/^NYMNODE_ID=//p' <<<"${env}" | head -n1)"
    else
      mapfile -t dirs < <(find "${nodes}" -mindepth 1 -maxdepth 1 -type d -printf '%f\n' 2>/dev/null)
      [[ ${#dirs[@]} -eq 1 ]] && id="${dirs[0]}"
    fi
  fi
  echo "${nodes}/${id:-default-nym-node}/config/config.toml"
}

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

# before the service is created or started. nym-node-install.sh has written the config by now
reserve_nym_node_ports "$(resolve_nym_node_config)"

echo -e "\n* * * Setting up systemd service config file for node automation * * *"

# if already exists, just reload + enable and exit
if [[ -f "$SERVICE_PATH" ]]; then
  echo "Service file already exists at: $SERVICE_PATH"
  echo "* * * Reloading systemd and enabling service..."
  systemctl daemon-reload
  systemctl enable nym-node.service
  exit 0
fi

# non-interactive creation (used by Python)
if [[ "${NONINTERACTIVE:-}" = "1" ]]; then
  MODE="$(normalize_mode "${MODE:-}")"
  if [[ -z "$MODE" ]]; then
    echo "NONINTERACTIVE=1 requires MODE to be set to 1/2/3 or mixnode|entry-gateway|exit-gateway."
    exit 2
  fi
  create_service_file
  exit 0
fi

# interactive path (manual runs)
ensure_mode
read -rp "Service file not found. Create it now? (Y/n): " create_ans
if [[ -z "${create_ans}" || "${create_ans}" =~ ^[Yy]$ ]]; then
  create_service_file
else
  echo "Not creating the service file."
fi
