#!/usr/bin/env bash
# Nym Bridge Deployment & Upgrade Helper
#
# One script for BOTH new and existing operators:
#   - fresh host            -> installs nym-bridge, generates bridges.toml (QUIC + optional TLS/SSH)
#   - existing QUIC bridge   -> upgrades the binary and ADDS the TLS/SSH entry transports,
#                               never touching the published QUIC identity key
#
# Design notes (0.3.0+):
#   - nym-bridge 0.3.0 adds two TCP entry transports, TLS (tcp/4443) and SSH (tcp/4422),
#     that NymVPN falls back to when QUIC/UDP is blocked. QUIC (udp/4443) is unchanged.
#   - Binaries come from the GitHub release .deb ONLY. There is no source build / no cargo.
#     An unsupported host is a hard stop, not a compile.
#   - This script makes NO firewall changes at all (no ufw/firewalld/iptables, and it does NOT
#     run NTM). Host ports are owned by the Network Tunnel Manager (NTM), run as a separate step.
#     At the end this script PRINTS the exact NTM command sequence to open the bridge ports.
#   - Everything bridge-related is self-contained here: it does not call the nym-bridges
#     scripts. The only artifact fetched is the release .deb (the binary).
#   - nym-bridges lives in the nym monorepo (nym-bridges/). Releases after v0.4.0 are tagged
#     nym-bridges-vX.Y.Z on nymtech/nym; v0.4.0 and older stay on nymtech/nym-bridges.
#
# read about nym-bridges: https://github.com/nymtech/nym/tree/develop/nym-bridges
# read about bridge-cfg:   https://github.com/nymtech/nym/tree/develop/nym-bridges/crates/bridge-cfg
# RUN AS ROOT

set -Eeuo pipefail

# --------------------------------------------------------------------------------------
# Colors / logging
# --------------------------------------------------------------------------------------
RED="\033[0;31m"; GREEN="\033[0;32m"; YELLOW="\033[0;33m"; CYAN="\033[0;36m"; RESET="\033[0m"

LOG_FILE="/var/log/nym/quic_bridge_deployment.log"
mkdir -p "$(dirname "$LOG_FILE")"
if [[ -f "$LOG_FILE" && $(stat -c%s "$LOG_FILE") -gt 10485760 ]]; then
  mv "$LOG_FILE" "${LOG_FILE}.1"
fi
touch "$LOG_FILE"; chmod 640 "$LOG_FILE"

log() { echo "[$(date '+%Y-%m-%d %H:%M:%S')] $*" | tee -a "$LOG_FILE"; }

add_log_redirection() {
  exec > >(tee >(sed -u 's/\x1b\[[0-9;]*m//g' >> "$LOG_FILE"))
  exec 2> >(tee >(sed -u 's/\x1b\[[0-9;]*m//g' >> "$LOG_FILE") >&2)
}
add_log_redirection

echo "----- $(date '+%Y-%m-%d %H:%M:%S') START nym-bridge-manager -----"
echo -e "${CYAN}Logs are being saved locally to:${RESET} $LOG_FILE"
echo -e "${CYAN}These logs never leave your machine.${RESET}\n"

START_TIME=$(date +%s)

hr()    { echo -e "${YELLOW}----------------------------------------${RESET}"; }
title() { echo -e "\n${YELLOW}==========================================${RESET}\n${YELLOW}  $1${RESET}\n${YELLOW}==========================================${RESET}\n"; }
ok()    { echo -e "${GREEN}$1${RESET}"; }
warn()  { echo -e "${YELLOW}$1${RESET}"; }
err()   { echo -e "${RED}$1${RESET}"; }
info()  { echo -e "${CYAN}$1${RESET}"; }

# --------------------------------------------------------------------------------------
# Tunables (env-overridable; flags below win)
# --------------------------------------------------------------------------------------
# Releases after the move into the monorepo: nymtech/nym, tags nym-bridges-vX.Y.Z.
# v0.4.0 and older: nymtech/nym-bridges, tags vX.Y.Z.
REPO="nymtech/nym"
TAG_PREFIX="nym-bridges-"
LEGACY_REPO="nymtech/nym-bridges"
# Branch of nymtech/nym used to fetch the Network Tunnel Manager, if it isn't already present.
BRANCH="${BRANCH:-develop}"
# Release to install. Default 'latest' = newest published STABLE release (prereleases excluded),
# resolved from the GitHub release assets of both repos above. Pin a version with --tag vX.Y.Z
# (or nym-bridges-vX.Y.Z) or BRIDGE_TAG=... (e.g. an rc).
BRIDGE_TAG="${BRIDGE_TAG:-latest}"
# Add the TLS + SSH entry transports (1) or keep QUIC only (0, via --no-tls-ssh)
ADD_TLS_SSH="${ADD_TLS_SSH:-1}"
# Log level for the unit this script generates. Override at install (BRIDGE_LOG=debug)
# or live with: systemctl edit nym-bridge. Only applied to the script-generated unit.
BRIDGE_LOG="${BRIDGE_LOG:-info}"

# Entry transports introduced in 0.3.0. Ports used when a transport is newly added
# (--tls-port= / --ssh-port=); a transport already in bridges.toml keeps its port.
TLS_PORT=4443
SSH_PORT=4422
# Extra listeners on standard ports, next to the ones above: TLS on 443 looks like web traffic,
# SSH on 2222 like an admin SSH port. nginx serves HTTPS on 8443, so 443 is free for the bridge;
# either port is skipped when something else holds it. --no-extra-ports skips both.
EXTRA_TLS_PORT=443
EXTRA_SSH_PORT=2222
ADD_EXTRA=1
# Opt-in: publish the bridge on its own IP(s) instead of the node's (--bridge-ip=IP[,IP]);
# --bridge-ip=auto goes back to the node's IPs
BRIDGE_IP=""

