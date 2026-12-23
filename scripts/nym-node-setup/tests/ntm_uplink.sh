#!/usr/bin/env bash
# Checks two parts of network-tunnel-manager.sh against stand-ins for ip and iptables:
# - detect_uplink_interface: the uplink for each kind of default route, IPv4 and IPv6
# - remove_rules_on_bogus_uplink: removes exactly the rules that older versions wrote for a
#   name that is not an interface, and keeps every other rule
# The functions are taken from the script as they are. Runs without root.
# Run from anywhere: scripts/nym-node-setup/tests/ntm_uplink.sh
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ntm="${here}/../network-tunnel-manager.sh"

fn() { awk -v name="$1" '$0 ~ "^" name "\\(\\) \\{" {on=1} on {print} on && /^\}/ {exit}' "${ntm}"; }
for name in dev_after_dev_word dev_words default_route_devs detect_uplink_interface \
  is_bogus_uplink_name is_legacy_uplink_rule remove_rules_on_bogus_uplink; do
  code="$(fn "${name}")"
  [[ -n "${code}" ]] || { echo "FAIL  ${name} not found in network-tunnel-manager.sh"; exit 1; }
  eval "${code}"
done
eval "$(grep -E '^(NYM_CHAIN|TUNNEL_INTERFACE|WG_INTERFACE)=' "${ntm}")"
warn() { :; }

failures=0
fail() { printf 'FAIL  %s\n' "$*"; failures=$((failures + 1)); }
pass() { printf 'ok    %s\n' "$*"; }

INTERFACES=" eth0 eth1 tun0 nymwg nymtun0 "
SHOW="" GET="" NEXTHOPS=""
# ip -4|-6 route show default [table all], ip -4|-6 route get ADDRESS, ip nexthop show id N,
# ip link show dev NAME
ip() {
  case "$*" in
    "-4 route show default"* | "-6 route show default"*) printf '%s\n' "${SHOW}" ;;
    "-4 route get "* | "-6 route get "*) printf '%s\n' "${GET}" ;;
    "nexthop show id "*) grep "^id $4 " <<<"${NEXTHOPS}" || true ;;
    "link show dev "*) [[ "${INTERFACES}" == *" $4 "* ]] ;;
    *) return 1 ;;
  esac
}

# uplink FAMILY NAME EXPECTED SHOW GET [NEXTHOPS]
uplink() {
  local family="$1" name="$2" expected="$3" got
  SHOW="$4" GET="$5" NEXTHOPS="${6:-}"
  got="$(detect_uplink_interface "${family}")"
  if [[ "${got}" == "${expected}" ]]; then pass "IPv${family}: ${name}"; else fail "IPv${family}: ${name}: got '${got}', expected '${expected}'"; fi
}

uplink 4 "plain default" eth0 "default via 192.0.2.1 dev eth0 proto static" "8.8.8.8 via 192.0.2.1 dev eth0 src 192.0.2.10 uid 0"
uplink 4 "a route for the probe address via tun0" eth0 "default via 192.0.2.1 dev eth0" "8.8.8.8 dev tun0 src 10.9.0.1 uid 0"
uplink 4 "nexthop object, compat 0" eth0 "default nhid 12" "8.8.8.8 via 192.0.2.1 dev eth0 src 192.0.2.10 uid 0" "id 12 via 192.0.2.1 dev eth0 scope link"
uplink 4 "nexthop object eth0 (metric 100), default eth1 (metric 200)" eth0 $'default nhid 10 metric 100\ndefault via 198.51.100.1 dev eth1 metric 200' "8.8.8.8 via 192.0.2.1 dev eth0 src 192.0.2.10 uid 0" "id 10 via 192.0.2.1 dev eth0 scope link"
uplink 4 "nexthop group, kernel picks eth1" eth1 "default nhid 20" "8.8.8.8 via 198.51.100.1 dev eth1 src 198.51.100.10 uid 0" $'id 10 via 192.0.2.1 dev eth0 scope link\nid 11 via 198.51.100.1 dev eth1 scope link\nid 20 group 10,2/11'
uplink 4 "nexthop object and a probe route via tun0" eth0 "default nhid 12" "8.8.8.8 dev tun0 src 10.9.0.1 uid 0" "id 12 via 192.0.2.1 dev eth0 scope link"
uplink 4 "multipath, kernel picks eth1" eth1 $'default proto static\n\tnexthop via 192.0.2.1 dev eth0 weight 1\n\tnexthop via 198.51.100.1 dev eth1 weight 1' "8.8.8.8 via 198.51.100.1 dev eth1 src 198.51.100.10 uid 0"
uplink 4 "default dev eth1 metric 1024" eth1 "default dev eth1 metric 1024" "8.8.8.8 dev eth1 src 198.51.100.10 uid 0"
uplink 4 "only a probe route, no default" eth0 "" "8.8.8.8 via 192.0.2.1 dev eth0 src 192.0.2.10 uid 0"
uplink 4 "no route" "" "" ""
uplink 6 "multipath, kernel picks eth1" eth1 $'default proto static metric 1024 pref medium\n\tnexthop via fe80::1 dev eth0 weight 1\n\tnexthop via fe80::2 dev eth1 weight 1' "2001:4860:4860::8888 from :: via fe80::2 dev eth1 proto static src 2001:db8::10 metric 1024 pref medium"
uplink 6 "nexthop object, compat 0" eth0 "default nhid 16 proto static metric 1024 pref medium" "2001:4860:4860::8888 from :: via fe80::1 dev eth0 proto static metric 1024 pref medium" "id 16 via fe80::1 dev eth0 scope link proto static"
uplink 6 "a route for the probe address via tun0" eth0 "default via fe80::1 dev eth0 proto ra metric 100 pref medium" "2001:4860:4860::8888 from :: dev tun0 proto kernel metric 256 pref medium"
uplink 6 "no IPv6 route" "" "" ""

