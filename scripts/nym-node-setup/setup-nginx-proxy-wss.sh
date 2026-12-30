#!/usr/bin/env bash
set -euo pipefail

# nginx reverse-proxy + WSS setup for a Nym gateway.
#
# This mirrors the Ansible role at ansible/nym-node/roles/nginx exactly. Every node gets an
# IP address certificate (lego) on the default servers, because a Nym client that connects
# to an IP address sends no SNI. With HOSTNAME set, the node also gets a hostname
# certificate (certbot) on server blocks for that name.
#   - HTTP vhosts (port 80): ACME challenge, everything else redirects to HTTPS on 8443 once
#     the site has a certificate (landing page and node API over HTTP before that)
#   - own SSL options snippet (does NOT rely on certbot-generated files); on OpenSSL 3.5
#     or later it sets ssl_ecdh_curve so that nginx prefers ML-KEM key exchange
#   - lego (pinned release, SHA-256 checked) requests a Let's Encrypt shortlived P-384
#     certificate for PUBLIC_IP and PUBLIC_IPV6, then for PUBLIC_IP only if that fails;
#     lego-renew.timer renews it. A lego failure fails the script at the end, and so
#     does a certificate that does not cover every announced address
#   - certbot certonly --nginx (obtain only; never lets certbot rewrite vhosts) with an
#     ECDSA P-384 key; an existing certificate with another key type is re-issued once.
#     A certbot failure keeps the current certificate and vhosts, and the script exits
#     with certbot's exit code at the end. A re-issue that leaves the key not P-384 is
#     forced only once per hostname, and the script exits with 1 at the end
#   - HTTPS vhost (8443 on every node): reverse proxy to nym-node API on 127.0.0.1:8080.
#     Port 443 is left to nym-bridge on WireGuard gateways. A node that served HTTPS on
#     443 moves to 8443, and ufw (when active) gets an allow rule for 8443
#   - WSS vhost (9001): proxy to 127.0.0.1:9000 with CORS + upgrade headers
#   - announces WSS to nym-node once the IP address certificate covers every address
# SSL/WSS vhosts are only enabled once a certificate actually exists.

if [[ "$(id -u)" -ne 0 ]]; then
  echo "This script must be run as root."
  exit 1
fi

# --- load env (matches the CLI: ENV_FILE, else ./env.sh) ---
if [[ -n "${ENV_FILE:-}" && -f "${ENV_FILE}" ]]; then
  set -a; . "${ENV_FILE}"; set +a
elif [[ -f "./env.sh" ]]; then
  set -a; . ./env.sh; set +a
fi

# bash sets HOSTNAME to the machine name when the environment has none; only a HOSTNAME
# from the environment or env.sh (exported) is the node's DNS name
NODE_HOSTNAME=""
if [[ "$(declare -p HOSTNAME 2>/dev/null)" == "declare -x "* ]]; then
  NODE_HOSTNAME="${HOSTNAME}"
fi
: "${EMAIL:?EMAIL not set}"
PUBLIC_IPV6="${PUBLIC_IPV6:-}"
if [[ -z "${PUBLIC_IP:-}" ]]; then
  PUBLIC_IP="$(curl -4 -fsS --max-time 10 canhazip.com 2>/dev/null || true)"
fi
# as the role does: without an answer from canhazip.com, the IPv4 address of the default
# route (Ansible's default_ipv4). IPv6 has no lookup: PUBLIC_IPV6 is set or left out.
if [[ -z "${PUBLIC_IP:-}" ]]; then
  PUBLIC_IP="$(ip -4 route get 8.8.8.8 2>/dev/null | sed -nE 's/.* src ([0-9.]+).*/\1/p' | head -n1 || true)"
fi
: "${PUBLIC_IP:?PUBLIC_IP not set and not detected}"

# lego compares addresses as strings with the certificate, which holds the canonical form.
# Another notation of the same IPv6 address makes each timer run order a new certificate
if [[ -n "${PUBLIC_IPV6}" ]]; then
  if ! PUBLIC_IPV6="$(python3 -c 'import ipaddress, sys; print(ipaddress.ip_address(sys.argv[1]))' "${PUBLIC_IPV6}")"; then
    echo "PUBLIC_IPV6 is not an IP address" >&2
    exit 1
  fi
fi

export DEBIAN_FRONTEND=noninteractive

# not configurable: an HTTPS_PORT in env.sh from an earlier version is ignored
HTTPS_PORT=8443

# lego release for the IP address certificate. Keep these equal to lego_version and
# lego_sha256 in ansible/nym-node/roles/nginx/defaults/main.yml
# (ansible/nym-node/tests/lego_pin_matches.sh checks it). Each SHA-256 comes from the
# release's published checksums file.
LEGO_VERSION="${LEGO_VERSION:-5.10.3}"
LEGO_SHA256_AMD64="${LEGO_SHA256_AMD64:-7cc659e72831edb002a772269b8c23eddb258f620ab2b3406bda52ea3223aa24}"
LEGO_SHA256_ARM64="${LEGO_SHA256_ARM64:-0332bfe7917da3799c1d0e0cba9e4720bdcb757cd7bd2d25495580079be42999}"
LEGO_BIN="/usr/local/bin/lego"
# Let's Encrypt can answer 404 "Certificate not found" for a certificate it has just issued.
# With this switch (lego 5.10 or later) lego asks again instead of losing the certificate
export LEGO_EXPERIMENTAL_NOT_FOUND_RETRY=true

