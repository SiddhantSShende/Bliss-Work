#!/usr/bin/env bash
# Proves the PROPOSED Postgres firewall rules in a throwaway network-namespace lab. It NEVER touches the host's iptables, Docker or
# any container: everything lives in namespaces that are deleted on exit. Needs root and iproute2 + iptables + python3.
#
#   sudo infra/host/tests/db-firewall-netns-test.sh
#
# Lab (mirrors the production host's Docker NAT structure; docker-proxy is out of scope — it only serves host-local connections):
#   fw    "the host": ethA 10.77.1.1/24, ethB 10.77.2.1/24 (two external clients on the LAN NIC), brdb 172.77.0.1/24 (taskboard
#         bridge, the db's side), brapp 172.77.3.1/24 (the application's side — a separate veth only because namespaces have no bridge), brx 172.78.0.1/24 (ANY OTHER
#         Docker bridge). Published address: 10.77.0.1 (on fw's lo), as 192.168.30.200 is on the real host.
#   db    172.77.0.4  Postgres stand-in on :5432
#   app   172.77.3.9  an application container (reaches the db directly, like `postgres:5432` does)
#   ext1  10.77.1.10  the allow-listed admin;   ext2 10.77.2.10  any other client
#   cx    172.78.0.5  a container on a DIFFERENT bridge — the case an interface-scoped rule does not cover
# fw carries Docker's own rules: nat PREROUTING DNAT `! -i brdb --dport 5432 -> db`, FORWARD policy DROP, DOCKER-USER first,
# established/related accepted, new connections to the db accepted, intra-bridge traffic accepted.
set -u
[ "$(id -u)" = 0 ] || { echo "run as root (sudo)"; exit 77; }
P=bwlab$$
ns() { ip netns exec "${P}_$1" "${@:2}"; }
SRV=""
cleanup() { [ -n "$SRV" ] && kill "$SRV" 2>/dev/null; for n in fw db app ext1 ext2 cx; do ip netns pids "${P}_$n" 2>/dev/null | xargs -r kill 2>/dev/null; ip netns del "${P}_$n" 2>/dev/null; done; true; }
trap cleanup EXIT
for n in fw db app ext1 ext2 cx; do ip netns add "${P}_$n"; ns $n ip link set lo up; done
k=0
link() { # <ns-a> <if-a> <addr-a> <ns-b> <if-b> <addr-b>
  k=$((k+1)); local a="bw${$}a$k" b="bw${$}b$k"; ip link add "$a" type veth peer name "$b"
  ip link set "$a" netns "${P}_$1" name "$2"; ip link set "$b" netns "${P}_$4" name "$5"
  ns $1 ip addr add "$3" dev "$2"; ns $4 ip addr add "$6" dev "$5"; ns $1 ip link set "$2" up; ns $4 ip link set "$5" up; }
link fw ethA 10.77.1.1/24 ext1 eth0 10.77.1.10/24
link fw ethB 10.77.2.1/24 ext2 eth0 10.77.2.10/24
link fw brdb 172.77.0.1/24 db eth0 172.77.0.4/24
link fw brapp 172.77.3.1/24 app eth0 172.77.3.9/24
link fw brx 172.78.0.1/24 cx eth0 172.78.0.5/24
ns fw sysctl -qw net.ipv4.ip_forward=1
ns fw ip addr add 10.77.0.1/32 dev lo
ns ext1 ip route add 10.77.0.1/32 via 10.77.1.1
ns ext2 ip route add 10.77.0.1/32 via 10.77.2.1
ns cx   ip route add 10.77.0.1/32 via 172.78.0.1
ns db   ip route add default via 172.77.0.1
ns app  ip route add default via 172.77.3.1
ns db   ip route add 172.77.3.0/24 via 172.77.0.1

ns db python3 -c '
import socket
s=socket.socket(); s.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1); s.bind(("172.77.0.4",5432)); s.listen(50)
while True:
    c,_=s.accept(); c.sendall(b"S"); c.close()' >/dev/null 2>&1 &