# rule cleanup: iptables/ip6tables -t TABLE -S CHAIN lists RULES_<table>, -D records the rule
RULES_nat="" RULES_filter="" DELETED=""
fake_iptables() {
  local table="$2"
  if [[ "$3" == "-S" ]]; then
    if [[ "${table}" == nat ]]; then printf '%s\n' "${RULES_nat}"; else printf '%s\n' "${RULES_filter}"; fi
  elif [[ "$3" == "-D" ]]; then
    shift 3
    DELETED+="-A $*"$'\n'
  fi
}
iptables() { fake_iptables "$@"; }
ip6tables() { :; }

RULES_nat="-A POSTROUTING -o eth0 -j MASQUERADE
-A POSTROUTING -o 1024 -j MASQUERADE
-A POSTROUTING -o 192.0.2.1 -j MASQUERADE
-A POSTROUTING -o nexthop -j MASQUERADE
-A POSTROUTING -o bird -j MASQUERADE
-A POSTROUTING -o eth+ -j MASQUERADE
-A POSTROUTING -s 10.0.0.0/8 -o 1024 -j MASQUERADE"
RULES_filter="-A FORWARD -i nymwg -o 1024 -j ACCEPT
-A FORWARD -i nymtun0 -o static -j ACCEPT
-A FORWARD -i nymwg -o 1024 -j NYM-EXIT
-A FORWARD -i 1024 -o nymwg -m state --state RELATED,ESTABLISHED -j ACCEPT
-A FORWARD -i nymwg -o eth0 -j ACCEPT
-A FORWARD -s 10.20.0.0/16 ! -o static -j DROP
-A FORWARD -i nymwg -o 1024 -p tcp --dport 25 -j DROP"
expected="-A POSTROUTING -o 1024 -j MASQUERADE
-A POSTROUTING -o 192.0.2.1 -j MASQUERADE
-A POSTROUTING -o nexthop -j MASQUERADE
-A POSTROUTING -o bird -j MASQUERADE
-A FORWARD -i nymwg -o 1024 -j ACCEPT
-A FORWARD -i nymtun0 -o static -j ACCEPT
-A FORWARD -i nymwg -o 1024 -j NYM-EXIT
-A FORWARD -i 1024 -o nymwg -m state --state RELATED,ESTABLISHED -j ACCEPT"
remove_rules_on_bogus_uplink
got="$(sort <<<"${DELETED%$'\n'}")"
want="$(sort <<<"${expected}")"
if [[ "${got}" == "${want}" ]]; then
  pass "cleanup removes the 8 rules older versions wrote and keeps the 6 others"
else
  fail "cleanup removed:"$'\n'"${DELETED}"
fi

if [[ ${failures} -gt 0 ]]; then
  echo "${failures} check(s) failed" >&2
  exit 1
fi
echo "all checks passed"
