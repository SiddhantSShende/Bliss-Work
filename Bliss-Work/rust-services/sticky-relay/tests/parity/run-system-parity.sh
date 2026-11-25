#!/usr/bin/env bash
# Old-vs-new system parity for sticky-relay: the legacy Go image and the Rust image, each run
# against the SAME scripted sticky-svc and a REAL throwaway Kafka broker, then compared
# (records, partitions, request shapes, log lines, /metrics, /healthz).
#
# Everything runs on a private --internal docker network, in labelled containers
# (bliss.rust.parity=1) with prod-like limits (128 MB, 0.25 CPU, read-only rootfs, no
# capabilities). NOTHING here touches a production container, network or volume.
#
#   LEGACY_IMAGE=task-board/sticky-relay:63ecf26b RUST_IMAGE=bliss/sticky-relay-rust:dev \
#   KAFKA_IMAGE=apache/kafka:3.9.0 tests/parity/run-system-parity.sh
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
LEGACY_IMAGE="${LEGACY_IMAGE:-task-board/sticky-relay:63ecf26b}"
RUST_IMAGE="${RUST_IMAGE:-bliss/sticky-relay-rust:dev}"
KAFKA_IMAGE="${KAFKA_IMAGE:-apache/kafka:3.9.0}"
PY_IMAGE="${PY_IMAGE:-python:3.13-slim}"
SCENARIO="${SCENARIO:-plain}"          # plain | outage (Kafka stopped while nudges are pending)
OUTAGE_S="${OUTAGE_S:-45}"
OUT="${OUT:-$here/../../../.parity-out/sticky-relay}"   # rust-services/.parity-out (git-ignored)
[ "$SCENARIO" = plain ] || OUT="$OUT-$SCENARIO"
TOKEN="parity-token-not-a-secret"
NET="sr-parity-net-$$"
LABEL="bliss.rust.parity=1"
mkdir -p "$OUT"; OUT="$(cd "$OUT" && pwd)"

cleanup() {
  docker rm -f sr-kafka-$$ sr-sticky-$$ sr-relay-$$ >/dev/null 2>&1 || true
  docker network rm "$NET" >/dev/null 2>&1 || true
}
trap cleanup EXIT

docker network create --internal --label "$LABEL" "$NET" >/dev/null
echo "== starting a throwaway single-node Kafka ($KAFKA_IMAGE) on $NET"
docker run -d --name sr-kafka-$$ --network "$NET" --network-alias sr-kafka --label "$LABEL" --memory 1g --cpus 1 --pids-limit 512 \
  -e KAFKA_NODE_ID=1 -e KAFKA_PROCESS_ROLES=broker,controller \
  -e KAFKA_LISTENERS=PLAINTEXT://:9092,CONTROLLER://:9093 -e KAFKA_ADVERTISED_LISTENERS=PLAINTEXT://sr-kafka:9092 \
  -e KAFKA_CONTROLLER_LISTENER_NAMES=CONTROLLER -e KAFKA_LISTENER_SECURITY_PROTOCOL_MAP=CONTROLLER:PLAINTEXT,PLAINTEXT:PLAINTEXT \
  -e KAFKA_CONTROLLER_QUORUM_VOTERS=1@sr-kafka:9093 -e KAFKA_INTER_BROKER_LISTENER_NAME=PLAINTEXT \
  -e KAFKA_OFFSETS_TOPIC_REPLICATION_FACTOR=1 -e KAFKA_TRANSACTION_STATE_LOG_REPLICATION_FACTOR=1 -e KAFKA_TRANSACTION_STATE_LOG_MIN_ISR=1 \
  -e KAFKA_GROUP_INITIAL_REBALANCE_DELAY_MS=0 -e KAFKA_AUTO_CREATE_TOPICS_ENABLE=false -e KAFKA_HEAP_OPTS="-Xmx512m -Xms256m" \
  "$KAFKA_IMAGE" >/dev/null
KT="docker exec sr-kafka-$$ /opt/kafka/bin/kafka-topics.sh --bootstrap-server localhost:9092"
for i in $(seq 1 90); do $KT --list >/dev/null 2>&1 && break; sleep 1; done
$KT --list >/dev/null 2>&1 || { echo "kafka did not become ready"; docker logs sr-kafka-$$ | tail -20; exit 1; }
# A listing can succeed a moment before the controller accepts writes: prove it with a real create.
for i in $(seq 1 60); do $KT --create --topic sr-readiness --partitions 1 --replication-factor 1 >/dev/null 2>&1 && break; sleep 1; done
$KT --delete --topic sr-readiness >/dev/null 2>&1 || true

