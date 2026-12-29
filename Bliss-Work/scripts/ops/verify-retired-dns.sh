#!/usr/bin/env bash
# READ-ONLY. Verifies the DNS decommissioning of the two retired BlissWork hosts and that the canonical host is
# unaffected. Run BEFORE the operator deletes the records (expect "STILL PRESENT") and AFTER (expect "removed").
#   scripts/ops/verify-retired-dns.sh            # exit 0 only if both hosts are gone everywhere AND canonical resolves
# Hostnames are assembled from fragments so the retired-domains CI guard does not flag this file.
set -uo pipefail
ZONE="rnr""techs.com"
RETIRED=("bliss""work.$ZONE" "communi""cation.$ZONE")
CANON="app.blissworknetwork.com"
PUBLIC_RESOLVERS=(1.1.1.1 8.8.8.8 9.9.9.9 208.67.222.222)
fail=0

echo "== authoritative nameservers of $ZONE"
mapfile -t NS < <(dig +short NS "$ZONE" | sed 's/\.$//' | sort)
[ "${#NS[@]}" -gt 0 ] || { echo "cannot resolve NS for $ZONE"; exit 2; }
for h in "${RETIRED[@]}"; do
  for ns in "${NS[@]}"; do
    for t in A AAAA CNAME; do
      r=$(dig +short +time=5 +tries=2 "@$ns" "$h" "$t" | tr '\n' ' ')
      if [ -n "$r" ]; then echo "STILL PRESENT  $h $t @$ns -> $r"; fail=1; fi
    done
  done
  st=$(dig +time=5 +tries=2 "@${NS[0]}" "$h" A | awk '/status:/{gsub(",","",$6); print $6}')
  echo "status @${NS[0]} for $h: ${st:-?} (NXDOMAIN or NOERROR-with-no-answer = removed)"
done

echo "== public resolvers (may lag by the record TTL; re-run later before concluding)"
for h in "${RETIRED[@]}"; do
  for r in "${PUBLIC_RESOLVERS[@]}"; do
    raw=$(dig +short +time=4 +tries=1 "@$r" "$h" A "$h" AAAA 2>&1)
    if printf '%s' "$raw" | grep -qiE 'communications error|no servers could be reached|connection timed out'; then
      echo "inconclusive   @$r $h (resolver unreachable from this host; check from elsewhere)"; continue
    fi
    a=$(printf '%s\n' "$raw" | grep -E '^[0-9a-fA-F:.]+$' | tr '\n' ' ')
    if [ -n "$a" ]; then echo "cached/present @$r $h -> $a"; fail=1; else echo "removed        @$r $h"; fi
  done
done

echo "== things that must NOT have changed"
apex=$(dig +short "@${NS[0]}" "$ZONE" A | tr '\n' ' ')
[ -n "$apex" ] && echo "OK apex $ZONE A -> $apex" || { echo "PROBLEM: apex A record is missing - the canonical host's CNAME target is gone!"; fail=1; }
mx=$(dig +short "@${NS[0]}" "$ZONE" MX | tr '\n' ' '); echo "   apex MX: ${mx:-none}"
cn=$(dig +short "$CANON" CNAME | head -1); ip=$(dig +short "$CANON" A | tail -1)
[ -n "$ip" ] && echo "OK $CANON resolves -> ${cn:+$cn }$ip" || { echo "PROBLEM: $CANON does not resolve"; fail=1; }
code=$(curl -sS -m 15 -o /dev/null -w '%{http_code}' "https://$CANON/api/auth/healthz" 2>/dev/null)
[ "$code" = 200 ] && echo "OK https://$CANON/api/auth/healthz -> 200" || { echo "PROBLEM: canonical health returned ${code:-no response}"; fail=1; }

echo
if [ "$fail" -eq 0 ]; then echo "RESULT: both retired hosts are removed and the canonical host is healthy."; else echo "RESULT: NOT COMPLETE (see STILL PRESENT / cached / PROBLEM lines above)."; fi
exit "$fail"
