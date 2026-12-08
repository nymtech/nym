#!/usr/bin/env bash
# Helpers for run.sh. They run inside a test VM as root: guest.sh COMMAND [ARGS]
set -euo pipefail

TEST_HOSTNAME="${TEST_HOSTNAME:-gw.nymtls.test}"
TEST_EMAIL="${TEST_EMAIL:-ops@nymtls.test}"
PEBBLE_DIR=/opt/pebble
ACME_SERVER="https://localhost:14000/dir"
POLL_LOG=/var/log/nymtls-poll.log

# certbot calls made by the test itself (not by the role or the script) name the CA
# bundle explicitly; the role and the script find it in the system trust store
export REQUESTS_CA_BUNDLE="${PEBBLE_DIR}/ca.pem"

die() { echo "guest.sh: $*" >&2; exit 1; }

# Pebble on this VM, with its own CA for the ACME endpoint, validating http-01 on port 80
setup() {
  local binary="$1"
  install -m 0755 "$binary" /usr/local/bin/pebble
  mkdir -p "$PEBBLE_DIR"
  cd "$PEBBLE_DIR"

  openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 30 \
    -subj "/CN=nymtls test ACME CA" -keyout ca.key -out ca.pem \
    -addext "basicConstraints=critical,CA:TRUE" \
    -addext "keyUsage=critical,keyCertSign,cRLSign" 2>/dev/null
  openssl req -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes \
    -subj "/CN=localhost" -keyout server.key -out server.csr 2>/dev/null
  openssl x509 -req -in server.csr -CA ca.pem -CAkey ca.key -CAcreateserial -days 30 \
    -out server.pem -extfile <(printf '%s\n' \
      "basicConstraints=CA:FALSE" \
      "keyUsage=critical,digitalSignature" \
      "extendedKeyUsage=serverAuth" \
      "subjectAltName=DNS:localhost,IP:127.0.0.1" \
      "authorityKeyIdentifier=keyid" \
      "subjectKeyIdentifier=hash") 2>/dev/null

  cat > config.json <<EOF
{
  "pebble": {
    "listenAddress": "127.0.0.1:14000",
    "managementListenAddress": "127.0.0.1:15000",
    "certificate": "${PEBBLE_DIR}/server.pem",
    "privateKey": "${PEBBLE_DIR}/server.key",
    "httpPort": 80,
    "tlsPort": 443,
    "ocspResponderURL": "",
    "externalAccountBindingRequired": false,
    "certificateValidityPeriod": 7776000
  }
}
EOF

  cat > /etc/systemd/system/pebble.service <<EOF
[Unit]
Description=Pebble test ACME server
After=network-online.target

[Service]
Environment=PEBBLE_VA_NOSLEEP=1 PEBBLE_WFE_NONCEREJECT=0 PEBBLE_AUTHZREUSE=0
ExecStart=/usr/local/bin/pebble -config ${PEBBLE_DIR}/config.json
Restart=no

[Install]
WantedBy=multi-user.target
EOF
  systemctl daemon-reload
  systemctl enable --now pebble.service

  # the role and the script call certbot without --server: point it at Pebble through
  # certbot's own config file, and trust the Pebble CA system-wide
  install -m 0644 ca.pem /usr/local/share/ca-certificates/nymtls-acme.crt
  update-ca-certificates >/dev/null
  acme_config

  # http-01: Pebble resolves the test hostname to this VM
  grep -q " ${TEST_HOSTNAME}\$" /etc/hosts || echo "127.0.0.1 ${TEST_HOSTNAME}" >> /etc/hosts

  wait_pebble
}

acme_config() {
  mkdir -p /etc/letsencrypt
  echo "server = ${ACME_SERVER}" > /etc/letsencrypt/cli.ini
}

wait_pebble() {
  for _ in $(seq 1 30); do
    timeout 2 bash -c '</dev/tcp/127.0.0.1/14000' 2>/dev/null && return 0
    sleep 1
  done
  die "Pebble does not answer on ${ACME_SERVER}"
}

pebble_stop() { systemctl stop pebble.service; }
pebble_start() { systemctl start pebble.service; wait_pebble; }

