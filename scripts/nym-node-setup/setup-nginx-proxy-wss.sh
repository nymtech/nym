#!/usr/bin/env bash
set -euo pipefail

# nginx reverse-proxy + WSS setup for a Nym exit gateway.
#
# This mirrors the Ansible role at ansible/nym-node/roles/nginx exactly:
#   - HTTP vhost (port 80): ACME challenge + landing page and node API (proxied to 8080);
#     redirects to HTTPS instead when HTTPS runs on 443
#   - own SSL options snippet (does NOT rely on certbot-generated files); on OpenSSL 3.5
#     or later it sets ssl_ecdh_curve so that nginx prefers ML-KEM key exchange
#   - certbot certonly --nginx (obtain only; never lets certbot rewrite vhosts) with an
#     ECDSA P-384 key; an existing certificate with another key type is re-issued once.
#     A certbot failure keeps the current certificate and vhosts, and the script exits
#     with certbot's exit code at the end. A re-issue that leaves the key not P-384 is
#     forced only once per hostname, and the script exits with 1 at the end
#   - HTTPS vhost (HTTPS_PORT): reverse proxy to nym-node API on 127.0.0.1:8080
#     HTTPS_PORT defaults to 8443 on WireGuard gateways, so the bridge can use 443
#     for its TLS transport, and to 443 everywhere else. Set HTTPS_PORT=443 to keep 443.
#   - WSS vhost (9001): proxy to 127.0.0.1:9000 with CORS + upgrade headers
# SSL/WSS vhosts are only enabled once a certificate actually exists.

if [[ "$(id -u)" -ne 0 ]]; then
  echo "This script must be run as root."
  exit 1
fi

# --- load env (matches the CLI: ENV_FILE, else ./env.sh) ---
# an HTTPS_PORT given on the command line wins over the one saved in env.sh
_HTTPS_PORT_ARG="${HTTPS_PORT:-}"
if [[ -n "${ENV_FILE:-}" && -f "${ENV_FILE}" ]]; then
  set -a; . "${ENV_FILE}"; set +a
elif [[ -f "./env.sh" ]]; then
  set -a; . ./env.sh; set +a
fi

: "${HOSTNAME:?HOSTNAME not set}"
: "${EMAIL:?EMAIL not set}"

export DEBIAN_FRONTEND=noninteractive
[[ -n "${_HTTPS_PORT_ARG}" ]] && HTTPS_PORT="${_HTTPS_PORT_ARG}"

# HTTPS port: 8443 on WireGuard gateways (port 443 goes to the bridge), 443 elsewhere
if [[ -z "${HTTPS_PORT:-}" ]]; then
  if [[ "${WIREGUARD:-false}" == "true" ]]; then HTTPS_PORT=8443; else HTTPS_PORT=443; fi
fi
if [[ ! "${HTTPS_PORT}" =~ ^[0-9]+$ ]] || [[ "${HTTPS_PORT}" =~ ^(80|8080|9000|9001)$ ]]; then
  echo "HTTPS_PORT=${HTTPS_PORT} is not usable (must be a free port, not 80/8080/9000/9001)"
  exit 1
fi

WEBROOT="/var/www/${HOSTNAME}"
SITES_AVAIL="/etc/nginx/sites-available"
SITES_EN="/etc/nginx/sites-enabled"
SNIPPETS="/etc/nginx/snippets"

HTTP_CONF="${SITES_AVAIL}/${HOSTNAME}"
SSL_CONF="${SITES_AVAIL}/${HOSTNAME}-ssl"
WSS_CONF="${SITES_AVAIL}/nym-wss-config"     # matches Ansible role filename
SSL_SNIPPET="${SNIPPETS}/nym-ssl-options.conf"

echo
echo "* * * Starting nginx configuration (landing page, reverse proxy, WSS) * * *"

