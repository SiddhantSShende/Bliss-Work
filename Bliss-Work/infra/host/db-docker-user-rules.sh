#!/usr/bin/env bash
# PROPOSED replacement for infra/host/db-allowlist.sh — NOT applied on any host. Gates the host-published Postgres port in the
# DOCKER-USER chain, with three differences from the old script (each proven in infra/host/tests/db-firewall-netns-test.sh):
#   1. It matches the DNATed flow by its ORIGINAL destination port (conntrack), not by ingress interface, so a container on ANY
#      other Docker bridge (or a VPN/other NIC) cannot reach the database through the published port either.
#   2. It judges only client->server packets (--ctdir ORIGINAL); replies of an allowed connection are never dropped.
#   3. Its rules live in their own chain (BW-DB-5432), jumped to from DOCKER-USER, so `remove` is exact and can never disturb other
#      DOCKER-USER content (e.g. the NATS allowlist). It does not depend on ufw (ufw is inactive on the production host).
# Container -> container traffic over the taskboard network (`postgres:5432`) is NOT a DNATed flow and is untouched.
#
#   sudo infra/host/db-docker-user-rules.sh status
#   sudo infra/host/db-docker-user-rules.sh apply [--allow 203.0.113.7/32 ...]     # no --allow = block everyone (SSH tunnel only)
#   sudo infra/host/db-docker-user-rules.sh remove                                 # exact rollback
#   --ipv6   also gate the IPv6 path (ip6tables DOCKER-USER, if present). The shipped compose publishes IPv4 only ("0.0.0.0:5432"),
#            so this is defence in depth against a future dual-stack publish. IPv6 CIDRs in --allow are applied to ip6tables only.
#   --dry-run prints the iptables commands and changes nothing.
# Persistence across reboot is a separate unit (infra/systemd/blisswork-db-firewall.service) that runs `apply` after docker.service.
# Env: DB_PORT (5432), IPTABLES (iptables), IP6TABLES (ip6tables); the lab test sets them to `ip netns exec <ns> ip{,6}tables`.
set -Eeuo pipefail
PORT="${DB_PORT:-5432}"; CHAIN="BW-DB-${PORT}"; IPT=(${IPTABLES:-iptables})
cmd="${1:-status}"; shift || true
allow=(); allow6=(); dry=0; v6=0; is6=0
while (( $# )); do case "$1" in
  --allow) c="${2:?--allow needs a CIDR}"; if [[ "$c" == *:* ]]; then allow6+=("$c"); else allow+=("$c"); fi; shift ;;
  --ipv6) v6=1 ;;
  --_family6) is6=1 ;;   # internal: the second pass of --ipv6, run against ip6tables
  --dry-run) dry=1 ;;
  *) echo "unknown option: $1" >&2; exit 64 ;;