versions() {
  printf 'certbot=%s\n' "$(certbot --version 2>&1 | awk '{print $2}')"
  printf 'openssl=%s\n' "$(nginx -V 2>&1 | sed -nE 's/.*(running|built) with OpenSSL ([0-9.]+[a-z]?).*/\2/p' | tail -n1)"
  printf 'nginx=%s\n' "$(nginx -v 2>&1 | sed -nE 's#.*nginx/([0-9.]+).*#\1#p')"
}

# key type and SHA-256 fingerprint of a certificate read from stdin
describe_cert() {
  local text key
  text="$(openssl x509 -noout -text -fingerprint -sha256 2>/dev/null || true)"
  if [[ -z "$text" ]]; then echo "none none"; return; fi
  key="$(sed -nE 's/.*ASN1 OID: ([a-z0-9]+).*/\1/p' <<<"$text" | head -n1)"
  [[ -z "$key" ]] && grep -q rsaEncryption <<<"$text" && key=rsa
  echo "${key:-unknown} $(sed -nE 's/.*Fingerprint=(.*)/\1/p' <<<"$text" | tr -d ':')"
}

# "file <key> <fp>" for the live certificate, then "<port> <key> <fp>" per served port
cert_info() {
  local port live="/etc/letsencrypt/live/${TEST_HOSTNAME}/cert.pem"
  if [[ -f "$live" ]]; then echo "file $(describe_cert < "$live")"; else echo "file none none"; fi
  for port in "$@"; do
    echo "${port} $(timeout 10 openssl s_client -connect "127.0.0.1:${port}" -servername "$TEST_HOSTNAME" \
      </dev/null 2>/dev/null | describe_cert)"
  done
}

# Replace the certificate with an RSA one from the distro certbot, as the old role and
# script left it, and load it. A reload returns before the old nginx workers exit, so
# wait until every given port serves the new certificate.
make_rsa() {
  local port file served
  certbot certonly --nginx --non-interactive --agree-tos -m "$TEST_EMAIL" \
    --cert-name "$TEST_HOSTNAME" --key-type rsa --force-renewal -d "$TEST_HOSTNAME"
  systemctl reload nginx
  file="$(describe_cert < "/etc/letsencrypt/live/${TEST_HOSTNAME}/cert.pem")"
  for _ in $(seq 1 50); do
    served=0
    for port in "$@"; do
      [[ "$(timeout 10 openssl s_client -connect "127.0.0.1:${port}" -servername "$TEST_HOSTNAME" \
        </dev/null 2>/dev/null | describe_cert)" == "$file" ]] && served=$((served + 1))
    done
    [[ "$served" == "$#" ]] && return 0
    sleep 0.2
  done
  die "nginx does not serve the RSA certificate after the reload"
}

# the renewal the distro timer runs, forced
renew() {
  certbot -q renew --force-renewal --no-random-sleep-on-renew
}

# keep_key on|off. On: a certbot that keeps an RSA key. A wrapper in /usr/local/sbin, which
# comes before /usr/bin in sudo's PATH, runs the real certbot with --key-type rsa in place
# of the key options it gets. Test fault only, for the re-issue marker checks.
keep_key() {
  local wrapper=/usr/local/sbin/certbot
  if [[ "$1" == on ]]; then
    cat > "$wrapper" <<'EOF'
#!/usr/bin/env bash
args=()
skip=0
for arg in "$@"; do
  if [[ "$skip" == 1 ]]; then skip=0; continue; fi
  case "$arg" in
    --key-type|--elliptic-curve) skip=1 ;;
    *) args+=("$arg") ;;
  esac
done
exec /usr/bin/certbot "${args[@]}" --key-type rsa
EOF
    chmod 0755 "$wrapper"
  else
    rm -f "$wrapper"
  fi
}

MARKER="/var/lib/nym-node/p384-reissue-${TEST_HOSTNAME}"
marker_exists() { [[ -e "$MARKER" ]]; }
marker_remove() { rm -f "$MARKER"; }

# probe TLS on the given ports every 0.2 s until poll_stop
poll_start() {
  : > "$POLL_LOG"
  systemctl stop nymtls-poll.service 2>/dev/null || true
  systemctl reset-failed nymtls-poll.service 2>/dev/null || true
  systemd-run --unit=nymtls-poll --quiet bash "$(readlink -f "$0")" poll_loop "$@"
}