# Installs the pinned lego release into LEGO_BIN. The tarball is checked against the
# pinned SHA-256 and the release's checksums file before anything is installed.
# Runs in a subshell, so the temporary directory is removed on every exit path.
install_lego() (
  if "${LEGO_BIN}" --version 2>/dev/null | grep -F "lego version ${LEGO_VERSION} " >/dev/null; then
    return 0
  fi

  local arch expected
  case "$(uname -m)" in
    x86_64) arch=amd64; expected="${LEGO_SHA256_AMD64}" ;;
    aarch64) arch=arm64; expected="${LEGO_SHA256_ARM64}" ;;
    *)
      echo "No lego release binary for $(uname -m). No IP certificate on this host." >&2
      return 1
      ;;
  esac

  local base="https://github.com/go-acme/lego/releases/download/v${LEGO_VERSION}"
  local tarball="lego_v${LEGO_VERSION}_linux_${arch}.tar.gz"
  local sums="lego_${LEGO_VERSION}_checksums.txt"
  local tmp
  tmp="$(mktemp -d)"
  trap 'rm -rf "${tmp}"' EXIT

  echo "Downloading lego ${LEGO_VERSION} (${arch})"
  if ! curl -fsSL -o "${tmp}/${tarball}" "${base}/${tarball}" \
    || ! curl -fsSL -o "${tmp}/${sums}" "${base}/${sums}"; then
    echo "Could not download ${base}/${tarball} or its checksums file" >&2
    return 1
  fi

  local actual
  actual="$(sha256sum "${tmp}/${tarball}" | cut -d' ' -f1)"
  if ! grep -qxF "${expected}  ${tarball}" "${tmp}/${sums}"; then
    echo "The published checksums file has no line for the pinned SHA-256 of ${tarball}." >&2
    echo "  expected: ${expected}" >&2
    echo "  published: $(awk -v name="${tarball}" '$2 == name { print $1 }' "${tmp}/${sums}")" >&2
    echo "  actual:   ${actual}" >&2
    return 1
  fi
  if ! (cd "${tmp}" && grep -xF "${expected}  ${tarball}" "${sums}" | sha256sum -c --quiet -); then
    echo "Checksum mismatch for ${tarball}" >&2
    echo "  expected: ${expected}" >&2
    echo "  actual:   ${actual}" >&2
    return 1
  fi

  tar -xzf "${tmp}/${tarball}" -C "${tmp}" lego || return 1
  install -m 0755 -o root -g root "${tmp}/lego" "${LEGO_BIN}" || return 1
  echo "Installed $("${LEGO_BIN}" --version)"
)

SITES_AVAIL="/etc/nginx/sites-available"
SITES_EN="/etc/nginx/sites-enabled"
SNIPPETS="/etc/nginx/snippets"
SSL_SNIPPET="${SNIPPETS}/nym-ssl-options.conf"

# IP site: the default server of each port, with the lego certificate
IP_WEBROOT="/var/www/nym-ip"
LEGO_PATH="/var/lib/lego"
IP_CERT="${LEGO_PATH}/certificates/nym-ip.crt"
IP_KEY="${LEGO_PATH}/certificates/nym-ip.key"
IP_ADDRESSES=("${PUBLIC_IP}")
[[ -n "${PUBLIC_IPV6}" ]] && IP_ADDRESSES+=("${PUBLIC_IPV6}")
LEGO_SERVER="${LEGO_SERVER:-https://acme-v02.api.letsencrypt.org/directory}"

# hostname site, with the certbot certificate
HOST_WEBROOT="/var/www/${NODE_HOSTNAME}"
HOST_CERT="/etc/letsencrypt/live/${NODE_HOSTNAME}/fullchain.pem"
HOST_KEY="/etc/letsencrypt/live/${NODE_HOSTNAME}/privkey.pem"

NYM_NODE="${NYM_NODE:-$HOME/nym-binaries/nym-node}"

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

NYM_CONFIG="$(resolve_nym_node_config)"
# every nym-node call below passes --config-file "${NYM_CONFIG}" and no id: nym-node cannot
# create a node from a config file alone, so a wrong path fails instead of making a second
# node, and it refuses an id next to a config file
unset NYMNODE_ID
echo "nym-node config: ${NYM_CONFIG}"

echo
echo "* * * Starting nginx configuration (landing page, reverse proxy, WSS) * * *"

# --- ensure nginx and certbot present (as the role does) ---
apt-get update -y >/dev/null 2>&1 || true
apt-get install -y nginx certbot python3-certbot-nginx >/dev/null 2>&1 || true

# lego for the IP address certificate; a failed check stops here, before nginx changes
if ! install_lego; then
  echo "lego was not installed; nothing was changed" >&2
  exit 1
fi

