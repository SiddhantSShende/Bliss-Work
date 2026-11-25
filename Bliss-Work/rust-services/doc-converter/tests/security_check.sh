#!/usr/bin/env bash
# Container-level sandbox checks for the RUST image: a port of
# services/doc-converter/tests/security_check.sh with the same checks and the same
# production flags. The only change is the probes: this image has no Python, so network
# probes use bash's /dev/tcp and the health probe is `doc-converter healthcheck`.
#
#   doc-converter/tests/security_check.sh                 # image bliss/doc-converter-rust:dev
#   IMAGE=bliss/doc-converter-rust:parity-legacy-lo doc-converter/tests/security_check.sh
#
# Uses throwaway containers and networks only (names prefixed bliss-rust-sec-).
set -u
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
DOCKER=${DOCKER:-docker}
FX=${FIXTURE_DIR:-$PWD/doc-converter/tests/fixtures}
IMG=${IMAGE:-bliss/doc-converter-rust:dev}
CLIENT_IMG=${CLIENT_IMAGE:-python:3.13-slim}     # only a CLIENT / dummy peer, never the system under test
PASS=0; FAIL=0
ok()   { echo "  PASS  $1"; PASS=$((PASS+1)); }
bad()  { echo "  FAIL  $1"; FAIL=$((FAIL+1)); }
check(){ if eval "$2"; then ok "$1"; else bad "$1"; fi; }
N=bliss-rust-sec
cleanup() { $DOCKER rm -f $N $N-oom $N-peer >/dev/null 2>&1; $DOCKER network rm $N-internal $N-other >/dev/null 2>&1; }
trap cleanup EXIT
cleanup
$DOCKER network create --internal $N-internal >/dev/null
$DOCKER network create $N-other >/dev/null

# The production flags, verbatim from the legacy script / docker-compose.prod.yml.
PROD_FLAGS="--read-only --tmpfs /tmp:size=512m --cap-drop ALL --pids-limit 256 --memory 1g --cpus 1"
$DOCKER run -d --name $N $PROD_FLAGS --network $N-internal $IMG >/dev/null
# A listener on a DIFFERENT network, standing in for Postgres/Kafka/anything internal.
$DOCKER run -d --name $N-peer --network $N-other $CLIENT_IMG python -m http.server 5432 >/dev/null
sleep 4
PEER_IP=$($DOCKER inspect -f "{{(index .NetworkSettings.Networks \"$N-other\").IPAddress}}" $N-peer)
EX() { $DOCKER exec $N "$@"; }
# bash's /dev/tcp as the connect probe (prints CONNECTED on success).
PROBE='timeout 3 bash -c "exec 3<>/dev/tcp/$0/$1" 2>/dev/null && echo CONNECTED'

echo "identity and filesystem"
check "runs as uid 10001"                  '[ "$(EX id -u)" = 10001 ]'
check "root filesystem is read-only"       '! EX sh -c "touch /app/x 2>/dev/null"'
check "cannot write /opt/profile-template" '! EX sh -c "touch /opt/profile-template/x 2>/dev/null"'
check "binary is not writable by the app user" '! EX sh -c "echo x >> /app/doc-converter 2>/dev/null"'
check "/tmp is writable (tmpfs)"           'EX sh -c "touch /tmp/x && rm /tmp/x"'
check "no capabilities (CapEff is zero)"   'EX sh -c "grep -q ^CapEff:.0000000000000000 /proc/self/status"'
check "no secrets in the environment"      '! EX sh -c "env | grep -i -E \"(password|secret|token|database_url|api_key|private)\""'

echo "network: none (internal network only)"
# Positive control: a "blocked" result below only means something if this probe CAN connect.
check "probe works (control: loopback :9000 connects)" 'EX bash -c "$PROBE" 127.0.0.1 9000 | grep -q CONNECTED'
check "internet IP unreachable (1.1.1.1:443)"  '! EX bash -c "$PROBE" 1.1.1.1 443 | grep -q CONNECTED'
check "internet IP unreachable (8.8.8.8:53)"   '! EX bash -c "$PROBE" 8.8.8.8 53 | grep -q CONNECTED'
check "DNS to the outside fails"               '! EX getent hosts example.com >/dev/null 2>&1'
check "other-network service unreachable ($PEER_IP:5432)" '! EX bash -c "$PROBE" '"$PEER_IP"' 5432 | grep -q CONNECTED'
GW=$($DOCKER inspect -f "{{(index .NetworkSettings.Networks \"$N-internal\").Gateway}}" $N)
case "$GW" in *invalid*|"<no value>") GW="" ;; esac
check "bridge gateway/host unreachable (${GW:-none}:22)" '[ -z "$GW" ] || ! EX bash -c "$PROBE" $GW 22 | grep -q CONNECTED'

echo "limits"
check "pids limit applied"   '[ "$($DOCKER inspect -f "{{.HostConfig.PidsLimit}}" $N)" = 256 ]'
check "memory limit applied" '[ "$($DOCKER inspect -f "{{.HostConfig.Memory}}" $N)" = 1073741824 ]'
check "own healthcheck passes" 'EX /app/doc-converter healthcheck'

echo "memory exhaustion fails safely and the converter survives"
$DOCKER run -d --name $N-oom --read-only --tmpfs /tmp:size=512m --cap-drop ALL --pids-limit 256 --memory 96m --memory-swap 96m --network $N-internal $IMG >/dev/null
sleep 3
OOMIP=$($DOCKER inspect -f "{{(index .NetworkSettings.Networks \"$N-internal\").IPAddress}}" $N-oom)
R=$($DOCKER run --rm --network $N-internal -v "$FX:/fx:ro" $CLIENT_IMG python -c "
import urllib.request,urllib.error
d=open('/fx/fixture.pptx','rb').read()
req=urllib.request.Request('http://$OOMIP:9000/convert?kind=pptx',data=d,method='POST')
try: print(urllib.request.urlopen(req,timeout=120).status)
except urllib.error.HTTPError as e: print(e.code, e.read().decode())
except Exception as e: print('conn', type(e).__name__)
")
echo "  (96 MiB job result: $R)"
check "job under a 96 MiB cap ended with a bounded answer (200, or 422/limit) or a closed connection" 'echo "$R" | grep -q -E "^(200|422|conn)"'
sleep 2
check "converter still answers /healthz afterwards" '$DOCKER exec $N-oom /app/doc-converter healthcheck'

echo; echo "passed=$PASS failed=$FAIL"
[ "$FAIL" = 0 ]
