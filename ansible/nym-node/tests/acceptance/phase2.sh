#!/usr/bin/env bash
# Acceptance checks for the IP address certificate on a gateway.
#
# Usage: phase2.sh IPV4 [IPV6] HTTPS_PORT
#   IPV4, IPV6  public addresses of the gateway; each must be covered by the certificate
#   HTTPS_PORT  nginx HTTPS port, 443 or 8443; port 9001 is always checked as well
#
# Optional environment:
#   GATEWAY_HOSTNAME  the gateway's hostname: also check that nginx serves the hostname
#                     certificate to a client that sends it as SNI
#   CA_FILE           trust anchor for a test CA, passed to openssl as -CAfile
#
# Without SNI, as from a rustls client that connects to an IP address, nginx must serve
# the IP address certificate. Exits non-zero on the first failed check.
set -euo pipefail

case $# in
  2) addresses=("$1"); https_port="$2" ;;
  3) addresses=("$1" "$2"); https_port="$3" ;;
  *) echo "usage: $0 IPV4 [IPV6] HTTPS_PORT" >&2; exit 2 ;;
esac

ca_args=()
if [[ -n "${CA_FILE:-}" ]]; then
  ca_args=(-CAfile "$CA_FILE")
fi

# host:port for openssl and URLs, with brackets for IPv6
endpoint() {
  local address="$1" port="$2"
  if [[ "$address" == *:* ]]; then
    echo "[${address}]:${port}"
  else
    echo "${address}:${port}"
  fi
}

# s_client output for one connection; extra arguments go to s_client
connect() {
  local address="$1" port="$2"
  shift 2
  openssl s_client -connect "$(endpoint "$address" "$port")" "${ca_args[@]}" "$@" </dev/null 2>&1 || true
}

check() {
  local description="$1" output="$2" needle="$3"
  if grep -qF -- "$needle" <<<"$output"; then
    echo "PASS ${description}"
  else
    echo "FAIL ${description}: expected '${needle}'" >&2
    exit 1
  fi
}

for address in "${addresses[@]}"; do
  for port in "$https_port" 9001; do
    check "${address} ${port} certificate verifies for the address without SNI" \
      "$(connect "$address" "$port" -noservername -verify_return_error -verify_ip "$address")" \
      "Verify return code: 0 (ok)"

    check "${address} ${port} P-384 certificate" \
      "$(connect "$address" "$port" -noservername | openssl x509 -noout -text 2>&1 || true)" \
      "NIST CURVE: P-384"

    if [[ -n "${GATEWAY_HOSTNAME:-}" ]]; then
      check "${address} ${port} hostname certificate with SNI" \
        "$(connect "$address" "$port" -servername "$GATEWAY_HOSTNAME" -verify_return_error -verify_hostname "$GATEWAY_HOSTNAME")" \
        "Verify return code: 0 (ok)"
    fi
  done

  # nginx, not nym-node, answers the http-01 path, also where port 80 proxies to nym-node
  challenge="$(curl -g -s -o /dev/null -D - "http://$(endpoint "$address" 80)/.well-known/acme-challenge/missing" || true)"
  check "${address} 80 missing challenge file is a 404" "$(head -n1 <<<"$challenge")" " 404"
  check "${address} 80 challenge path served by nginx" "$challenge" "Server: nginx"

  websockets="$(curl -fsS "http://$(endpoint "$address" 8080)/api/v1/gateway/client-interfaces/mixnet-websockets" || true)"
  check "${address} announces wss_port 9001" \
    "$(python3 -c 'import json,sys; print(json.loads(sys.argv[1]).get("wss_port"))' "$websockets" 2>&1 || true)" \
    "9001"
  check "${address} announced in wss_covered_ips" \
    "$(python3 -c 'import ipaddress,json,sys; print(any(ipaddress.ip_address(a) == ipaddress.ip_address(sys.argv[2]) for a in json.loads(sys.argv[1]).get("wss_covered_ips", [])))' "$websockets" "$address" 2>&1 || true)" \
    "True"
  check "${address} announces https_port ${https_port}" \
    "$(python3 -c 'import json,sys; print(json.loads(sys.argv[1]).get("https_port"))' "$websockets" 2>&1 || true)" \
    "$https_port"
done

echo "all checks passed for ${addresses[*]}"