# --- ensure nginx and certbot present (as the role does) ---
apt-get update -y >/dev/null 2>&1 || true
apt-get install -y nginx certbot python3-certbot-nginx >/dev/null 2>&1 || true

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
# HTTPS + WSS vhosts for the certificate; step 4 writes them before the restart when
# the certificate exists, and step 6 after certbot
###############################################################################
write_tls_vhosts() {
  # HTTPS vhost (HTTPS_PORT) -> nym-node API 8080
  cat > "${SSL_CONF}" <<EOF
server {
    listen ${HTTPS_PORT} ssl;
    listen [::]:${HTTPS_PORT} ssl;

    server_name ${HOSTNAME};

    ssl_certificate     /etc/letsencrypt/live/${HOSTNAME}/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/${HOSTNAME}/privkey.pem;
    include ${SSL_SNIPPET};

    location / {
        proxy_pass http://127.0.0.1:8080;
        proxy_set_header X-Real-IP \$remote_addr;
        proxy_set_header Host \$host;
        proxy_set_header X-Forwarded-For \$proxy_add_x_forwarded_for;
    }
}
EOF
  ln -sf "${SSL_CONF}" "${SITES_EN}/${HOSTNAME}-ssl"

  # WSS vhost (9001) -> clients port 9000
  cat > "${WSS_CONF}" <<EOF
server {
    listen 9001 ssl;
    listen [::]:9001 ssl;

    server_name ${HOSTNAME};

    ssl_certificate     /etc/letsencrypt/live/${HOSTNAME}/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/${HOSTNAME}/privkey.pem;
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
  ln -sf "${WSS_CONF}" "${SITES_EN}/nym-wss-config"
  # drop the legacy filename from older script versions, now that nym-wss-config serves 9001
  rm -f "${SITES_EN}/wss-config-nym" "${SITES_AVAIL}/wss-config-nym" || true
}

###############################################################################
# step 2: landing page (local fetch -> github -> minimal fallback)
###############################################################################
mkdir -p "${WEBROOT}"

SCRIPT_DIR="$(dirname "${ENV_FILE:-./env.sh}")"
LOCAL_FETCHED_PAGE="${SCRIPT_DIR}/landing-page.html"

if [[ -s "${LOCAL_FETCHED_PAGE}" ]]; then
  cp "${LOCAL_FETCHED_PAGE}" "${WEBROOT}/index.html"
elif curl -fsSL \
  https://raw.githubusercontent.com/nymtech/nym/develop/scripts/nym-node-setup/landing-page.html \
  -o "${WEBROOT}/index.html"; then
  :
else
  cat > "${WEBROOT}/index.html" <<EOF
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
echo "Landing page at ${WEBROOT}/index.html"

###############################################################################
# step 3: clean existing config for this host + default site
###############################################################################
echo "Cleaning existing nginx configuration"
CERT_EXISTS=false
[[ -s "/etc/letsencrypt/live/${HOSTNAME}/fullchain.pem" ]] && CERT_EXISTS=true

[[ -L "${SITES_EN}/default" ]] && unlink "${SITES_EN}/default" || true
rm -f "${SITES_AVAIL}/default" || true
rm -f "${SITES_EN}/${HOSTNAME}" || true
# with a certificate the HTTPS and WSS vhosts stay enabled, so the restart before certbot
# and a certbot run (re-issue included) keep them up
# (the legacy WSS vhost of older script versions is replaced in write_tls_vhosts)
if ! $CERT_EXISTS; then
  rm -f "${SITES_EN}/${HOSTNAME}-ssl" "${SITES_EN}/nym-wss-config" || true
  rm -f "${SITES_EN}/wss-config-nym" "${SITES_AVAIL}/wss-config-nym" || true
fi

###############################################################################
# step 4: HTTP vhost (ACME challenge + landing page / API, or redirect) - always enabled
###############################################################################

cat > "${HTTP_CONF}" <<EOF
server {
    listen 80;
    listen [::]:80;

    server_name ${HOSTNAME};

    root ${WEBROOT};
    index index.html;

    location ^~ /.well-known/acme-challenge/ {
        default_type "text/plain";
        try_files \$uri =404;
    }

$( if $CERT_EXISTS && [[ "${HTTPS_PORT}" == "443" ]]; then
cat <<'LOC'
    location / {
        return 301 https://$host$request_uri;
    }
LOC
else
cat <<'LOC'
    # landing page from the web root, everything else (node API) from nym-node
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
ln -sf "${HTTP_CONF}" "${SITES_EN}/${HOSTNAME}"

# going back to 443 while the bridge still holds it: nginx cannot bind 443 until the
# bridge script releases it (step 6), so the hand-over case keeps the current vhosts here
BRIDGE_HOLDS_443=false
if [[ "${HTTPS_PORT}" == "443" ]] && grep -q '"nym-bridge"' <<< "$(ss -ltnpH 'sport = :443' 2>/dev/null || true)"; then
  BRIDGE_HOLDS_443=true
fi

# with a certificate, write the HTTPS and WSS vhosts now, so that nginx -t below checks
# them with the current SSL snippet and the restart serves them (as the role does)
if $CERT_EXISTS && ! $BRIDGE_HOLDS_443; then
  write_tls_vhosts
fi

# nginx must be up for the ACME http-01 challenge
nginx -t
systemctl enable nginx >/dev/null 2>&1 || true
systemctl restart nginx || systemctl start nginx

###############################################################################
# step 5: obtain certificate (certonly - never lets certbot edit vhosts)
###############################################################################
echo "Requesting Let's Encrypt certificate for ${HOSTNAME}"
# re-issue once when the existing certificate has no P-384 key (RSA from certbot 1.21,
# P-256 from certbot 2.x); later runs and renewals keep P-384.
# A successful forced re-issue writes REISSUE_MARKER. While it exists and the key is still
# not P-384, the script forces no new renewal, because each one counts against the
# Let's Encrypt rate limit; it reports the problem instead. The Ansible role uses the same
# marker.
CERT_PEM="/etc/letsencrypt/live/${HOSTNAME}/cert.pem"
REISSUE_MARKER="/var/lib/nym-node/p384-reissue-${HOSTNAME}"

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
    echo "A forced re-issue already ran for ${HOSTNAME} (${REISSUE_MARKER}); not forcing another one"
    RUN_CERTBOT=false
  else
    echo "The existing certificate has no P-384 key, re-issuing it once"
    CERTBOT_RENEWAL=(--cert-name "${HOSTNAME}" --force-renewal)
    FORCED=true
  fi
fi

CERTBOT_RC=0
if $RUN_CERTBOT; then
  certbot certonly --nginx \
    --non-interactive --agree-tos "${CERTBOT_RENEWAL[@]}" \
    --key-type ecdsa --elliptic-curve secp384r1 \
    -m "${EMAIL}" -d "${HOSTNAME}" || CERTBOT_RC=$?
  if [[ "${CERTBOT_RC}" -ne 0 ]]; then
    echo "certbot failed (exit code ${CERTBOT_RC}); continuing with the certificate that exists, if any" >&2
  elif $FORCED; then
    mkdir -p "$(dirname "${REISSUE_MARKER}")"
    echo "certbot re-issued the certificate for ${HOSTNAME} with --force-renewal --key-type ecdsa --elliptic-curve secp384r1" > "${REISSUE_MARKER}"
  fi
fi

# a forced re-issue ran now or on an earlier run: the key must be P-384 now
KEY_RC=0
if [[ -s "${CERT_PEM}" ]]; then
  CERT_KEY_TYPE="$(cert_key_type "${CERT_PEM}")"
  if [[ "${CERT_KEY_TYPE}" == secp384r1 ]]; then
    rm -f "${REISSUE_MARKER}"
  elif [[ -e "${REISSUE_MARKER}" ]]; then
    echo "The certificate for ${HOSTNAME} still has a key of type ${CERT_KEY_TYPE:-unknown} after a forced re-issue with --key-type ecdsa --elliptic-curve secp384r1: certbot kept the old key. Check the certbot version and /etc/letsencrypt/renewal/${HOSTNAME}.conf. The node keeps serving the old certificate. No further forced renewal runs while ${REISSUE_MARKER} exists. Fix certbot, delete that file, and run again." >&2
    KEY_RC=1
  fi
fi

###############################################################################
# step 6: HTTPS + WSS vhosts - only if the cert now exists
###############################################################################
if [[ -s "/etc/letsencrypt/live/${HOSTNAME}/fullchain.pem" ]]; then
  echo "Certificate detected, enabling HTTPS and WSS vhosts"

  write_tls_vhosts

  nginx -t
  # going back to 443 while the bridge still holds it: the bridge script releases 443 and
  # restarts nginx, so leave the new config in place and hand over
  if $BRIDGE_HOLDS_443; then
    echo "Port 443 is held by nym-bridge. Config written; to hand 443 back to nginx run:"
    echo "  curl -fsSL https://raw.githubusercontent.com/nymtech/nym/refs/heads/develop/scripts/nym-node-setup/quic_bridge_deployment.sh -o quic_bridge_deployment.sh && chmod +x quic_bridge_deployment.sh"
    echo "  HTTPS_PORT=443 ./quic_bridge_deployment.sh"
    echo "It releases 443 and restarts nginx."
    exit 3
  fi
  systemctl restart nginx
else
  echo "Certificate missing, HTTPS and WSS vhosts NOT enabled (HTTP only)"
fi

###############################################################################
# step 7: summary
###############################################################################
echo "done."
echo "http  : http://${HOSTNAME}"
if [[ -s "/etc/letsencrypt/live/${HOSTNAME}/fullchain.pem" ]]; then
  if [[ "${HTTPS_PORT}" == "443" ]]; then
    echo "https : https://${HOSTNAME}"
  else
    echo "https : https://${HOSTNAME}:${HTTPS_PORT}  (port 443 is left for the bridge)"
  fi
  echo "wss   : wss://${HOSTNAME}:9001"
else
  echo "https not active yet (no cert)"
fi

# a certbot failure or a key that is not P-384 does not stop the setup above, but the
# script reports it
if [[ "${CERTBOT_RC}" -ne 0 ]]; then
  exit "${CERTBOT_RC}"
fi
exit "${KEY_RC}"