###############################################################################
# step 1: SSL options snippet (own defaults, not certbot's)
###############################################################################
mkdir -p "${SNIPPETS}"
cat > "${SSL_SNIPPET}" <<'EOF'
ssl_session_cache shared:NYMSSL:10m;
ssl_session_timeout 1d;
ssl_session_tickets off;

ssl_protocols TLSv1.2 TLSv1.3;
ssl_prefer_server_ciphers off;

# Reasonable modern cipher set (works across Ubuntu nginx builds)
ssl_ciphers "ECDHE-ECDSA-AES128-GCM-SHA256:ECDHE-RSA-AES128-GCM-SHA256:ECDHE-ECDSA-AES256-GCM-SHA384:ECDHE-RSA-AES256-GCM-SHA384:ECDHE-ECDSA-CHACHA20-POLY1305:ECDHE-RSA-CHACHA20-POLY1305";

# OCSP stapling is nice but can break if resolver isn't set; keep minimal here.
EOF

# nginx -V prints "built with OpenSSL X" and, when the library loaded at run time
# differs, "running with OpenSSL Y". The run-time version is the one that counts.
NGINX_V="$(nginx -V 2>&1 || true)"
OPENSSL_VERSION="$(sed -nE 's/.*running with OpenSSL ([0-9]+\.[0-9]+\.[0-9]+).*/\1/p' <<< "${NGINX_V}" | head -n1)"
if [[ -z "${OPENSSL_VERSION}" ]]; then
  OPENSSL_VERSION="$(sed -nE 's/.*built with OpenSSL ([0-9]+\.[0-9]+\.[0-9]+).*/\1/p' <<< "${NGINX_V}" | head -n1)"
fi
OPENSSL_VERSION="${OPENSSL_VERSION:-0}"

# Older OpenSSL versions reject the tuple syntax and nginx -t fails, so the line is
# written only on 3.5 or later
PQ_GROUPS="?*X25519MLKEM768:?SecP384r1MLKEM1024:?MLKEM1024 / ?*X25519:?secp256r1 / ?X448:?secp384r1:?secp521r1 / ?ffdhe2048:?ffdhe3072"
if dpkg --compare-versions "${OPENSSL_VERSION}" ge 3.5; then
  cat >> "${SSL_SNIPPET}" <<EOF

# Post-quantum key exchange (TLS 1.3, OpenSSL ${OPENSSL_VERSION}). The first tuple
# holds only ML-KEM groups; the rest is the OpenSSL 3.5 default list.
ssl_ecdh_curve "${PQ_GROUPS}";
EOF
else
  echo "This host has no post-quantum key exchange. nginx runs with OpenSSL ${OPENSSL_VERSION}, and ML-KEM in TLS needs OpenSSL 3.5 or later. Upgrade the host to Ubuntu 26.04 or Debian 13."
fi

###############################################################################
# vhost writers, one call per site. Step 4 calls write_tls_vhosts before the restart
# for the certificates that exist, and step 7 again after the ACME clients
###############################################################################

# HTTP vhost: NAME SERVER_NAME WEBROOT DEFAULT(true|false) CERT_FILE
write_http_vhost() {
  local name="$1" server_name="$2" webroot="$3" default="$4" cert="$5"
  local listen_opts=""
  [[ "${default}" == "true" ]] && listen_opts=" default_server"
  cat > "${SITES_AVAIL}/${name}" <<EOF
server {
    listen 80${listen_opts};
    listen [::]:80${listen_opts};

    server_name ${server_name};

    root ${webroot};
    index index.html;

    # must stay a ^~ match ahead of the proxy below: http-01 for hostname and IP certificates
    location ^~ /.well-known/acme-challenge/ {
        default_type "text/plain";
        try_files \$uri =404;
    }

$( if [[ -s "${cert}" ]]; then
cat <<'LOC'
    location / {
        return 301 https://$host:8443$request_uri;
    }
LOC
else
cat <<'LOC'
    # no certificate for this site yet: landing page from the web root, everything else
    # (node API) from nym-node
    location / {
        try_files $uri $uri/ @node;
    }

    location @node {
        proxy_pass http://127.0.0.1:8080;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
    }
LOC
fi )
}
EOF
  ln -sf "${SITES_AVAIL}/${name}" "${SITES_EN}/${name}"
}

# HTTPS vhost (HTTPS_PORT) -> nym-node API 8080: NAME SERVER_NAME DEFAULT CERT KEY
write_ssl_vhost() {
  local name="$1" server_name="$2" default="$3" cert="$4" key="$5"
  local listen_opts=""
  [[ "${default}" == "true" ]] && listen_opts=" default_server"
  cat > "${SITES_AVAIL}/${name}" <<EOF
server {
    listen ${HTTPS_PORT} ssl${listen_opts};
    listen [::]:${HTTPS_PORT} ssl${listen_opts};

    server_name ${server_name};

    ssl_certificate     ${cert};
    ssl_certificate_key ${key};
    include ${SSL_SNIPPET};

    location / {
        proxy_pass http://127.0.0.1:8080;
        proxy_set_header X-Real-IP \$remote_addr;
        proxy_set_header Host \$host;
        proxy_set_header X-Forwarded-For \$proxy_add_x_forwarded_for;
    }
}
EOF
  ln -sf "${SITES_AVAIL}/${name}" "${SITES_EN}/${name}"
}