SRV=$!
sleep 0.7

docker_base() {
  ns fw iptables -F; ns fw iptables -t nat -F; ns fw iptables -F DOCKER-USER 2>/dev/null || ns fw iptables -N DOCKER-USER
  ns fw iptables -P FORWARD DROP
  ns fw iptables -A FORWARD -j DOCKER-USER
  ns fw iptables -A FORWARD -m conntrack --ctstate RELATED,ESTABLISHED -j ACCEPT
  ns fw iptables -A FORWARD -d 172.77.0.4 -o brdb -p tcp --dport 5432 -j ACCEPT
  ns fw iptables -A FORWARD -i brdb -j ACCEPT; ns fw iptables -A FORWARD -i brapp -j ACCEPT   # intra-bridge traffic, both ways
  ns fw iptables -t nat -A PREROUTING -d 10.77.0.1 ! -i brdb -p tcp --dport 5432 -j DNAT --to-destination 172.77.0.4:5432
}
try() { # <ns> <dst> -> OPEN | BLOCKED
  if ns "$1" timeout 4 python3 -c "
import socket
s=socket.socket(); s.settimeout(2)
try:
    s.connect(('$2',5432)); print('OPEN' if s.recv(1)==b'S' else 'BLOCKED')
except Exception: print('BLOCKED')" 2>/dev/null | grep -q OPEN; then echo OPEN; else echo BLOCKED; fi; }
pass=0; fail=0
expect() { if [ "$2" = "$3" ]; then echo "ok   - $1: $2"; pass=$((pass+1)); else echo "FAIL - $1: got $2, want $3"; fail=$((fail+1)); fi; }

echo "== R0: Docker's own rules only (what production has today: DOCKER-USER is empty)"
docker_base
expect "R0 allow-listed admin    -> host:5432" "$(try ext1 10.77.0.1)" OPEN
expect "R0 any other client      -> host:5432" "$(try ext2 10.77.0.1)" OPEN
expect "R0 container, other bridge -> host:5432" "$(try cx 10.77.0.1)" OPEN
expect "R0 app on the db bridge  -> db" "$(try app 172.77.0.4)" OPEN

echo "== R1: db-allowlist.sh as written today (scoped to the external interface)"
docker_base
for i in ethA ethB; do
  [ $i = ethA ] && ns fw iptables -A DOCKER-USER -i $i -p tcp --dport 5432 -s 10.77.1.10 -j RETURN
  ns fw iptables -A DOCKER-USER -i $i -p tcp --dport 5432 -j DROP
done
expect "R1 allow-listed admin" "$(try ext1 10.77.0.1)" OPEN
expect "R1 other external client" "$(try ext2 10.77.0.1)" BLOCKED
expect "R1 container on ANOTHER bridge (the gap)" "$(try cx 10.77.0.1)" OPEN
expect "R1 app -> db" "$(try app 172.77.0.4)" OPEN

echo "== R2: PROPOSED — match the DNATed flow by ORIGINAL destination port, whatever interface it arrived on"
docker_base
# --ctdir ORIGINAL: judge only client->server packets. Without it the rule also catches the REPLIES (they belong to the same
# DNATed connection), which fails the allow-listed admin's own connection — found by this lab.
ns fw iptables -A DOCKER-USER -p tcp -m conntrack --ctstate DNAT --ctdir ORIGINAL --ctorigdstport 5432 -s 10.77.1.10 -j RETURN
ns fw iptables -A DOCKER-USER -p tcp -m conntrack --ctstate DNAT --ctdir ORIGINAL --ctorigdstport 5432 -j DROP
expect "R2 allow-listed admin" "$(try ext1 10.77.0.1)" OPEN
expect "R2 other external client" "$(try ext2 10.77.0.1)" BLOCKED
expect "R2 container on ANOTHER bridge" "$(try cx 10.77.0.1)" BLOCKED
expect "R2 app -> db (the postgres:5432 path)" "$(try app 172.77.0.4)" OPEN

echo "== R2' (recommended): empty allow-list — admins use an SSH tunnel"
ns fw iptables -F DOCKER-USER
ns fw iptables -A DOCKER-USER -p tcp -m conntrack --ctstate DNAT --ctdir ORIGINAL --ctorigdstport 5432 -j DROP
expect "R2' formerly allow-listed admin" "$(try ext1 10.77.0.1)" BLOCKED
expect "R2' app -> db" "$(try app 172.77.0.4)" OPEN

echo "== rollback: flushing DOCKER-USER restores R0 exactly"
ns fw iptables -F DOCKER-USER
expect "rollback: other client" "$(try ext2 10.77.0.1)" OPEN
expect "rollback: app -> db" "$(try app 172.77.0.4)" OPEN

echo "== R3: the SHIPPED script (infra/host/db-docker-user-rules.sh), run inside the lab"
S="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/db-docker-user-rules.sh"
export IPTABLES="ip netns exec ${P}_fw iptables"
docker_base
bash "$S" apply --allow 10.77.1.10/32 >/dev/null
expect "R3 allow-listed admin" "$(try ext1 10.77.0.1)" OPEN
expect "R3 other external client" "$(try ext2 10.77.0.1)" BLOCKED
expect "R3 container on another bridge" "$(try cx 10.77.0.1)" BLOCKED
expect "R3 app -> db" "$(try app 172.77.0.4)" OPEN
bash "$S" apply --allow 10.77.1.10/32 >/dev/null     # idempotent: no duplicate jump / chain
[ "$(ns fw iptables -S DOCKER-USER | grep -c 'BW-DB-5432')" = 1 ] && echo "ok   - R3 re-apply is idempotent (one jump)" && pass=$((pass+1)) || { echo "FAIL - R3 duplicate jump"; fail=$((fail+1)); }
bash "$S" apply >/dev/null                            # now with NO allow-list
expect "R3 re-apply with empty allow-list blocks the admin" "$(try ext1 10.77.0.1)" BLOCKED
bash "$S" apply --allow 10.77.0.0/99 >/dev/null 2>&1 && { echo "FAIL - bad CIDR accepted"; fail=$((fail+1)); } || { echo "ok   - R3 malformed CIDR refused"; pass=$((pass+1)); }
bash "$S" remove >/dev/null
expect "R3 remove = exact rollback (other client)" "$(try ext2 10.77.0.1)" OPEN
[ -z "$(ns fw iptables -S | grep BW-DB)" ] && echo "ok   - R3 remove leaves no chain behind" && pass=$((pass+1)) || { echo "FAIL - leftovers after remove"; fail=$((fail+1)); }
unset IPTABLES

# ───────────────────────────── Round 4 additions ─────────────────────────────
# R4 rule ordering, R5 host-local / SSH-tunnel / monitoring / backup paths, R6 IPv6, R7 Docker restart + persistence, R8 gapless re-apply.
export IPTABLES="ip netns exec ${P}_fw iptables"; export IP6TABLES="ip netns exec ${P}_fw ip6tables"

echo "== R4: rule ordering — the gate must win over earlier/other DOCKER-USER content, and leave it alone"
docker_base
ns fw iptables -A DOCKER-USER -p tcp --dport 4222 -j ACCEPT                       # an unrelated rule (e.g. a NATS allowlist)
ns fw iptables -A DOCKER-USER -s 10.77.2.0/24 -j ACCEPT                           # a broad ACCEPT that would defeat a gate placed AFTER it
expect "R4 before the gate: a broad earlier ACCEPT lets ext2 in" "$(try ext2 10.77.0.1)" OPEN
bash "$S" apply >/dev/null
expect "R4 gate inserted FIRST: ext2 blocked despite the broad ACCEPT behind it" "$(try ext2 10.77.0.1)" BLOCKED
[ "$(ns fw iptables -S DOCKER-USER | sed -n 2p)" = "-A DOCKER-USER -j BW-DB-5432" ] && echo "ok   - R4 jump is rule #1" && pass=$((pass+1)) || { echo "FAIL - R4 jump is not first"; fail=$((fail+1)); }
ns fw iptables -I DOCKER-USER 1 -s 10.77.2.0/24 -j ACCEPT                         # another tool inserts above us after the fact
expect "R4 DEGRADED: a rule inserted above the gate defeats it (known property)" "$(try ext2 10.77.0.1)" OPEN
bash "$S" apply >/dev/null
expect "R4 re-apply restores the gate to rule #1" "$(try ext2 10.77.0.1)" BLOCKED
bash "$S" remove >/dev/null
[ "$(ns fw iptables -S DOCKER-USER | grep -c -e '--dport 4222' -e '10.77.2.0/24')" = 3 ] && echo "ok   - R4 remove leaves every unrelated DOCKER-USER rule intact" && pass=$((pass+1)) || { echo "FAIL - unrelated rules damaged"; fail=$((fail+1)); }

echo "== R5: host-local, SSH-tunnel, monitoring and backup paths"
docker_base
ns fw iptables -t nat -A OUTPUT -d 10.77.0.1 -p tcp --dport 5432 -j DNAT --to-destination 172.77.0.4:5432   # Docker's local-origin DNAT
ns fw python3 -c "
import socket,threading,os
def relay(c):
    u=socket.create_connection(('10.77.0.1',5432)); d=u.recv(1); c.sendall(d); c.close(); u.close()
s=socket.socket(); s.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1); s.bind(('10.77.1.1',15432)); s.listen(20)
while True:
    c,_=s.accept(); threading.Thread(target=relay,args=(c,),daemon=True).start()" >/dev/null 2>&1 &