poll_loop() {
  local port started
  while true; do
    for port in "$@"; do
      # the time a probe starts, so that a failure is never dated before its cause
      started="$(date +%s.%N)"
      if timeout 5 openssl s_client -connect "127.0.0.1:${port}" -servername "$TEST_HOSTNAME" \
        </dev/null >/dev/null 2>&1; then
        echo "${started} ${port} up" >> "$POLL_LOG"
      else
        echo "${started} ${port} down" >> "$POLL_LOG"
      fi
    done
    sleep 0.2
  done
}

# Prints "probes=N down=M down_during_certbot=K", then the failed probes, if any. The
# certbot window runs from the first to the last timestamp (in milliseconds) of the newest
# certbot log, which holds the last certbot run only. A planned nginx restart outside that
# window counts in "down" only.
poll_stop() {
  local log=/var/log/letsencrypt/letsencrypt.log first last start end during
  systemctl stop nymtls-poll.service
  first="$(grep -oE '^[0-9]{4}-[0-9]{2}-[0-9]{2} [0-9:]{8},[0-9]{3}' "$log" | head -n1 | tr , .)"
  last="$(grep -oE '^[0-9]{4}-[0-9]{2}-[0-9]{2} [0-9:]{8},[0-9]{3}' "$log" | tail -n1 | tr , .)"
  start="$(date -d "$first" +%s.%N)"
  end="$(date -d "$last" +%s.%N)"
  during="$(awk -v s="$start" -v e="$end" '$3 == "down" && $1 >= s && $1 <= e' "$POLL_LOG" | wc -l)"
  echo "probes=$(wc -l < "$POLL_LOG") down=$(grep -c ' down$' "$POLL_LOG" || true) down_during_certbot=${during// /}"
  echo "certbot window: ${first} to ${last}"
  grep ' down$' "$POLL_LOG" || true
}

# back to a host with nginx installed and no Nym configuration or certificate
reset() {
  rm -rf /etc/letsencrypt /var/lib/letsencrypt /var/log/letsencrypt /var/lib/nym-node
  rm -f /etc/nginx/sites-enabled/* "/etc/nginx/sites-available/${TEST_HOSTNAME}" \
    "/etc/nginx/sites-available/${TEST_HOSTNAME}-ssl" /etc/nginx/sites-available/nym-wss-config \
    /etc/nginx/snippets/nym-ssl-options.conf
  rm -rf "/var/www/${TEST_HOSTNAME}"
  systemctl restart nginx
  # a new Pebble instance has no accounts, so certbot registers a new one
  systemctl restart pebble.service
  wait_pebble
  acme_config
}

# run setup-nginx-proxy-wss.sh the way the docs tell operators to
run_script() {
  local script="$1"
  shift
  cd /root
  env "$@" HOSTNAME="$TEST_HOSTNAME" EMAIL="$TEST_EMAIL" bash "$script"
}

# the HTTPS vhost and the port 80 redirect as the role and the script wrote them before the
# move to 8443
make_443_site() {
  sed -i -E 's/listen (\[::\]:)?8443 ssl;/listen \1443 ssl;/' "/etc/nginx/sites-available/${TEST_HOSTNAME}-ssl"
  sed -i -E 's#return 301 https://\$host:8443\$request_uri;#return 301 https://$host$request_uri;#' \
    "/etc/nginx/sites-available/${TEST_HOSTNAME}"
  nginx -t -q
  systemctl restart nginx
}

# the TCP ports nginx listens on, as " 80 443 9001 "
nginx_ports() {
  echo " $(ss -ltnpH | awk '/"nginx"/ { n = split($4, a, ":"); print a[n] }' | sort -un | tr '\n' ' ')"
}

redirect_location() {
  curl -sI -H "Host: ${TEST_HOSTNAME}" http://127.0.0.1/ | tr -d '\r' | sed -nE 's/^[Ll]ocation: //p'
}

# yes or no for an allow rule for PORT/tcp; no-ufw when ufw is not installed
ufw_allows() {
  command -v ufw >/dev/null || { echo no-ufw; return; }
  if ufw show added | grep -q "allow ${1}/tcp\$"; then echo yes; else echo no; fi
}

has_pq_snippet() { grep -q '^ssl_ecdh_curve ' /etc/nginx/snippets/nym-ssl-options.conf; }

nginx_active() { systemctl is-active nginx; }

command="${1:?usage: guest.sh COMMAND [ARGS]}"
shift
"$command" "$@"