# WSS vhost (9001) -> clients port 9000: NAME SERVER_NAME DEFAULT CERT KEY
write_wss_vhost() {
  local name="$1" server_name="$2" default="$3" cert="$4" key="$5"
  local listen_opts=""
  [[ "${default}" == "true" ]] && listen_opts=" default_server"
  cat > "${SITES_AVAIL}/${name}" <<EOF
server {
    listen 9001 ssl${listen_opts};
    listen [::]:9001 ssl${listen_opts};

    server_name ${server_name};

    ssl_certificate     ${cert};
    ssl_certificate_key ${key};
    include ${SSL_SNIPPET};

    access_log /var/log/nginx/access.log;
    error_log  /var/log/nginx/error.log;

    location /favicon.ico {
        return 204;
        access_log off;
        log_not_found off;
    }

    location / {
        add_header 'Access-Control-Allow-Origin' '*' always;
        add_header 'Access-Control-Allow-Credentials' 'true' always;
        add_header 'Access-Control-Allow-Methods' 'GET, POST, OPTIONS, HEAD' always;
        add_header 'Access-Control-Allow-Headers' '*' always;

        proxy_http_version 1.1;
        proxy_set_header Upgrade \$http_upgrade;
        proxy_set_header Connection "Upgrade";
        proxy_set_header X-Forwarded-For \$remote_addr;

        proxy_pass http://localhost:9000;
        proxy_intercept_errors on;
    }
}
EOF
  ln -sf "${SITES_AVAIL}/${name}" "${SITES_EN}/${name}"
}

# HTTPS and WSS vhosts of every site whose certificate exists
write_tls_vhosts() {
  if [[ -s "${IP_CERT}" ]]; then
    write_ssl_vhost nym-ip-ssl _ true "${IP_CERT}" "${IP_KEY}"
    write_wss_vhost nym-ip-wss _ true "${IP_CERT}" "${IP_KEY}"
  fi
  if [[ -n "${NODE_HOSTNAME}" && -s "${HOST_CERT}" ]]; then
    write_ssl_vhost "${NODE_HOSTNAME}-ssl" "${NODE_HOSTNAME}" false "${HOST_CERT}" "${HOST_KEY}"
    write_wss_vhost nym-wss-config "${NODE_HOSTNAME}" false "${HOST_CERT}" "${HOST_KEY}"
    # drop the legacy filename from older script versions, now that nym-wss-config serves 9001
    rm -f "${SITES_EN}/wss-config-nym" "${SITES_AVAIL}/wss-config-nym" || true
  fi
}

###############################################################################
# step 2: landing page (local fetch -> github -> minimal fallback)
###############################################################################
WEBROOTS=("${IP_WEBROOT}")
[[ -n "${NODE_HOSTNAME}" ]] && WEBROOTS+=("${HOST_WEBROOT}")
mkdir -p "${WEBROOTS[@]}"

SCRIPT_DIR="$(dirname "${ENV_FILE:-./env.sh}")"
LOCAL_FETCHED_PAGE="${SCRIPT_DIR}/landing-page.html"
LANDING_PAGE="$(mktemp)"

if [[ -s "${LOCAL_FETCHED_PAGE}" ]]; then
  cp "${LOCAL_FETCHED_PAGE}" "${LANDING_PAGE}"
elif curl -fsSL \
  https://raw.githubusercontent.com/nymtech/nym/develop/scripts/nym-node-setup/landing-page.html \
  -o "${LANDING_PAGE}"; then
  :
else
  cat > "${LANDING_PAGE}" <<EOF
<!DOCTYPE html>
<html>
<head><title>nym node</title></head>
<body style="font-family:sans-serif;text-align:center;padding:2em;">
<h1>nym exit gateway</h1>
<p>this is a nym exit gateway.</p>
<p>Operator contact: <a href="mailto:${EMAIL}">${EMAIL}</a></p>
</body>
</html>
EOF
fi
# the template carries <EMAIL> (<YOUR_EMAIL_ADDRESS> in older copies) for its maintainer link
EMAIL_SED="$(printf '%s' "${EMAIL}" | sed 's/[&|\\]/\\&/g')"
sed -i -e "s|<EMAIL>|${EMAIL_SED}|g" -e "s|<YOUR_EMAIL_ADDRESS>|${EMAIL_SED}|g" "${LANDING_PAGE}"
for webroot in "${WEBROOTS[@]}"; do
  install -m 0644 "${LANDING_PAGE}" "${webroot}/index.html"
  echo "Landing page at ${webroot}/index.html"
done
rm -f "${LANDING_PAGE}"

###############################################################################
# step 3: clean existing config + default site
###############################################################################
echo "Cleaning existing nginx configuration"
# nginx cannot serve a certificate without its key, and nginx -t would fail before lego on
# every run; without the certificate file lego orders a new pair
if [[ -s "${IP_CERT}" && ! -s "${IP_KEY}" ]]; then
  echo "The IP address certificate has no key; moving it aside so that a new one is ordered" >&2
  mv -f "${IP_CERT}" "${IP_CERT}.nokey"