RELAY=$!; sleep 0.7
bash "$S" apply >/dev/null
expect "R5 external client straight to 5432: blocked" "$(try ext1 10.77.0.1)" BLOCKED
echo "$(ns ext1 timeout 4 python3 -c "
import socket
s=socket.socket(); s.settimeout(3)
try:
    s.connect(('10.77.1.1',15432)); print('OPEN' if s.recv(1)==b'S' else 'BLOCKED')
except Exception: print('BLOCKED')" 2>/dev/null)" | grep -q OPEN && r=OPEN || r=BLOCKED
expect "R5 SSH-tunnel path (ext1 -> sshd on the host -> host-local connect to the published port)" "$r" OPEN
expect "R5 host-local connect (docker exec / psql on the box / backup & restore scripts)" "$(try fw 10.77.0.1)" OPEN
expect "R5 monitoring exporter / any container on the db network -> db" "$(try app 172.77.0.4)" OPEN
kill $RELAY 2>/dev/null; bash "$S" remove >/dev/null

echo "== R6: IPv6"
for pair in "ethA fd77:1::1/64 ext1 eth0 fd77:1::10/64" "ethB fd77:2::1/64 ext2 eth0 fd77:2::10/64" "brdb fd77:d::1/64 db eth0 fd77:d::4/64" "brapp fd77:3::1/64 app eth0 fd77:3::9/64" "brx fd77:78::1/64 cx eth0 fd77:78::5/64"; do
  set -- $pair; ns fw ip -6 addr add "$2" dev "$1" nodad; ns "$3" ip -6 addr add "$5" dev "$4" nodad; done