# Paths
NYM_ETC_DIR="/etc/nym"
NYM_ETC_KEYS_DIR="$NYM_ETC_DIR/keys"
CONF="$NYM_ETC_DIR/bridges.toml"
CLIENT_PARAMS_DEFAULT="$NYM_ETC_DIR/client_bridge_params.json"
SERVICE="nym-bridge.service"
SERVICE_FILE="/etc/systemd/system/$SERVICE"
BRIDGE_BIN="/usr/bin/nym-bridge"      # resolved after install
BRIDGE_CFG_BIN="/usr/bin/bridge-cfg"  # resolved after install

REQUIRED_CMDS=(curl jq dpkg systemctl ss awk ip openssl)

# Runtime state
MODE=""                 # fresh | upgrade
NODE_CFG="${NODE_CFG:-${NYMNODE_CONFIG:-}}"
BAK=""                  # /etc/nym backup dir (upgrade only)
BIN_BAK=""              # /usr/bin binary backup dir (upgrade only)
QUIC_BEFORE=""
TARGET_VERSION=""
LAST_BACKUP_FILE=""
SUCCESS=0

# --------------------------------------------------------------------------------------
# Root + arg parsing (keeps backward-compatible `full_bridge_setup` subcommand)
# --------------------------------------------------------------------------------------
if [[ "$(id -u)" -ne 0 ]]; then err "\nThis script must be run as root.\n"; exit 1; fi

COMMAND=""
expect_tag=0
for arg in "$@"; do
  if [[ "$expect_tag" -eq 1 ]]; then
    [[ "$arg" == --* ]] && { err "--tag needs a value, e.g. --tag v0.3.0"; exit 1; }
    BRIDGE_TAG="$arg"; expect_tag=0; continue
  fi
  case "$arg" in
    --no-tls-ssh)      ADD_TLS_SSH=0 ;;
    --tls-ssh)         ADD_TLS_SSH=1 ;;
    --tag=*)           BRIDGE_TAG="${arg#*=}" ;;
    --tls-port=*)      TLS_PORT="${arg#*=}" ;;
    --no-extra-ports)  ADD_EXTRA=0 ;;
    --bridge-ip=*)     BRIDGE_IP="${arg#*=}" ;;
    --ssh-port=*)      SSH_PORT="${arg#*=}" ;;
    --tag)             expect_tag=1 ;;
    v[0-9]*|nym-bridges-v[0-9]*) BRIDGE_TAG="$arg" ;;   # bare tag, matches orchestrator/PR convention
    -h|--help|help)    COMMAND="help" ;;
    --*)               err "unknown option: $arg"; exit 1 ;;
    *)                 COMMAND="${COMMAND:-$arg}" ;;
  esac