fi
[[ -L "${SITES_EN}/default" ]] && unlink "${SITES_EN}/default" || true
rm -f "${SITES_AVAIL}/default" || true
# with a certificate the HTTPS and WSS vhosts stay enabled, so the restart before the
# ACME clients and their runs (re-issue included) keep them up
# (the legacy WSS vhost of older script versions is replaced in write_tls_vhosts)
if [[ ! -s "${IP_CERT}" ]]; then
  rm -f "${SITES_EN}/nym-ip-ssl" "${SITES_EN}/nym-ip-wss" || true
fi
if [[ -n "${NODE_HOSTNAME}" && ! -s "${HOST_CERT}" ]]; then
  rm -f "${SITES_EN}/${NODE_HOSTNAME}-ssl" "${SITES_EN}/nym-wss-config" || true
  rm -f "${SITES_EN}/wss-config-nym" "${SITES_AVAIL}/wss-config-nym" || true
fi

###############################################################################
# step 4: HTTP vhosts (ACME challenge, redirect or landing page / API) - always enabled
###############################################################################
write_http_vhost nym-ip _ "${IP_WEBROOT}" true "${IP_CERT}"
if [[ -n "${NODE_HOSTNAME}" ]]; then
  write_http_vhost "${NODE_HOSTNAME}" "${NODE_HOSTNAME}" "${HOST_WEBROOT}" false "${HOST_CERT}"
fi

# write the HTTPS and WSS vhosts of the certificates that exist now, so that nginx -t
# below checks them with the current SSL snippet and the restart serves them (as the
# role does). An HTTPS vhost on 443 from an earlier version is rewritten on 8443 here
write_tls_vhosts

# nym-node-cli.py opens 8443 on ufw-managed nodes; this covers a rerun of the script alone
# after the move from 443. Network Tunnel Manager gateways do not use ufw
if command -v ufw >/dev/null 2>&1 && ufw status 2>/dev/null | grep -q '^Status: active'; then
  ufw allow "${HTTPS_PORT}/tcp" >/dev/null
fi

# nginx must be up for the ACME http-01 challenge
nginx -t
systemctl enable nginx >/dev/null 2>&1 || true
systemctl restart nginx || systemctl start nginx

###############################################################################
# step 5: hostname certificate (certonly - never lets certbot edit vhosts)
###############################################################################
CERTBOT_RC=0
KEY_RC=0
if [[ -n "${NODE_HOSTNAME}" ]]; then
  echo "Requesting Let's Encrypt certificate for ${NODE_HOSTNAME}"
  # re-issue once when the existing certificate has no P-384 key (RSA from certbot 1.21,
  # P-256 from certbot 2.x); later runs and renewals keep P-384.
  # A successful forced re-issue writes REISSUE_MARKER. While it exists and the key is still
  # not P-384, the script forces no new renewal, because each one counts against the
  # Let's Encrypt rate limit; it reports the problem instead. The Ansible role uses the same
  # marker. The IP address certificate from lego is P-384 from the start and has no marker.
  CERT_PEM="/etc/letsencrypt/live/${NODE_HOSTNAME}/cert.pem"
  REISSUE_MARKER="/var/lib/nym-node/p384-reissue-${NODE_HOSTNAME}"

  # RSA, or the curve name, such as prime256v1 or secp384r1
  cert_key_type() {
    local text
    text="$(openssl x509 -in "$1" -noout -text 2>/dev/null || true)"
    if grep -q rsaEncryption <<< "${text}"; then
      echo RSA
    else
      sed -nE 's/.*ASN1 OID: ([a-z0-9]+).*/\1/p' <<< "${text}" | head -n1
    fi
  }

  CERTBOT_RENEWAL=(--keep-until-expiring)
  RUN_CERTBOT=true
  FORCED=false
  if [[ -s "${CERT_PEM}" ]]; then
    if [[ "$(cert_key_type "${CERT_PEM}")" == secp384r1 ]]; then
      rm -f "${REISSUE_MARKER}"
    elif [[ -e "${REISSUE_MARKER}" ]]; then
      echo "A forced re-issue already ran for ${NODE_HOSTNAME} (${REISSUE_MARKER}); not forcing another one"
      RUN_CERTBOT=false
    else
      echo "The existing certificate has no P-384 key, re-issuing it once"
      CERTBOT_RENEWAL=(--cert-name "${NODE_HOSTNAME}" --force-renewal)
      FORCED=true
    fi
  fi

  if $RUN_CERTBOT; then
    certbot certonly --nginx \
      --non-interactive --agree-tos "${CERTBOT_RENEWAL[@]}" \
      --key-type ecdsa --elliptic-curve secp384r1 \
      -m "${EMAIL}" -d "${NODE_HOSTNAME}" || CERTBOT_RC=$?
    if [[ "${CERTBOT_RC}" -ne 0 ]]; then
      echo "certbot failed (exit code ${CERTBOT_RC}); continuing with the certificate that exists, if any" >&2
    elif $FORCED; then
      mkdir -p "$(dirname "${REISSUE_MARKER}")"
      echo "certbot re-issued the certificate for ${NODE_HOSTNAME} with --force-renewal --key-type ecdsa --elliptic-curve secp384r1" > "${REISSUE_MARKER}"
    fi
  fi

  # a forced re-issue ran now or on an earlier run: the key must be P-384 now
  if [[ -s "${CERT_PEM}" ]]; then
    CERT_KEY_TYPE="$(cert_key_type "${CERT_PEM}")"
    if [[ "${CERT_KEY_TYPE}" == secp384r1 ]]; then
      rm -f "${REISSUE_MARKER}"
    elif [[ -e "${REISSUE_MARKER}" ]]; then
      echo "The certificate for ${NODE_HOSTNAME} still has a key of type ${CERT_KEY_TYPE:-unknown} after a forced re-issue with --key-type ecdsa --elliptic-curve secp384r1: certbot kept the old key. Check the certbot version and /etc/letsencrypt/renewal/${NODE_HOSTNAME}.conf. The node keeps serving the old certificate. No further forced renewal runs while ${REISSUE_MARKER} exists. Fix certbot, delete that file, and run again." >&2
      KEY_RC=1
    fi
  fi