run_one() { # name image
  local name="$1" image="$2" d="$OUT/$1"
  rm -rf "$d"; mkdir -p "$d"; chmod 777 "$d"
  echo "== [$name] fresh topic task.events.v1 (6 partitions)"
  $KT --delete --topic task.events.v1 >/dev/null 2>&1 || true
  for i in $(seq 1 30); do $KT --list 2>/dev/null | grep -q '^task.events.v1$' || break; sleep 1; done
  $KT --create --topic task.events.v1 --partitions 6 --replication-factor 1 >/dev/null

  docker run -d --name sr-sticky-$$ --network "$NET" --network-alias sr-sticky --label "$LABEL" --read-only --cap-drop ALL \
    --security-opt no-new-privileges --memory 128m --pids-limit 64 -e STICKY_INTERNAL_TOKEN="$TOKEN" -e SCRIPT="$SCENARIO" \
    -v "$here/mock_sticky_svc.py:/mock.py:ro" -v "$d:/out" "$PY_IMAGE" python /mock.py >/dev/null
  sleep 2
  docker run -d --name sr-relay-$$ --network "$NET" --network-alias sr-relay --label "$LABEL" --read-only --cap-drop ALL \
    --security-opt no-new-privileges --memory 128m --cpus 0.25 --pids-limit 128 \
    -e STICKY_INTERNAL_BASE=http://sr-sticky:8008 -e STICKY_INTERNAL_TOKEN="$TOKEN" -e KAFKA_BROKERS=sr-kafka:9092 \
    -e SWEEP_INTERVAL_S=2 -e STALE_AFTER_S=1 -e SWEEP_BATCH_LIMIT=50 "$image" >/dev/null
  if [ "$SCENARIO" = outage ]; then
    calls() { [ -f "$d/requests.jsonl" ] && wc -l < "$d/requests.jsonl" || echo 0; }
    echo "== [$name] outage scenario: first page goes out, then Kafka is stopped for ${OUTAGE_S}s"
    for i in $(seq 1 60); do [ "$(calls)" -ge 1 ] && break; sleep 1; done
    sleep 2
    docker stop -t 30 sr-kafka-$$ >/dev/null         # graceful; returns once the broker has exited
    [ "$(docker inspect -f '{{.State.Running}}' sr-kafka-$$)" = false ] || { echo "kafka is still running"; exit 1; }
    touch "$d/gate"                                  # now (and only now) the mock releases page 2
    for i in $(seq 1 60); do grep -q '"served": 2' "$d/requests.jsonl" && break; sleep 1; done
    sleep "$OUTAGE_S"
    docker start sr-kafka-$$ >/dev/null
    for i in $(seq 1 90); do $KT --list >/dev/null 2>&1 && break; sleep 1; done
    echo "== [$name] kafka restarted; waiting for the pending nudges to be delivered"
    for i in $(seq 1 120); do docker logs sr-relay-$$ 2>&1 | grep -q sweep_published_pending && break; sleep 1; done
    sleep 5
  else
    echo "== [$name] relay started; waiting for the script to be consumed (>= 10 calls)"
    for i in $(seq 1 90); do
      [ -f "$d/requests.jsonl" ] && [ "$(wc -l < "$d/requests.jsonl")" -ge 10 ] && break; sleep 1
    done
    sleep 3   # let the last publish land
  fi

  docker logs sr-relay-$$ > "$d/logs.raw" 2>&1 || true
  python3 - "$d" <<'PY'
import json, sys
d = sys.argv[1]
with open(f"{d}/logs.jsonl", "w") as out:
    for l in open(f"{d}/logs.raw"):
        if l.strip().startswith("{"):
            out.write(l)
PY
  # HTTP probes from inside the private network.
  docker run --rm -i --network "$NET" --memory 64m --label "$LABEL" "$PY_IMAGE" python - > "$d/metrics.json" <<'PY'
import http.client, json
def probe(method, path):
    c = http.client.HTTPConnection("sr-relay", 8010, timeout=5)
    c.request(method, path)
    r = c.getresponse()
    return {"status": r.status, "headers": {k: v for k, v in r.getheaders() if k in ("Content-Type", "X-Content-Type-Options")}, "body": r.read().decode()}
print(json.dumps({"healthz": probe("GET", "/healthz"), "healthz_post": probe("POST", "/healthz"), "not_found": probe("GET", "/nope"),
                  "metrics": probe("GET", "/metrics"), "metrics_head": probe("HEAD", "/metrics")}))
PY
  # Every record on the topic, with partition and offset.
  # (A freshly restarted broker can take a few seconds to serve group coordination; retry an empty read.)
  for attempt in 1 2 3; do
    docker exec sr-kafka-$$ /opt/kafka/bin/kafka-console-consumer.sh --bootstrap-server localhost:9092 --topic task.events.v1 \
      --from-beginning --timeout-ms 10000 --property print.partition=true --property print.offset=true --property print.key=true \
      --property print.value=true 2>/dev/null > "$d/records.tsv" || true
    [ "$(grep -c '^Partition:' "$d/records.tsv")" -gt 0 ] && break
    sleep 3
  done
  docker stop -t 5 sr-relay-$$ >/dev/null; docker rm -f sr-relay-$$ sr-sticky-$$ >/dev/null
  echo "== [$name] captured: $(grep -c '^Partition:' "$d/records.tsv") kafka records, $(wc -l < "$d/requests.jsonl") sticky-svc calls"
}

run_one legacy "$LEGACY_IMAGE"
run_one rust "$RUST_IMAGE"
python3 "$here/compare_system.py" "$OUT/legacy" "$OUT/rust" "$OUT/report.txt" "$SCENARIO"