done
[[ "$expect_tag" -eq 0 ]] || { err "--tag needs a value, e.g. --tag v0.3.0"; exit 1; }
COMMAND="${COMMAND:-full_bridge_setup}"
for p in "$TLS_PORT" "$SSH_PORT"; do
  if [[ ! "$p" =~ ^[0-9]+$ ]] || (( 10#$p < 1 || 10#$p > 65535 )); then err "invalid port: $p"; exit 1; fi
done
[[ "$TLS_PORT" != "$SSH_PORT" ]] || { err "--tls-port and --ssh-port must differ (both $TLS_PORT)"; exit 1; }
NEW_TRANSPORTS=("tls_plain:$TLS_PORT" "ssh_plain:$SSH_PORT")

# --------------------------------------------------------------------------------------
# Preflight: binary-only means an unsupported host is a hard stop (no compile fallback)
# --------------------------------------------------------------------------------------
verify_bridge_prerequisites() {
  title "Checking prerequisites"
  local missing=0 c
  for c in "${REQUIRED_CMDS[@]}"; do
    if ! command -v "$c" >/dev/null 2>&1; then err "missing required command: $c"; missing=1; fi
  done
  [[ "$missing" -eq 0 ]] || { err "install the missing commands and re-run (Debian/Ubuntu: apt-get install -y curl jq iproute2 gawk openssl)"; exit 1; }

  [[ "$(dpkg --print-architecture)" == "amd64" ]] || { err "the release .deb is amd64 only; this host is $(dpkg --print-architecture)"; exit 1; }

  local libc
  libc="$(dpkg-query -W -f='${Version}' libc6 2>/dev/null || true)"
  if ! dpkg --compare-versions "${libc:-0}" ge 2.34; then
    err "the nym-bridge .deb needs glibc >= 2.34 (Ubuntu 22.04+, Debian 12+); found ${libc:-none}."
    err "This script installs the prebuilt binary only and will not compile from source. Upgrade the host."
    exit 1
  fi
  ok "host is amd64 with glibc ${libc} (>= 2.34)"
}

# the config file of the node on this host: NYMNODE_CONFIG if set; else the config of
# NYM_NODE_ID (or nym-node's own NYMNODE_ID); else what the nym-node service runs: its
# --config-file or NYMNODE_CONFIG, else the config of its --id or NYMNODE_ID, else
# default-nym-node's; with no service, the only node under ~/.nym/nym-nodes, else
# default-nym-node's. Kept identical in setup-nginx-proxy-wss.sh and
# quic_bridge_deployment.sh (scripts/nym-node-setup/tests/node_config_lookup.sh checks)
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

resolve_node_cfg() {
  if [[ -z "$NODE_CFG" ]]; then
    NODE_CFG="$(resolve_nym_node_config)"
    if [[ "${NONINTERACTIVE:-0}" != "1" ]]; then
      echo -n "Path to your nym-node config.toml [default: $NODE_CFG]: "
      read -r input || true
      [[ -n "${input:-}" ]] && NODE_CFG="$input"
    fi
  fi
  [[ -f "$NODE_CFG" ]] || { err "nym-node config not found: $NODE_CFG (set NODE_CFG=/path/to/config.toml)"; exit 1; }
  info "using nym-node config: $NODE_CFG"
}

detect_mode() {
  if [[ -f "$CONF" ]]; then
    MODE="upgrade"
    info "existing bridge detected ($CONF) -> UPGRADE mode (QUIC key will be preserved)"
  else
    MODE="fresh"
    info "no existing bridge config -> FRESH install"
  fi
}

# --------------------------------------------------------------------------------------
# Rollback (armed only once a backup exists, i.e. upgrade mode)
# --------------------------------------------------------------------------------------
rollback() {
  [[ "${SUCCESS:-0}" -eq 1 ]] && return 0
  [[ -z "$BAK" || ! -d "$BAK" ]] && return 0
  err "FAILED: restoring $BAK and restarting $SERVICE"
  cp -a "$BAK"/. "$NYM_ETC_DIR"/ 2>/dev/null || true
  local b
  for b in nym-bridge bridge-cfg; do
    # restore the packaged binaries the package install overwrote (can't write over a running exe in place)
    if [[ -n "${BIN_BAK:-}" && -f "$BIN_BAK/$b" ]]; then
      cp -a "$BIN_BAK/$b" "/usr/bin/$b.restore" 2>/dev/null \
        && mv -f "/usr/bin/$b.restore" "/usr/bin/$b" 2>/dev/null || true
    fi
    [[ -e "/usr/local/bin/$b.old" ]] && mv -f "/usr/local/bin/$b.old" "/usr/local/bin/$b" 2>/dev/null || true
  done
  systemctl restart "$SERVICE" 2>/dev/null || true
}

# --------------------------------------------------------------------------------------
# Binary install (release .deb only; keeps any /usr/local/bin path working via symlink)
# --------------------------------------------------------------------------------------
# GET a GitHub API url and print the body. Returns 0 on 200, 2 on 404 (not published),
# 1 on any other failure (network, rate limit), so a failed lookup is never read as "none".
gh_get() {
  local out code
  out="$(curl -sSL -w '\n%{http_code}' "$1" 2>/dev/null)" || return 1
  code="${out##*$'\n'}"
  out="${out%$'\n'*}"
  case "$code" in
    200) printf '%s' "$out" ;;
    404) return 2 ;;
    *)   return 1 ;;
  esac
}

# .deb url of one tagged release (empty if it ships none). Returns like gh_get.
deb_of_tag() {
  local body rc=0
  body="$(gh_get "https://api.github.com/repos/$1/releases/tags/$2")" || rc=$?
  [[ "$rc" -eq 0 ]] || return "$rc"
  jq -r '.assets[]?|select(.name|endswith(".deb"))|.browser_download_url' <<<"$body" | head -n1
}

# "<version>\t<.deb url>" for every stable release of the legacy repo that ships a .deb.
# nymtech/nym-bridges is frozen at v0.4.0, so one page holds all of its releases.
legacy_stable_debs() {
  local body
  body="$(gh_get "https://api.github.com/repos/$LEGACY_REPO/releases?per_page=100")" || return 1
  jq -r '.[]
      | select(.draft != true)
      | select(.tag_name | test("^v[0-9]+\\.[0-9]+\\.[0-9]+$"))
      | . as $r
      | ($r.assets[]? | select(.name | endswith(".deb")) | .browser_download_url) as $deb
      | "\($r.tag_name)\t\($deb)"' <<<"$body"
}

# "<version>\t<.deb url>" of the highest stable bridge release on nymtech/nym, or nothing.
# Lists only the nym-bridges-v* tags (git/matching-refs), so the monorepo's many other
# releases can't push a bridge release out of view. Then takes the highest tag whose
# published release ships a .deb.
mono_latest_deb() {
  local body tag url rc
  body="$(gh_get "https://api.github.com/repos/$REPO/git/matching-refs/tags/${TAG_PREFIX}v?per_page=100")" || return 1
  while read -r tag; do
    [[ -n "$tag" ]] || continue
    rc=0
    url="$(deb_of_tag "$REPO" "$tag")" || rc=$?
    [[ "$rc" -eq 1 ]] && return 1
    if [[ "$rc" -eq 0 && -n "$url" && "$url" != "null" ]]; then
      printf '%s\t%s\n' "${tag#"$TAG_PREFIX"}" "$url"
      return 0
    fi
  done < <(jq -r --arg p "$TAG_PREFIX" '.[].ref | ltrimstr("refs/tags/") | select(test("^" + $p + "v[0-9]+\\.[0-9]+\\.[0-9]+$"))' <<<"$body" | sort -rV)
  return 0
}