esac; shift; done
if (( is6 )); then allow=("${allow6[@]:-}"); fi   # this pass is IPv6: only the IPv6 CIDRs apply to it
(( v6 )) || (( is6 )) || [ ${#allow6[@]} -eq 0 ] || { echo "IPv6 CIDR given without --ipv6" >&2; exit 64; }
valid_cidr() {  # a.b.c.d or a.b.c.d/len with every octet <= 255 and len <= 32 (IPv6 pass: validated by python's ipaddress)
  if (( is6 )); then python3 -c 'import ipaddress,sys; ipaddress.IPv6Network(sys.argv[1], strict=False)' "$1" 2>/dev/null; return; fi
  local c="$1" ip len; ip="${c%%/*}"; len=32; [[ "$c" == */* ]] && len="${c##*/}"
  [[ "$ip" =~ ^([0-9]{1,3})\.([0-9]{1,3})\.([0-9]{1,3})\.([0-9]{1,3})$ ]] || return 1
  local o; for o in "${BASH_REMATCH[@]:1}"; do (( 10#$o <= 255 )) || return 1; done
  [[ "$len" =~ ^[0-9]{1,2}$ ]] && (( 10#$len <= 32 ))
}
for c in "${allow[@]:-}"; do [ -z "$c" ] || valid_cidr "$c" || { echo "bad CIDR: $c" >&2; exit 64; }; done
if (( v6 )) && (( ! is6 )); then   # validate the IPv6 CIDRs up front, before the IPv4 pass changes anything
  is6=1; for c in "${allow6[@]:-}"; do [ -z "$c" ] || valid_cidr "$c" || { echo "bad IPv6 CIDR: $c" >&2; exit 64; }; done; is6=0
fi
[ "$(id -u)" = 0 ] || [ -n "${IPTABLES:-}" ] || (( dry )) || { echo "run as root (sudo)" >&2; exit 77; }
run() { if (( dry )); then echo "+ ${IPT[*]} $*"; else "${IPT[@]}" "$@"; fi; }
have_chain() { "${IPT[@]}" -nL "$CHAIN" >/dev/null 2>&1; }
have_jump()  { "${IPT[@]}" -C DOCKER-USER -j "$CHAIN" >/dev/null 2>&1; }
M=(-p tcp -m conntrack --ctstate DNAT --ctdir ORIGINAL --ctorigdstport "$PORT")
case "$cmd" in
  status)
    if have_chain; then echo "chain $CHAIN present (jump from DOCKER-USER: $(have_jump && echo yes || echo NO))"; "${IPT[@]}" -nvL "$CHAIN"
    else echo "chain $CHAIN absent: published port $PORT is NOT filtered by this script"; fi ;;
  apply)
    "${IPT[@]}" -nL DOCKER-USER >/dev/null 2>&1 || { echo "DOCKER-USER chain missing: is Docker running?" >&2; exit 1; }
    # Build the NEW chain under a temporary name, then swap it in gaplessly (see below).
    TMP="${CHAIN}-new"
    trap '(( dry )) || { "${IPT[@]}" -D DOCKER-USER -j "$TMP" 2>/dev/null; "${IPT[@]}" -F "$TMP" 2>/dev/null; "${IPT[@]}" -X "$TMP" 2>/dev/null; }; true' ERR
    "${IPT[@]}" -F "$TMP" 2>/dev/null || run -N "$TMP"
    run -F "$TMP"
    for c in "${allow[@]:-}"; do [ -z "$c" ] || run -A "$TMP" "${M[@]}" -s "$c" -j RETURN; done
    run -A "$TMP" "${M[@]}" -j DROP
    run -A "$TMP" -j RETURN
    # Gapless swap: point DOCKER-USER at the NEW chain first, only then retire the old one, then rename. There is never an instant
    # without a gate (for a moment both are referenced, which is harmless: both drop the same traffic).
    if have_chain; then
      run -I DOCKER-USER 1 -j "$TMP"
      (( dry )) || { have_jump && "${IPT[@]}" -D DOCKER-USER -j "$CHAIN"; "${IPT[@]}" -F "$CHAIN"; "${IPT[@]}" -X "$CHAIN"; } || true
      run -E "$TMP" "$CHAIN"
    else
      run -E "$TMP" "$CHAIN"
      run -I DOCKER-USER 1 -j "$CHAIN"
    fi
    echo "applied: published port $PORT allowed from: ${allow[*]:-nobody (SSH tunnel / docker exec only)}" ;;
  remove)
    if have_jump; then run -D DOCKER-USER -j "$CHAIN"; fi
    if have_chain; then run -F "$CHAIN"; run -X "$CHAIN"; fi
    echo "removed: DOCKER-USER no longer references $CHAIN" ;;
  *) echo "usage: $0 status|apply|remove [--allow CIDR]... [--dry-run]" >&2; exit 64 ;;
esac

# ── IPv6 pass (only with --ipv6, only if ip6tables has a DOCKER-USER chain, i.e. Docker's IPv6 NAT/filtering is on) ──
if (( v6 )) && (( ! is6 )) && [ "$cmd" != "" ]; then
  IP6=(${IP6TABLES:-ip6tables})
  if "${IP6[@]}" -nL DOCKER-USER >/dev/null 2>&1; then
    args=(); for c in "${allow6[@]:-}"; do [ -z "$c" ] || args+=(--allow "$c"); done; (( dry )) && args+=(--dry-run)
    echo "-- IPv6 --"
    IPTABLES="${IP6TABLES:-ip6tables}" exec "$0" "$cmd" --_family6 "${args[@]}"
  else
    echo "-- IPv6: ip6tables has no DOCKER-USER chain (Docker IPv6 not enabled) -> nothing to gate; the IPv4 chain is the only path --"
  fi
fi