fi

###############################################################################
# step 6: IP address certificate (lego) and its renewal timer
###############################################################################
# a run requests a certificate only when none exists, when the one that exists has expired,
# or when it does not hold exactly the intended addresses (an address changed, was added or
# removed, or an earlier run fell back to IPv4 only); renewal is the timer's job. lego runs
# under the lock of lego-renew.service, so a timer run and this script do not both write
# LEGO_PATH
LEGO_RC=0
LEGO_LOCK="/run/lock/lego.lock"
LEGO_ARGS=(--path "${LEGO_PATH}" --server "${LEGO_SERVER}" --email "${EMAIL}" --accept-tos
  --key-type EC384 --http --http.webroot "${IP_WEBROOT}" --cert.name nym-ip --profile shortlived)

# an expired certificate covers no address
covers() {
  openssl x509 -in "${IP_CERT}" -noout -checkend 0 >/dev/null 2>&1 \
    && openssl x509 -in "${IP_CERT}" -noout -checkip "$1" 2>/dev/null | grep -F ' does match certificate' >/dev/null
}

# lego renews for the union of -d and the addresses in the certificate, so a certificate with
# a removed address needs a new order
covers_all() {
  local address count
  [[ -s "${IP_CERT}" ]] || return 1
  for address in "${IP_ADDRESSES[@]}"; do covers "${address}" || return 1; done
  count="$(openssl x509 -in "${IP_CERT}" -noout -ext subjectAltName 2>/dev/null | grep -o 'IP Address:' | wc -l)"
  [[ "${count}" -eq "${#IP_ADDRESSES[@]}" ]]
}

# true when the certificate holds an address that is not in IP_ADDRESSES (a removed address)
holds_other_addresses() {
  local address covered=0 count
  for address in "${IP_ADDRESSES[@]}"; do
    if covers "${address}"; then covered=$((covered + 1)); fi
  done
  count="$(openssl x509 -in "${IP_CERT}" -noout -ext subjectAltName 2>/dev/null | grep -o 'IP Address:' | wc -l)"
  [[ "${count}" -gt "${covered}" ]]
}

lego_order() {
  # lego run renews an existing certificate for the addresses in that certificate and
  # ignores -d; --force-cert-domains makes it order a certificate for the -d addresses
  local args=("${LEGO_ARGS[@]}" --no-random-sleep --force-cert-domains) address rc=0
  for address in "$@"; do args+=(-d "${address}"); done
  # a timer run holds the lock during its random delay, which can last several minutes
  if ! flock -n "${LEGO_LOCK}" true; then
    echo "Waiting for the lego lock ${LEGO_LOCK}: another lego run (for example lego-renew.service) holds it. This can take several minutes."
  fi
  # after a rate limit lego waits as long as the CA asks for, which can be hours
  flock "${LEGO_LOCK}" timeout 300 "${LEGO_BIN}" run "${args[@]}" || rc=$?
  if [[ "${rc}" -eq 124 ]]; then
    echo "lego gave up after 300 seconds. Let's Encrypt may be limiting requests for these addresses: wait a day before you run this again" >&2
  fi
  return "${rc}"
}