resolve_deb_url() {
  # tag="latest" -> highest STABLE vX.Y.Z release that ships a .deb, across nymtech/nym
  # (nym-bridges-vX.Y.Z) and nymtech/nym-bridges (vX.Y.Z, up to v0.4.0). Selected by version tag,
  # deliberately IGNORING GitHub's 'latest'/prerelease flags: the old repo marks its newest
  # releases prerelease, and nymtech/nym's 'latest' is a nym-binaries release.
  # A failed lookup on either repo is retried, never answered with the other repo's release.
  # tag=vX.Y.Z or nym-bridges-vX.Y.Z -> that exact release, looked up on nymtech/nym first.
  local tag="$1" url="" tries=0 v mono legacy rc
  v="${tag#"$TAG_PREFIX"}"
  while [[ -z "$url" && "$tries" -lt 3 ]]; do
    if [[ "$tag" == "latest" ]]; then
      if mono="$(mono_latest_deb)" && legacy="$(legacy_stable_debs)"; then
        url="$(printf '%s\n%s\n' "$mono" "$legacy" | grep -v '^$' | sort -V | tail -n1 | cut -f2 || true)"
      fi
    else
      rc=0
      url="$(deb_of_tag "$REPO" "${TAG_PREFIX}${v}")" || rc=$?
      if [[ "$rc" -eq 2 || ( "$rc" -eq 0 && -z "$url" ) ]]; then
        rc=0
        url="$(deb_of_tag "$LEGACY_REPO" "$v")" || rc=$?
      fi
      [[ "$rc" -eq 0 ]] || url=""
    fi
    [[ -n "$url" && "$url" != "null" ]] && break
    url=""
    tries=$((tries+1)); sleep 2
  done
  [[ -n "$url" ]] || { err "could not resolve a .deb for '$tag' from $REPO or $LEGACY_REPO (rate-limited, or none published — pin one with --tag vX.Y.Z)"; return 1; }
  printf '%s' "$url"
}

install_bridge_binary() {
  title "Installing nym-bridge ${BRIDGE_TAG} (.deb)"
  local url tmp=""
  url="$(resolve_deb_url "$BRIDGE_TAG")" || return 1
  info "resolved '${BRIDGE_TAG}' -> $(basename "$url")"
  info "downloading: $url"
  tmp="$(mktemp -d)"; trap 'rm -rf "${tmp:-}"' RETURN
  curl -fL -o "$tmp/nym-bridge.deb" "$url"
  TARGET_VERSION="$(dpkg-deb -f "$tmp/nym-bridge.deb" Version)"
  info "package version: $TARGET_VERSION"
  # the version inside the .deb decides, not the tag text: an rc of 0.4.0 already expects a plain IP
  if [[ -f "$CONF" ]] && dpkg --compare-versions "${TARGET_VERSION%%[-~]*}" ge 0.4.0; then
    if grep -qE '^[[:space:]]*"?block"?[[:space:]]*=' "$CONF"; then
      migrate_block_field "$CONF"
      ok "block entries in $CONF migrated to plain IPs (0.4.0+ format)"
    fi
  fi

  # An older install may run the service from /usr/local/bin. Preserve that path on the new binary.
  local b
  for b in nym-bridge bridge-cfg; do
    if [[ -e "/usr/local/bin/$b" && ! -L "/usr/local/bin/$b" ]]; then
      mv "/usr/local/bin/$b" "/usr/local/bin/$b.old"
    fi
  done

  # apt-get instead of dpkg -i: it waits for a dpkg lock held by unattended-upgrades or
  # apt-daily instead of failing. --reinstall and --allow-downgrades keep dpkg -i's
  # behaviour for the same or an older version
  DEBIAN_FRONTEND=noninteractive apt-get install -y --reinstall --allow-downgrades \
    -o DPkg::Lock::Timeout=600 "$tmp/nym-bridge.deb"

  for b in nym-bridge bridge-cfg; do
    [[ -e "/usr/local/bin/$b.old" ]] && ln -sf "/usr/bin/$b" "/usr/local/bin/$b"
  done

  [[ -x /usr/bin/nym-bridge ]] && BRIDGE_BIN="/usr/bin/nym-bridge"
  [[ -x /usr/bin/bridge-cfg ]] && BRIDGE_CFG_BIN="/usr/bin/bridge-cfg"
  command -v "$BRIDGE_BIN" >/dev/null || { err "nym-bridge not found after install"; return 1; }
  command -v "$BRIDGE_CFG_BIN" >/dev/null || { err "bridge-cfg not found after install"; return 1; }

  mkdir -p /var/log/nym
  echo "[Bridge Install] $(date '+%F %T') $("$BRIDGE_BIN" --version 2>/dev/null || echo 'nym-bridge (unknown)') tag=$BRIDGE_TAG" \
    >> /var/log/nym/nym-bridge-version.log
  ok "nym-bridge installed from .deb (${BRIDGE_TAG})"
}

# --------------------------------------------------------------------------------------
# Config: bridges.toml + keys  (bridge-cfg is the only thing that mints keys)
#   fresh   -> bridge-cfg --gen            (creates QUIC)
#   add T/S -> append blocks, then bridge-cfg --gen -i   (keeps QUIC key, mints only new ones)
# --------------------------------------------------------------------------------------
client_params_path() {
  local p=""
  [[ -f "$CONF" ]] && p="$(awk -F'"' '/^[[:space:]]*client_params_path/ {print $2}' "$CONF" | head -n1 || true)"
  printf '%s' "${p:-$CLIENT_PARAMS_DEFAULT}"
}

quic_key() {
  local params; params="$(client_params_path)"
  [[ -f "$params" ]] || { printf ''; return 0; }
  jq -r '.transports[]?|select(.transport_type=="quic_plain").args.id_pubkey // empty' "$params" 2>/dev/null | head -n1 || true
}

# prints "<transport_type> <port>" for every transport in bridges.toml
list_ports() {
  awk -F"[\"']" '/^\[\[transports\]\]/ {t=""} /^[[:space:]]*transport_type[[:space:]]*=/ {t=$2} /^[[:space:]]*listen[[:space:]]*=/ && t != "" {n=split($2,a,":"); print t, a[n]}' "$CONF"
}

