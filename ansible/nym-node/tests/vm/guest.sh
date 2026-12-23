#!/usr/bin/env bash
# Helpers for run.sh and run-phase2.sh. They run inside a test VM as root: guest.sh COMMAND [ARGS]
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

# Pebble on this VM, with its own CA for the ACME endpoint, validating http-01 on port 80.
# lego (phase 2) asks for the shortlived profile. Pebble gives an order without a profile,
# as from certbot, a random one, so both profiles last longer than the 30 days before
# expiry at which certbot renews; the short profile is 40 days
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
    "profiles": {
      "default": { "description": "90 days, for certbot", "validityPeriod": 7776000 },
      "shortlived": { "description": "40 days, for lego", "validityPeriod": 3456000 }
    }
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

# run setup-nginx-proxy-wss.sh the way the docs tell operators to, with the VM's address and
# Pebble for the IP address certificate; arguments NAME=VALUE override them
run_script() {
  local script="$1"
  shift
  cd /root
  env PUBLIC_IP=10.0.2.15 LEGO_SERVER="$ACME_SERVER" "$@" HOSTNAME="$TEST_HOSTNAME" EMAIL="$TEST_EMAIL" bash "$script"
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

# Phase 2: the IP address certificate from lego, the nym-node stub and the lego lock

LEGO_CERT=/var/lib/lego/certificates/nym-ip.crt
LEGO_KEY=/var/lib/lego/certificates/nym-ip.key
LEGO_LOCK=/run/lock/lego.lock
STUB=/root/nym-binaries/nym-node
STUB_CONFIG=/root/.nym/nym-nodes/default-nym-node/config/config.toml
LOCK_TIMES=/run/nymtls-lock

# the address in the fec0::/64 prefix of QEMU user networking (site scope, so not "global")
ipv6_address() {
  local address
  for _ in $(seq 1 30); do
    address="$(ip -6 -o addr show | awk '{ sub(/\/.*/, "", $4); print $4 }' | grep -m1 '^fec0:' || true)"
    [[ -n "$address" ]] && { echo "$address"; return 0; }
    sleep 1
  done
  die "no fec0::/64 address"
}

# stub_install STUB_FILE IPS [ID]: the nym-node stand-in at the path the role and the script
# use, a config that announces IPS (comma separated) and no WSS port, and a nym-node unit
# that serves the node API on port 8080. With ID, the node has that id and the unit runs
# with --id ID, next to an old default-nym-node folder that no service uses
stub_install() {
  local id="${3:-}"
  install -D -m 0755 "$1" "$STUB"
  systemctl stop nym-node.service 2>/dev/null || true
  rm -rf /root/.nym /var/log/nym-stub
  if [[ -n "$id" ]]; then
    "$STUB" run --mode entry-gateway -w --init-only --public-ips 192.0.2.99
    "$STUB" run --id "$id" --mode entry-gateway -w --init-only --public-ips "$2" --hostname "$TEST_HOSTNAME"
  else
    "$STUB" run --mode entry-gateway -w --init-only --public-ips "$2" --hostname "$TEST_HOSTNAME"
  fi
  rm -f /var/log/nym-stub/calls.log
  cat > /etc/systemd/system/nym-node.service <<EOF
[Unit]
Description=nym-node test stub

[Service]
ExecStart=${STUB} run${id:+ --id $id}
Restart=no

[Install]
WantedBy=multi-user.target
EOF
  systemctl daemon-reload
  systemctl enable nym-node.service >/dev/null 2>&1
  systemctl restart nym-node.service
  for _ in $(seq 1 30); do
    curl -fsS -o /dev/null http://127.0.0.1:8080/api/v1/host-information && return 0
    sleep 1
  done
  die "the nym-node stub does not answer on port 8080"
}

# stub_state [ID]: "config_ips=A,B config_wss=N api_ips=A,B api_wss=N starts=N calls=N",
# with the config of node ID, or of default-nym-node
stub_state() {
  local config="$STUB_CONFIG"
  [[ -n "${1:-}" ]] && config="/root/.nym/nym-nodes/$1/config/config.toml"
  python3 -I - "$config" <<'EOF'
import json, re, sys, urllib.request
from pathlib import Path
text = Path(sys.argv[1]).read_text()
ips = re.findall(r"'([^']+)'", re.search(r"public_ips\s*=\s*\[([^\]]*)\]", text).group(1))
wss = re.search(r"announce_wss_port\s*=\s*(\d+)", text).group(1)
def get(path):
    try:
        return json.load(urllib.request.urlopen("http://127.0.0.1:8080" + path, timeout=5))
    except Exception:
        return None
host = get("/api/v1/host-information")
websockets = get("/api/v1/gateway/client-interfaces/mixnet-websockets")
def lines(name):
    path = Path("/var/log/nym-stub") / name
    return len(path.read_text().splitlines()) if path.exists() else 0
api_ips = ",".join(host["data"]["ip_address"]) if host else "down"
api_wss = websockets["wss_port"] if websockets else "down"
print(f"config_ips={','.join(ips)} config_wss={wss} api_ips={api_ips} api_wss={api_wss} starts={lines('starts.log')} calls={lines('calls.log')}")
EOF
}

# stub_config_sum ID: the SHA-256 of the config of node ID
stub_config_sum() {
  sha256sum "/root/.nym/nym-nodes/$1/config/config.toml" | cut -d" " -f1
}

# the arguments of each --init-only stub call after the first SKIP calls of any kind
stub_calls() {
  tail -n +"$(( ${1:-0} + 1 ))" /var/log/nym-stub/calls.log 2>/dev/null | cut -d" " -f2- | grep -e --init-only || true
}

# host:port, with brackets for IPv6
endpoint() {
  if [[ "$1" == *:* ]]; then echo "[$1]:$2"; else echo "$1:$2"; fi
}

# lifetime of the IP address certificate in whole days, which names the Pebble profile
cert_days() {
  local start end
  start="$(date -d "$(openssl x509 -in "$LEGO_CERT" -noout -startdate | cut -d= -f2)" +%s)"
  end="$(date -d "$(openssl x509 -in "$LEGO_CERT" -noout -enddate | cut -d= -f2)" +%s)"
  echo $(( (end - start + 43200) / 86400 ))
}

# "file <key> <fp> <sans> <days>", then "<address>:<port> <key> <fp>" for each address on 8443 and
# 9001, from a client that sends no SNI
ip_cert_info() {
  local address port sans
  if [[ -s "$LEGO_CERT" ]]; then
    # OpenSSL prints an IPv6 address uncompressed; compare in canonical form
    sans="$(openssl x509 -in "$LEGO_CERT" -noout -ext subjectAltName 2>/dev/null | sed -n '2s/ //gp' \
      | python3 -I -c 'import ipaddress, sys; print(",".join(sorted(str(ipaddress.ip_address(s.split(":", 1)[1])) for s in sys.stdin.read().strip().split(",") if s.startswith("IPAddress:"))))')"
    echo "file $(describe_cert < "$LEGO_CERT") ${sans:-none} $(cert_days)"
  else
    echo "file none none none 0"
  fi
  for address in "$@"; do
    for port in 8443 9001; do
      echo "${address}:${port} $(timeout 10 openssl s_client -connect "$(endpoint "$address" "$port")" -noservername \
        </dev/null 2>/dev/null | describe_cert)"
    done
  done
}

# certificates Pebble issued since it started, the hostname certificate included
pebble_issued() {
  local since
  since="$(date -d "$(systemctl show -p ActiveEnterTimestamp --value pebble.service)" +%s)"
  journalctl -u pebble.service --since "@$since" -o cat --no-pager | grep -c 'Issued certificate serial' || true
}

# the root of Pebble's issuing chain, for phase2.sh; Pebble makes a new one at each start
pebble_root() {
  curl -fsS https://localhost:15000/roots/0
}

# lock_hold SECONDS: hold the lego lock in the background, as another lego run would
lock_hold() {
  rm -f "$LOCK_TIMES".*
  systemctl stop nymtls-lock.service 2>/dev/null || true
  systemctl reset-failed nymtls-lock.service 2>/dev/null || true
  systemd-run --unit=nymtls-lock --quiet flock "$LEGO_LOCK" \
    bash -c "date +%s.%N > $LOCK_TIMES.start; sleep $1; date +%s.%N > $LOCK_TIMES.end"
  for _ in $(seq 1 50); do
    [[ -s "$LOCK_TIMES.start" ]] && return 0
    sleep 0.1
  done
  die "the lock holder did not start"
}

# when the lock holder released the lock, in epoch seconds; empty while it holds it
lock_released() { cat "$LOCK_TIMES.end" 2>/dev/null || true; }

cert_mtime() { date -r "$LEGO_CERT" +%s.%N 2>/dev/null || echo 0; }

# the renewal unit and timer, one "key=value" line each
renew_units() {
  echo "exec=$(systemctl cat lego-renew.service 2>/dev/null | sed -n 's/^ExecStart=//p')"
  echo "post=$(systemctl cat lego-renew.service 2>/dev/null | sed -n 's/^ExecStartPost=//p')"
  echo "timer=$(systemctl is-enabled lego-renew.timer 2>/dev/null || true)/$(systemctl is-active lego-renew.timer 2>/dev/null || true)"
}

# renew_force on|off: lego reads LEGO_RENEW_FORCE, so the unit renews a certificate that is
# not due. Test only
renew_force() {
  local dropin=/etc/systemd/system/lego-renew.service.d/nymtls-force.conf
  if [[ "$1" == on ]]; then
    mkdir -p "$(dirname "$dropin")"
    printf '[Service]\nEnvironment=LEGO_RENEW_FORCE=true\n' > "$dropin"
  else
    rm -f "$dropin"
  fi
  systemctl daemon-reload
}

# Starts lego-renew.service once and waits for it. Prints
# "rc=N result=R seconds=S lego_lines=N nginx_reloads=N", where lego_lines counts the lines
# that lego wrote in this run; the lines themselves go to stderr
renew_unit() {
  local since started rc=0 invocation lines reloads
  since="$(date +%s)"
  started="$(date +%s.%N)"
  systemctl start lego-renew.service || rc=$?
  invocation="$(systemctl show -p InvocationID --value lego-renew.service)"
  lines="$(journalctl _SYSTEMD_INVOCATION_ID="$invocation" -o cat --no-pager 2>/dev/null | grep -vc '^$' || true)"
  reloads="$(journalctl -u nginx.service --since "@$since" -o cat --no-pager | grep -c '^Reloaded' || true)"
  echo "rc=$rc result=$(systemctl show -p Result --value lego-renew.service) seconds=$(awk -v s="$started" -v e="$(date +%s.%N)" 'BEGIN { printf "%.1f", e - s }') lego_lines=$lines nginx_reloads=$reloads"
  journalctl _SYSTEMD_INVOCATION_ID="$invocation" -o cat --no-pager >&2 || true
}

# the Location of the port 80 answer to a request for http://ADDRESS/
ip_redirect() {
  curl -g -sI "http://$(endpoint "$1" 80)/" | tr -d '\r' | sed -nE 's/^[Ll]ocation: //p'
}

# break_cert on ADDRESS | off: on serves a self-signed P-384 certificate for ADDRESS in
# place of the lego one; off puts the lego one back
break_cert() {
  if [[ "$1" == on ]]; then
    cp -p "$LEGO_CERT" "$LEGO_CERT.nymtls"
    cp -p "$LEGO_KEY" "$LEGO_KEY.nymtls"
    openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-384 -nodes -days 2 \
      -subj "/CN=wrong" -addext "subjectAltName=IP:$2" -keyout "$LEGO_KEY" -out "$LEGO_CERT" 2>/dev/null
  else
    mv "$LEGO_CERT.nymtls" "$LEGO_CERT"
    mv "$LEGO_KEY.nymtls" "$LEGO_KEY"
  fi
  systemctl reload nginx
  sleep 2
}

remove_ip_cert() { rm -f /var/lib/lego/certificates/nym-ip.*; }

# back to a host with nginx and no Nym nginx configuration, certificate or lego state.
# reset restarts Pebble, which then has no accounts, so lego registers a new one
reset_phase2() {
  systemctl disable --now lego-renew.timer >/dev/null 2>&1 || true
  rm -rf /etc/systemd/system/lego-renew.* /var/lib/lego /var/www/nym-ip
  rm -f /etc/nginx/sites-available/nym-ip*
  systemctl daemon-reload
  reset
}

command="${1:?usage: guest.sh COMMAND [ARGS]}"
shift
"$command" "$@"