ns fw sysctl -qw net.ipv6.conf.all.forwarding=1
ns fw ip -6 addr add fd77::1/128 dev lo nodad
ns ext1 ip -6 route add fd77::1/128 via fd77:1::1; ns ext2 ip -6 route add fd77::1/128 via fd77:2::1; ns cx ip -6 route add fd77::1/128 via fd77:78::1
ns db ip -6 route add default via fd77:d::1; ns app ip -6 route add default via fd77:3::1
ns db python3 -c '
import socket
s=socket.socket(socket.AF_INET6); s.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1); s.bind(("fd77:d::4",5432)); s.listen(50)
while True:
    c,_=s.accept(); c.sendall(b"S"); c.close()' >/dev/null 2>&1 &
SRV6=$!; sleep 0.7
docker_base6() {
  ns fw ip6tables -F; ns fw ip6tables -t nat -F; ns fw ip6tables -F DOCKER-USER 2>/dev/null || ns fw ip6tables -N DOCKER-USER
  ns fw ip6tables -P FORWARD DROP; ns fw ip6tables -A FORWARD -j DOCKER-USER
  ns fw ip6tables -A FORWARD -m conntrack --ctstate RELATED,ESTABLISHED -j ACCEPT
  ns fw ip6tables -A FORWARD -d fd77:d::4 -o brdb -p tcp --dport 5432 -j ACCEPT
  ns fw ip6tables -A FORWARD -i brdb -j ACCEPT; ns fw ip6tables -A FORWARD -i brapp -j ACCEPT
  ns fw ip6tables -t nat -A PREROUTING -d fd77::1 ! -i brdb -p tcp --dport 5432 -j DNAT --to-destination "[fd77:d::4]:5432"; }