# TCP transport ports currently in bridges.toml (empty when QUIC-only)
tcp_ports() {
  local t port
  while read -r t port; do
    [[ -n "$port" ]] || continue
    [[ "$t" == quic_plain ]] && continue
    echo "$port"
  done < <(list_ports)
}

# 0.4.0 made `block` a plain IP instead of a socket address; a port on it makes the new binary
# (and bridge-cfg) refuse the config. Strip it in place. Same rules as nym-bridges'
# scripts/upgrade-nym-bridge.sh: both TOML quote styles, bare or quoted key, IPv6 and IPv4.
migrate_block_field() {
  sed -i -E \
    -e "s/^([[:space:]]*\"?block\"?[[:space:]]*=[[:space:]]*)([\"'])\[([^]]+)\]:[0-9]+\2/\1\2\3\2/" \
    -e "s/^([[:space:]]*\"?block\"?[[:space:]]*=[[:space:]]*)([\"'])([0-9.]+):[0-9]+\2/\1\2\3\2/" \
    "$1"
}

harden_perms() {
  mkdir -p "$NYM_ETC_DIR" "$NYM_ETC_KEYS_DIR"
  chgrp nym "$NYM_ETC_DIR" 2>/dev/null || true
  chmod 750 "$NYM_ETC_DIR"; chmod 700 "$NYM_ETC_KEYS_DIR"
  [[ -f "$CONF" ]] && chmod 600 "$CONF"
  chmod 600 "$NYM_ETC_KEYS_DIR"/* 2>/dev/null || true
}

generate_base_config() {
  title "Generating bridges.toml (QUIC base)"
  harden_perms
  touch "$CLIENT_PARAMS_DEFAULT" 2>/dev/null || true
  info "running: bridge-cfg --gen -n \"$NODE_CFG\" -d \"$NYM_ETC_DIR\" -o \"$CONF\""
  "$BRIDGE_CFG_BIN" --gen -n "$NODE_CFG" -d "$NYM_ETC_DIR" -o "$CONF"
  harden_perms
  ok "base QUIC bridges.toml generated at $CONF"
}

add_entry_transports() {
  [[ "$ADD_TLS_SSH" -eq 1 ]] || { info "--no-tls-ssh: keeping QUIC only, not adding TLS/SSH"; return 0; }
  title "Adding TLS/SSH entry transports"

  local spec name port added=0
  for spec in "${NEW_TRANSPORTS[@]}"; do
    name="${spec%%:*}"; port="${spec##*:}"
    if grep -Eq "^[[:space:]]*transport_type[[:space:]]*=[[:space:]]*\"$name\"" "$CONF"; then
      info "$name already present in bridges.toml, leaving as is"
      continue
    fi
    if grep -q LISTEN <<< "$(ss -ltn "sport = :$port" 2>/dev/null || true)"; then
      warn "TCP $port already in use on this host; NOT adding $name"
      continue
    fi
    printf '\n[[transports]]\ntransport_type = "%s"\n[transports.args]\nlisten = "[::]:%s"\n' "$name" "$port" >> "$CONF"
    ok "appended $name on tcp/$port"
    added=1
  done

  # Mint keys for any transport that lacks one; -i preserves the existing QUIC key.
  info "running: bridge-cfg --gen -i \"$CONF\" -n \"$NODE_CFG\" -d \"$NYM_ETC_DIR\" -o \"$CONF\""
  "$BRIDGE_CFG_BIN" --gen -i "$CONF" -n "$NODE_CFG" -d "$NYM_ETC_DIR" -o "$CONF"
  harden_perms
  [[ "$added" -eq 1 ]] && ok "entry transports added" || info "no new transports needed"
}

# 0 when the transport type is already configured on that port
# (no `cmd | grep -q` pipes in here: with pipefail, grep -q exiting early fails the pipeline)
has_transport() {
  grep -qx "$1 $2" <<< "$(list_ports)"
}

# who listens on a TCP port: "" (free), "nym-bridge" or the other process' name
tcp_port_holder() {
  local line
  line="$(ss -ltnpH "sport = :$1" 2>/dev/null || true)"
  line="${line%%$'\n'*}"
  [[ -n "$line" ]] || { echo ""; return; }
  grep -q '"nym-bridge"' <<< "$line" && { echo "nym-bridge"; return; }
  line="$(sed -nE 's/.*users:\(\("([^"]+)".*/\1/p' <<< "$line")"
  echo "${line:-another process}"
}

append_transport() {
  printf '\n[[transports]]\ntransport_type = "%s"\n[transports.args]\nlisten = "[::]:%s"\n' "$1" "$2" >> "$CONF"
}