if ! covers_all; then
  COVERED_IPV4=false
  HOLDS_OTHER=false
  covers "${PUBLIC_IP}" && COVERED_IPV4=true
  [[ -s "${IP_CERT}" ]] && holds_other_addresses && HOLDS_OTHER=true
  echo "Requesting Let's Encrypt certificate for ${IP_ADDRESSES[*]}"
  ORDER_RC=0
  lego_order "${IP_ADDRESSES[@]}" || ORDER_RC=$?
  if [[ "${ORDER_RC}" -ne 0 ]]; then
    if [[ "${COVERED_IPV4}" == true && "${HOLDS_OTHER}" == true ]]; then
      # lego renews for the union of -d and the addresses in the certificate, so the
      # renewal fails once the removed address no longer answers the challenge
      echo "lego could not order a certificate for ${IP_ADDRESSES[*]}. The certificate still holds an address that the node no longer announces, so its renewal can fail" >&2
      LEGO_RC="${ORDER_RC}"
    elif [[ "${COVERED_IPV4}" == true ]]; then
      # a new IPv4-only order would only spend the duplicate certificate limit
      echo "lego could not add ${IP_ADDRESSES[*]:1}; the certificate for ${PUBLIC_IP} stays" >&2
    elif [[ ${#IP_ADDRESSES[@]} -gt 1 ]]; then
      # an IPv6 challenge can fail, or a shared IPv6 /64 can reach its order limit
      echo "Retrying for ${PUBLIC_IP} only" >&2
      lego_order "${PUBLIC_IP}" || LEGO_RC=$?
    else
      LEGO_RC="${ORDER_RC}"
    fi
  fi
  if [[ "${LEGO_RC}" -ne 0 ]]; then
    echo "lego failed (exit code ${LEGO_RC}); continuing with the IP address certificate that exists, if any" >&2
  fi
fi

COVERED_IPS=()
if [[ -s "${IP_CERT}" ]]; then
  for address in "${IP_ADDRESSES[@]}"; do
    if covers "${address}"; then COVERED_IPS+=("${address}"); fi
  done
fi

if [[ ${#COVERED_IPS[@]} -gt 0 ]]; then
  # lego renews only when the certificate is due: at about half of its lifetime for a
  # short-lived certificate, or earlier when the CA asks for it through ARI. While the play or
  # this script holds the lock, the run ends without error. The reload after each run also
  # repeats a reload that failed after an earlier renewal
  cat > /etc/systemd/system/lego-renew.service <<EOF
[Unit]
Description=Renew the IP address certificate with lego
Wants=network-online.target
After=network-online.target

[Service]
Type=oneshot
Environment=LEGO_EXPERIMENTAL_NOT_FOUND_RETRY=true
# after a rate limit lego can wait for hours, and it holds the lock
TimeoutStartSec=30min
ExecStart=flock -n -E 0 ${LEGO_LOCK} ${LEGO_BIN} run ${LEGO_ARGS[*]}$(printf ' -d %s' "${COVERED_IPS[@]}")
ExecStartPost=systemctl reload nginx
EOF
  cat > /etc/systemd/system/lego-renew.timer <<'EOF'
[Unit]
Description=Check the IP address certificate for renewal four times a day

[Timer]
OnCalendar=*-*-* 00/6:00:00
RandomizedDelaySec=1h
Persistent=true

[Install]
WantedBy=timers.target
EOF
  systemctl daemon-reload
  systemctl enable --now lego-renew.timer >/dev/null
fi

# clients take wss://<announced address>, so a certificate must cover every announced
# address. As in the role, this holds whenever the certificate exists (also when it covers
# none of the current addresses), and not on a mixnode, which announces no WSS. The node
# config counts too: it can hold an address from an earlier run that this run does not have
CONFIG_IPS=()
CONFIG_WSS_PORT=0
if [[ -s "${NYM_CONFIG}" ]]; then
  while read -r address; do
    [[ -n "${address}" ]] && CONFIG_IPS+=("${address}")
  done < <(sed -n '/^public_ips *= *\[/,/\]/p' "${NYM_CONFIG}" | grep -oE "['\"][0-9A-Fa-f.:]+['\"]" | tr -d "'\"")
  CONFIG_WSS_PORT="$(sed -nE 's/^announce_wss_port *= *([0-9]+).*/\1/p' "${NYM_CONFIG}" | head -n1)"
  CONFIG_WSS_PORT="${CONFIG_WSS_PORT:-0}"
fi

# the restart decision comes from the running node, not from the config file: a failed
# init can save the config before it fails, so a checksum pair can miss a change
NODE_API="http://127.0.0.1:8080"
# running_announcement_matches WSS_PORT ADDRESS...
running_announcement_matches() {
  local websockets host
  websockets="$(curl -fsS --max-time 5 "${NODE_API}/api/v1/gateway/client-interfaces/mixnet-websockets" 2>/dev/null)" || return 1
  host="$(curl -fsS --max-time 5 "${NODE_API}/api/v1/host-information" 2>/dev/null)" || return 1
  python3 -c 'import ipaddress, json, sys
announced = {ipaddress.ip_address(a) for a in json.loads(sys.argv[3])["data"]["ip_address"]}
intended = {ipaddress.ip_address(a) for a in sys.argv[4:]}
sys.exit(0 if json.loads(sys.argv[2]).get("wss_port") == int(sys.argv[1]) and announced == intended else 1)' \
    "$1" "${websockets}" "${host}" "${@:2}"
}

###############################################################################
# step 7: HTTPS + WSS vhosts - only for the certificates that exist
###############################################################################
# the HTTP vhosts again: they redirect to HTTPS on 8443 once their certificate exists
write_http_vhost nym-ip _ "${IP_WEBROOT}" true "${IP_CERT}"
if [[ -n "${NODE_HOSTNAME}" ]]; then
  write_http_vhost "${NODE_HOSTNAME}" "${NODE_HOSTNAME}" "${HOST_WEBROOT}" false "${HOST_CERT}"
fi
write_tls_vhosts
nginx -t

if [[ -s "${IP_CERT}" || -s "${HOST_CERT}" ]]; then
  systemctl restart nginx
else
  echo "No certificate, HTTPS and WSS vhosts NOT enabled (HTTP only)"
fi

# after the nginx restart above, so that a failed write-back does not leave nginx on the old
# certificate; the role reloads nginx before its write-back too
COVERAGE_RC=0
UNCOVERED_IPS=()
for address in "${IP_ADDRESSES[@]}" "${CONFIG_IPS[@]}"; do
  [[ " ${COVERED_IPS[*]} ${UNCOVERED_IPS[*]} " == *" ${address} "* ]] || UNCOVERED_IPS+=("${address}")
done
if [[ -s "${IP_CERT}" && "${MODE:-}" != "mixnode" && ${#UNCOVERED_IPS[@]} -gt 0 ]]; then
  COVERAGE_RC=1
  echo "The IP address certificate does not cover ${UNCOVERED_IPS[*]}. Open tcp/80 on that address and run again, or stop announcing it." >&2
  # a WSS port from an earlier run stays in the config, so the config must hold only covered
  # addresses, and the running node must stop announcing the others
  if [[ ${#COVERED_IPS[@]} -gt 0 && "${CONFIG_WSS_PORT}" -gt 0 && -x "${NYM_NODE}" ]]; then
    echo "Writing the covered addresses ${COVERED_IPS[*]} back to the node config" >&2
    "${NYM_NODE}" run --config-file "${NYM_CONFIG}" ${MODE:+--mode "${MODE}"} -w --init-only --public-ips "$(IFS=,; echo "${COVERED_IPS[*]}")"
    if systemctl is-active --quiet nym-node 2>/dev/null \
      && ! running_announcement_matches "${CONFIG_WSS_PORT}" "${COVERED_IPS[@]}"; then
      echo "Restarting nym-node so that it announces only ${COVERED_IPS[*]}" >&2
      systemctl restart nym-node
    fi
  fi
fi

###############################################################################
# step 8: announce WSS
###############################################################################
NODE_RC=0
if [[ ${#COVERED_IPS[@]} -gt 0 && "${COVERAGE_RC}" -eq 0 && "${MODE:-}" != "mixnode" && -x "${NYM_NODE}" && ! -s "${NYM_CONFIG}" ]]; then
  NODE_RC=1
  echo "No nym-node config at ${NYM_CONFIG}, so WSS is not announced. Set NYM_NODE_ID or NYMNODE_CONFIG to your node and run again." >&2
elif [[ ${#COVERED_IPS[@]} -gt 0 && "${COVERAGE_RC}" -eq 0 && "${MODE:-}" != "mixnode" && -x "${NYM_NODE}" ]]; then
  echo "Announcing ${IP_ADDRESSES[*]} and --announce-wss-port 9001"
  "${NYM_NODE}" run --config-file "${NYM_CONFIG}" ${MODE:+--mode "${MODE}"} -w --init-only \
    --public-ips "$(IFS=,; echo "${IP_ADDRESSES[*]}")" --announce-wss-port 9001
  if systemctl is-active --quiet nym-node 2>/dev/null && ! running_announcement_matches 9001 "${IP_ADDRESSES[@]}"; then
    systemctl restart nym-node
  fi
fi

###############################################################################
# step 9: summary
###############################################################################
echo "done."
https_suffix=":${HTTPS_PORT}"
for address in "${COVERED_IPS[@]}"; do
  [[ "${address}" == *:* ]] && address="[${address}]"
  echo "https : https://${address}${https_suffix}"
  echo "wss   : wss://${address}:9001"
done
if [[ -n "${NODE_HOSTNAME}" ]]; then
  echo "http  : http://${NODE_HOSTNAME}"
  if [[ -s "${HOST_CERT}" ]]; then
    echo "https : https://${NODE_HOSTNAME}${https_suffix}"
    echo "wss   : wss://${NODE_HOSTNAME}:9001"
  fi
fi

# a certbot or lego failure, a hostname key that is not P-384, or an IP address certificate
# that does not cover every announced address does not stop the setup above, but the
# script reports it
if [[ "${CERTBOT_RC}" -ne 0 ]]; then
  exit "${CERTBOT_RC}"
fi
if [[ "${KEY_RC}" -ne 0 ]]; then
  exit "${KEY_RC}"
fi
if [[ "${LEGO_RC}" -ne 0 ]]; then
  exit "${LEGO_RC}"
fi
if [[ "${NODE_RC}" -ne 0 ]]; then
  exit "${NODE_RC}"
fi
if [[ "${COVERAGE_RC}" -ne 0 ]]; then
  echo "The IP address certificate does not cover ${UNCOVERED_IPS[*]}; this run did not announce WSS." >&2
  exit "${COVERAGE_RC}"
fi