try6() { if ns "$1" timeout 4 python3 -c "
import socket
s=socket.socket(socket.AF_INET6); s.settimeout(2)
try:
    s.connect(('$2',5432)); print('OPEN' if s.recv(1)==b'S' else 'BLOCKED')
except Exception: print('BLOCKED')" 2>/dev/null | grep -q OPEN; then echo OPEN; else echo BLOCKED; fi; }
docker_base; docker_base6
expect "R6 dual-stack publish, no gate: IPv6 client reaches the db" "$(try6 ext2 fd77::1)" OPEN
bash "$S" apply >/dev/null
expect "R6 IPv4-only gate: the IPv4 path is closed" "$(try ext2 10.77.0.1)" BLOCKED
expect "R6 IPv4-only gate: IPv6 STAYS OPEN (the gap --ipv6 exists to close)" "$(try6 ext2 fd77::1)" OPEN
bash "$S" apply --ipv6 --allow 10.77.1.10/32 --allow fd77:1::10/128 >/dev/null
expect "R6 --ipv6: IPv6 other client blocked" "$(try6 ext2 fd77::1)" BLOCKED
expect "R6 --ipv6: IPv6 allow-listed client open" "$(try6 ext1 fd77::1)" OPEN
expect "R6 --ipv6: IPv4 allow-listed client open" "$(try ext1 10.77.0.1)" OPEN
expect "R6 --ipv6: IPv4 other client blocked" "$(try ext2 10.77.0.1)" BLOCKED
expect "R6 --ipv6: container on another bridge blocked over IPv6" "$(try6 cx fd77::1)" BLOCKED
expect "R6 --ipv6: app -> db over the db network (IPv6) unaffected" "$(try6 app fd77:d::4)" OPEN
bash "$S" apply --ipv6 --allow fd77:zz::1/200 >/dev/null 2>&1 && { echo "FAIL - bad IPv6 CIDR accepted"; fail=$((fail+1)); } || { echo "ok   - R6 malformed IPv6 CIDR refused"; pass=$((pass+1)); }
bash "$S" apply --allow fd77:1::10/128 >/dev/null 2>&1 && { echo "FAIL - IPv6 CIDR accepted without --ipv6"; fail=$((fail+1)); } || { echo "ok   - R6 IPv6 CIDR without --ipv6 refused"; pass=$((pass+1)); }
bash "$S" remove --ipv6 >/dev/null
expect "R6 remove --ipv6: IPv6 other client open again (exact rollback)" "$(try6 ext2 fd77::1)" OPEN
expect "R6 remove --ipv6: IPv4 other client open again" "$(try ext2 10.77.0.1)" OPEN
[ -z "$(ns fw ip6tables -S | grep BW-DB)" ] && echo "ok   - R6 no IPv6 chain left behind" && pass=$((pass+1)) || { echo "FAIL - IPv6 leftovers"; fail=$((fail+1)); }
IPTABLES="ip netns exec ${P}_fw iptables" IP6TABLES="ip netns exec ${P}_cx ip6tables" bash "$S" apply --ipv6 2>&1 | grep -q 'has no DOCKER-USER chain' && { echo "ok   - R6 host without an IPv6 DOCKER-USER chain: reported, not an error"; pass=$((pass+1)); } || { echo "FAIL - missing v6 chain not handled"; fail=$((fail+1)); }
bash "$S" remove >/dev/null; kill $SRV6 2>/dev/null

echo "== R7: Docker restart / reboot persistence (Docker re-creates its chains EMPTY; the unit re-applies after docker.service)"
docker_base
bash "$S" apply --allow 10.77.1.10/32 >/dev/null
expect "R7 before restart: gate holds" "$(try ext2 10.77.0.1)" BLOCKED
docker_base                                                                    # worst case: Docker (or a reboot) wipes DOCKER-USER
expect "R7 after the wipe: the port is OPEN again until the unit runs (this is the window the unit exists to close)" "$(try ext2 10.77.0.1)" OPEN
unit="$(cd "$(dirname "$S")/.." && pwd)/systemd/blisswork-db-firewall.service"
args=(); for c in 10.77.1.10/32; do args+=(--allow "$c"); done                  # what ExecStart does with DB_ALLOW="10.77.1.10/32"
bash "$S" apply "${args[@]}" >/dev/null                                        # == ExecStart
expect "R7 unit ExecStart re-applies: other client blocked" "$(try ext2 10.77.0.1)" BLOCKED
expect "R7 unit ExecStart re-applies: allow-listed admin open" "$(try ext1 10.77.0.1)" OPEN
grep -q '^After=docker.service' "$unit" && grep -q '^ExecStart=' "$unit" && echo "ok   - R7 unit is ordered after docker.service and has ExecStart" && pass=$((pass+1)) || { echo "FAIL - unit ordering"; fail=$((fail+1)); }
if grep -q '^ExecStop=' "$unit"; then echo "FAIL - unit has ExecStop: a Docker restart (PartOf/Requires) would REMOVE the gate while Docker is still up"; fail=$((fail+1)); else echo "ok   - R7 unit has no ExecStop: a Docker restart never opens a window"; pass=$((pass+1)); fi
if command -v systemd-analyze >/dev/null; then t="$(mktemp -d)"; sed "s#REPO_DIR#$(cd "$(dirname "$S")/../.." && pwd)#g" "$unit" > "$t/blisswork-db-firewall.service"
  if out=$(systemd-analyze verify "$t/blisswork-db-firewall.service" 2>&1 | grep -v -i 'docker.service\|not found\|No such file' | grep -i -E 'error|invalid|unknown|failed'); then echo "FAIL - systemd-analyze verify: $out"; fail=$((fail+1)); else echo "ok   - R7 systemd-analyze verify reports no syntax errors"; pass=$((pass+1)); fi; rm -rf "$t"; fi

echo "== R8: re-apply is gapless (the gate is never absent while rules are swapped)"
bash "$S" apply >/dev/null
open_count=0; stop=$(( $(date +%s) + 6 ))
( while [ "$(date +%s)" -lt "$stop" ]; do bash "$S" apply >/dev/null 2>&1; done ) &
APPLIER=$!
while [ "$(date +%s)" -lt "$stop" ]; do [ "$(try ext2 10.77.0.1)" = OPEN ] && open_count=$((open_count+1)); done
wait $APPLIER 2>/dev/null
expect "R8 probes that got through while apply ran in a loop for 6 s" "$open_count" 0
bash "$S" remove >/dev/null
echo "pass=$pass fail=$fail"; [ "$fail" = 0 ]
