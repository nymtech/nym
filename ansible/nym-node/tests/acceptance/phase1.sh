#!/usr/bin/env bash
# Phase 1 acceptance checks for gateway TLS, run from a machine with OpenSSL 3.5 or later.
#
# Usage: phase1.sh HOST HTTPS_PORT EXPECT
#   HOST        gateway hostname (also used as SNI)
#   HTTPS_PORT  nginx HTTPS port, 8443 (443 on a node that has not moved yet); port 9001
#               is always checked as well
#   EXPECT      pq: the gateway runs OpenSSL 3.5 or later and must prefer ML-KEM
#               classical: the gateway runs an older OpenSSL and must not negotiate ML-KEM
#
# s_client prints "Negotiated TLS1.3 group: <name>" for an ML-KEM group and
# "Peer Temp Key: X25519, 253 bits" for X25519, so the checks look for those lines.
#
# Exits non-zero on the first failed check.
set -euo pipefail

if [[ $# -ne 3 ]]; then
  echo "usage: $0 HOST HTTPS_PORT pq|classical" >&2
  exit 2
fi

host="$1"
https_port="$2"
expect="$3"

case "$expect" in
  pq|classical) ;;
  *) echo "EXPECT must be pq or classical, got: $expect" >&2; exit 2 ;;
esac

local_version="$(openssl version | awk '{print $2}')"
if ! printf '%s\n%s\n' "3.5.0" "$local_version" | sort -V -C; then
  echo "local OpenSSL is $local_version; these checks need 3.5 or later" >&2
  exit 2
fi

# s_client output for one connection; extra arguments go to s_client
connect() {
  local port="$1"
  shift
  openssl s_client -connect "${host}:${port}" -servername "$host" "$@" </dev/null 2>&1 || true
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

for port in "$https_port" 9001; do
  if [[ "$expect" == pq ]]; then
    for group in X25519MLKEM768 SecP384r1MLKEM1024 MLKEM1024; do
      check "${port} group ${group}" \
        "$(connect "$port" -tls1_3 -groups "$group")" \
        "Negotiated TLS1.3 group: ${group}"
    done
    # X25519 key share first: the server must ask for ML-KEM with a HelloRetryRequest
    check "${port} X25519 share, ML-KEM listed" \
      "$(connect "$port" -tls1_3 -groups X25519:X25519MLKEM768)" \
      "Negotiated TLS1.3 group: X25519MLKEM768"
    # a client without ML-KEM, such as a ring-based Nym client
    check "${port} classical client" \
      "$(connect "$port" -tls1_3 -groups X25519:secp256r1:secp384r1)" \
      "Peer Temp Key: X25519"
  else
    check "${port} no ML-KEM" \
      "$(connect "$port" -tls1_3 -groups X25519MLKEM768:X25519)" \
      "Peer Temp Key: X25519"
  fi

  check "${port} TLS 1.2" \
    "$(connect "$port" -tls1_2)" \
    "Protocol  : TLSv1.2"

  check "${port} P-384 certificate" \
    "$(connect "$port" | openssl x509 -noout -text 2>&1 || true)" \
    "NIST CURVE: P-384"
done

echo "all checks passed for ${host} (${expect})"