# drop the [[transports]] block of that type on that port (its [transports.args] included)
remove_transport() {
  local tmp
  tmp="$(mktemp)"
  awk -v want_t="$1" -v want_p="$2" '
    function flush() { if (blk != "" && !(t == want_t && p == want_p)) printf "%s", blk; blk=""; t=""; p=""; inb=0 }
    /^\[\[transports\]\]/ { flush(); inb=1 }
    /^\[/ && !/^\[\[transports\]\]/ && !/^\[transports\./ { flush() }
    inb {
      blk = blk $0 "\n"
      if ($0 ~ /^[[:space:]]*transport_type[[:space:]]*=/) { split($0, a, /["\047]/); t = a[2] }
      if ($0 ~ /^[[:space:]]*listen[[:space:]]*=/) { split($0, a, /["\047]/); n = split(a[2], b, ":"); p = b[n] }
      next
    }
    { print }
    END { flush() }
  ' "$CONF" > "$tmp"
  cat "$tmp" > "$CONF"; rm -f "$tmp"
}

# TLS on 443 and SSH on 2222 as additional listeners
manage_extra_ports() {
  local changed=0 holder

  if [[ "$ADD_TLS_SSH" -ne 1 ]]; then
    :
  elif [[ "$ADD_EXTRA" -ne 1 ]]; then
    info "--no-extra-ports: not adding TLS/$EXTRA_TLS_PORT and SSH/$EXTRA_SSH_PORT"
  else
  title "Extra listeners: TLS/$EXTRA_TLS_PORT, SSH/$EXTRA_SSH_PORT"
  if has_transport tls_plain "$EXTRA_TLS_PORT"; then
    info "tls_plain on $EXTRA_TLS_PORT already present"
  else
    holder="$(tcp_port_holder "$EXTRA_TLS_PORT")"
    if [[ -n "$holder" && "$holder" != "nym-bridge" ]]; then
      warn "TCP $EXTRA_TLS_PORT is in use by $holder; NOT adding tls_plain there. If it is nginx, rerun setup-nginx-proxy-wss.sh, which moves HTTPS to 8443, then rerun this script"
    else
      append_transport tls_plain "$EXTRA_TLS_PORT"; changed=1
      ok "added tls_plain on tcp/$EXTRA_TLS_PORT"
    fi
  fi

  if has_transport ssh_plain "$EXTRA_SSH_PORT"; then
    info "ssh_plain on $EXTRA_SSH_PORT already present"
  else
    holder="$(tcp_port_holder "$EXTRA_SSH_PORT")"
    if [[ -n "$holder" && "$holder" != "nym-bridge" ]]; then
      warn "TCP $EXTRA_SSH_PORT is in use by $holder (e.g. your SSH); NOT adding ssh_plain there"
    else
      append_transport ssh_plain "$EXTRA_SSH_PORT"; changed=1
      ok "added ssh_plain on tcp/$EXTRA_SSH_PORT"
    fi
  fi
  fi

  if [[ "$changed" -eq 1 ]]; then
    "$BRIDGE_CFG_BIN" --gen -i "$CONF" -n "$NODE_CFG" -d "$NYM_ETC_DIR" -o "$CONF"
    harden_perms
  fi
}

# set a top-level key (before the first [table]) in bridges.toml, adding it if missing
set_top_key() {
  local tmp
  tmp="$(mktemp)"
  awk -v k="$1" -v v="$2" '
    !done && /^\[/ { print k " = " v; done=1 }
    !done && $0 ~ "^[[:space:]]*" k "[[:space:]]*=" { print k " = " v; done=1; next }
    { print }
    END { if (!done) print k " = " v }
  ' "$CONF" > "$tmp"
  cat "$tmp" > "$CONF"; rm -f "$tmp"
}

# opt-in: publish the bridge on its own IP(s); "auto" goes back to the node's IPs
apply_bridge_ip() {
  [[ -n "$BRIDGE_IP" ]] || return 0
  if [[ "$BRIDGE_IP" == "auto" ]]; then
    set_top_key public_ips_source '"auto"'
    ok "bridge IPs: back to the node's IPs (public_ips_source = auto)"
    return 0
  fi
  local ip list=""
  IFS=',' read -ra ips <<< "$BRIDGE_IP"
  for ip in "${ips[@]}"; do
    [[ "$ip" =~ ^[0-9a-fA-F.:]+$ && "$ip" == *[.:]* ]] || { err "--bridge-ip: not an IP address: $ip"; return 1; }
    list+="${list:+, }\"$ip\""
  done
  set_top_key public_ips "[$list]"
  set_top_key public_ips_source '"static"'
  ok "bridge published on its own IP(s): $BRIDGE_IP (public_ips_source = static)"
  warn "the bridge IP(s) must be assigned to this host and reachable; rotate with --bridge-ip=NEW_IP"
}

# always pick up the installed binary's current client params (e.g. the disguise-host SNI pool
# 0.4.0 publishes), whether or not transports were added. No keys are touched.
refresh_client_params() {
  info "running: bridge-cfg --refresh -i \"$CONF\" -n \"$NODE_CFG\" -d \"$NYM_ETC_DIR\" -o \"$CONF\""
  "$BRIDGE_CFG_BIN" --refresh -i "$CONF" -n "$NODE_CFG" -d "$NYM_ETC_DIR" -o "$CONF"
  harden_perms
}

verify_quic_key() {
  local after; after="$(quic_key)"
  if [[ "$MODE" == "upgrade" ]]; then
    [[ -n "$QUIC_BEFORE" ]] || { err "could not read QUIC key before upgrade"; return 1; }
    [[ "$QUIC_BEFORE" == "$after" ]] || { err "QUIC identity key changed ($QUIC_BEFORE -> $after). This would break existing users."; return 1; }
    ok "QUIC identity key unchanged"
  else
    [[ -n "$after" ]] || { err "no QUIC key present after generation"; return 1; }
    ok "QUIC identity key established"
  fi
}

# --------------------------------------------------------------------------------------
# systemd service (respect a .deb-provided unit; otherwise create one)
# --------------------------------------------------------------------------------------
# Applies to the packaged unit and to the one below: the same open file limit as nym-node, and
# a restart after every exit.
# StartLimitIntervalSec=0: keep restarting. An operator's own `systemctl edit` override wins.
write_service_dropin() {
  local dir="/etc/systemd/system/$SERVICE.d"
  mkdir -p "$dir"
  cat > "$dir/10-stay-up.conf" <<EOF
# Written by quic_bridge_deployment.sh. Change it with: systemctl edit nym-bridge
[Unit]
StartLimitIntervalSec=0

[Service]
LimitNOFILE=65536
Restart=always
RestartSec=10
EOF
}

create_bridge_service() {
  title "Configuring $SERVICE"
  write_service_dropin
  if grep -q "^$SERVICE" <<< "$(systemctl list-unit-files 2>/dev/null || true)"; then
    warn "existing $SERVICE detected (package-provided); not overwriting"
    systemctl daemon-reload || true
    if systemctl enable "$SERVICE" >/dev/null; then
      ok "service managed by package (enabled)"
    else
      warn "service managed by package but enable failed; it may not start after reboot"
    fi
    return 0
  fi
  [[ -x "$BRIDGE_BIN" ]] || { err "missing $BRIDGE_BIN"; exit 1; }
  [[ -f "$CONF" ]]       || { err "missing $CONF"; exit 1; }

  cat > "$SERVICE_FILE" <<EOF
[Unit]
Description=Nym Bridge (QUIC/TLS/SSH entry)
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
User=root
Environment=RUST_LOG=${BRIDGE_LOG}
ExecStart=$BRIDGE_BIN --config $CONF
Restart=on-failure
RestartSec=5
LimitNOFILE=65535
ProtectSystem=full
ProtectHome=yes
PrivateTmp=yes

[Install]
WantedBy=multi-user.target
EOF
  systemctl daemon-reload
  if systemctl enable "$SERVICE" >/dev/null; then
    ok "$SERVICE created and enabled"
  else
    warn "$SERVICE created but enable failed; it will not start after reboot"
  fi
}

# --------------------------------------------------------------------------------------
# Firewall: NONE here. Host ports are owned by the Network Tunnel Manager (NTM), which the
# operator runs as a separate step. We only PRINT the exact command sequence to do that.
# --------------------------------------------------------------------------------------
print_ntm_recommendation() {
  local t port proto
  echo
  hr
  info "Host ports are managed by the Network Tunnel Manager (NTM) — a SEPARATE step."
  echo  "This script changed no firewall rules. Open the bridge ports by running NTM yourself:"
  echo
  echo  "  curl -fsSL https://raw.githubusercontent.com/nymtech/nym/refs/heads/${BRANCH}/scripts/nym-node-setup/network-tunnel-manager.sh -o network-tunnel-manager.sh"
  echo  "  chmod +x network-tunnel-manager.sh"
  echo  "  bash network-tunnel-manager.sh configure_network_firewall"
  echo
  local _tcp; _tcp="$(tcp_ports | tr '\n' ' ')"; _tcp="${_tcp% }"
  if [[ -n "$_tcp" ]]; then
    echo  "NTM's TCP allow-list must include: $_tcp (UDP 4443 for QUIC is already covered)."
  else
    echo  "This bridge is QUIC-only (UDP 4443), already covered by NTM's UDP allow-list."
  fi
  echo  "Ports this bridge listens on (open these inbound):"
  while read -r t port; do
    [[ -n "$port" ]] || continue
    proto=TCP; [[ "$t" == quic_plain ]] && proto=UDP
    echo "  $proto $port  ($t)"
  done < <(list_ports)
  hr
}

# --------------------------------------------------------------------------------------
# Restart + verify (service active, every configured port listening, QUIC key stable)
# --------------------------------------------------------------------------------------
restart_and_verify() {
  title "Restarting and verifying $SERVICE"
  systemctl restart "$SERVICE"

  local bpid missing="" _ t port flag listening onport
  for _ in $(seq 15); do
    sleep 2
    missing=""
    systemctl is-active --quiet "$SERVICE" || missing="$SERVICE is not active"
    bpid="$(systemctl show -p MainPID --value "$SERVICE" 2>/dev/null || true)"
    while read -r t port; do
      [[ -n "$port" ]] || continue
      flag=t; [[ "$t" == quic_plain ]] && flag=u
      listening="$(ss -ln"$flag"p 2>/dev/null || true)"
      # only the socket bound to :port, with a word boundary so :4443 != :44430
      onport="$(grep -E ":$port([[:space:]]|$)" <<< "$listening" || true)"
      if [[ -n "$bpid" && "$bpid" != 0 ]]; then
        grep -q "pid=$bpid," <<< "$onport" || missing+="${missing:+; }bridge (pid ${bpid}) not listening on $t port $port"
      else
        [[ -n "$onport" ]] || missing+="${missing:+; }not listening on $t port $port"
      fi
    done < <(list_ports)
    [[ -z "$missing" ]] && break
  done
  [[ -z "$missing" ]] || { err "$missing"; return 1; }

  verify_quic_key || return 1
  ok "service active and listening on all configured ports"

}

# --------------------------------------------------------------------------------------
# Orchestration
# --------------------------------------------------------------------------------------
full_bridge_setup() {
  title "Nym Bridge - setup / upgrade"

  verify_bridge_prerequisites
  resolve_node_cfg
  detect_mode

  if [[ "$MODE" == "upgrade" ]]; then
    QUIC_BEFORE="$(quic_key)"
    [[ -n "$QUIC_BEFORE" ]] || { err "cannot read current QUIC key from $(client_params_path); aborting before any change"; exit 1; }
    info "QUIC key before: $QUIC_BEFORE"
    BAK="/etc/nym.bak-$(date +%F-%H%M%S)"
    mkdir "$BAK" || { err "backup dir $BAK already exists; aborting before any change"; exit 1; }
    cp -a "$NYM_ETC_DIR"/. "$BAK"/
    LAST_BACKUP_FILE="$BAK"
    # also back up the packaged binaries that the package install will overwrite
    BIN_BAK="$BAK.bin"; mkdir -p "$BIN_BAK"
    for b in nym-bridge bridge-cfg; do
      [[ -f "/usr/bin/$b" ]] && cp -a "/usr/bin/$b" "$BIN_BAK/$b"
    done
    ok "backed up $NYM_ETC_DIR -> $BAK and /usr/bin binaries -> $BIN_BAK"
    trap 'rollback' ERR
    trap 'rollback; exit 1' INT TERM HUP
  fi

  install_bridge_binary

  if [[ "$MODE" == "fresh" ]]; then
    generate_base_config
    add_entry_transports
  else
    # upgrade: binary is new; only add transports if requested, preserving QUIC key
    add_entry_transports
  fi
  manage_extra_ports
  apply_bridge_ip
  refresh_client_params

  verify_quic_key
  create_bridge_service
  restart_and_verify

  SUCCESS=1
  trap - ERR INT TERM HUP
  # rollback copies are no longer needed
  rm -f /usr/local/bin/nym-bridge.old /usr/local/bin/bridge-cfg.old 2>/dev/null || true

  finalize_summary
}

finalize_summary() {
  title "Done"
  local params; params="$(client_params_path)"

  if systemctl --quiet is-active "$SERVICE"; then ok "$SERVICE is running."; else warn "$SERVICE is not active; check: journalctl -u $SERVICE -n 50 --no-pager"; fi

  echo; info "Published transports (new apps read transports_v2):"
  jq -r '.transports_v2[]? | "  \(.transport_type)  \(.args.addresses[0] // "")"' "$params" 2>/dev/null || true

  # Recommended NEXT step (not run here): open the ports with NTM.
  print_ntm_recommendation

  echo; warn "Also allow the SAME ports inbound (IPv4 + IPv6) in your cloud provider's firewall /"
  warn "security group. That is outside this host and cannot be changed from here."
  local _tcp p; _tcp="$(tcp_ports | tr '\n' ' ')"; _tcp="${_tcp% }"
  if [[ -n "$_tcp" ]]; then
    echo -n "  Then, from ANOTHER machine, check the TCP ports answer: "
    for p in $_tcp; do echo -n "nc -vz <your public IP> $p ; "; done; echo
  fi
  [[ -n "$LAST_BACKUP_FILE" ]] && echo -e "\n${GREEN}Backup kept at:${RESET} $LAST_BACKUP_FILE"

  echo; hr
  echo "Verify (run each line on its own):"
  echo "  systemctl status $SERVICE --no-pager"
  echo "  journalctl -u $SERVICE -n 30 --no-pager"
  echo "  ss -lntup | grep nym-bridge"
  hr
}

print_help() {
  cat <<EOF

Usage: $0 [full_bridge_setup] [TAG] [--no-tls-ssh] [--tls-port=PORT] [--ssh-port=PORT] [--no-extra-ports] [--bridge-ip=IP[,IP]]

Runs setup on a fresh host and in-place upgrade on an existing bridge (auto-detected).
Installs the release .deb (no source build). Makes NO firewall changes: it prints the exact
Network Tunnel Manager (NTM) command sequence for you to open the ports as a separate step.

Arguments / flags:
  full_bridge_setup     default action (setup or upgrade)
  vX.Y.Z[-rc.N]         pin a specific release (default: latest stable); e.g. v0.4.0
                        (nym-bridges-vX.Y.Z also works; newer releases are on nymtech/nym)
  --tag <tag>           same as above
  --no-tls-ssh          upgrade/install binaries + QUIC only; do not add TLS/SSH
  --tls-port=PORT       TCP port when TLS is newly added (default: 4443)
  --ssh-port=PORT       TCP port when SSH is newly added (default: 4422)
  --no-extra-ports      do not add the extra listeners TLS/443 and SSH/2222
  --bridge-ip=IP[,IP]   opt-in: publish the bridge on its own IP(s); --bridge-ip=auto reverts

Extra listeners: TLS on 443 and SSH on 2222 are added unless the port is taken. nginx serves
the node HTTPS site on 8443, so it does not need 443.

Environment:
  BRIDGE_TAG            release to install: 'latest' (default) or a pinned vX.Y.Z / nym-bridges-vX.Y.Z
  NODE_CFG             path to nym-node config.toml (skips autodetect/prompt)
  NONINTERACTIVE=1      no prompts
  BRANCH               nymtech/nym branch used in the printed NTM command (default: $BRANCH)

Safety: the published QUIC identity key is never regenerated; on any failure during an
upgrade the previous /etc/nym and binaries are restored and the service is restarted.
EOF
}

graceful_exit() {
  local rc=$?
  local elapsed=$(( $(date +%s) - START_TIME ))
  [[ $rc -eq 0 ]] && echo "Operation '${COMMAND}' completed."
  echo "----- $(date '+%Y-%m-%d %H:%M:%S') END operation ${COMMAND} (status $rc, duration ${elapsed}s) -----" >> "$LOG_FILE"
  exit $rc
}
trap 'log "ERROR: exit=$? line=$LINENO cmd=$(printf "%q" "$BASH_COMMAND")"' ERR
trap graceful_exit EXIT

case "$COMMAND" in
  full_bridge_setup)   full_bridge_setup ;;
  help)                print_help ;;
  *)                   err "unknown command: $COMMAND"; print_help; exit 1 ;;
esac
