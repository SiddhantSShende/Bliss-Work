#!/usr/bin/env bash
# Black-box shutdown timing of the REAL notification-svc binary (isolated: internal Docker net, disposable PG17 + Kafka).
# Reports natural exit time + exit code for: idle | loaded (mid-batch) | loaded with Postgres frozen at SIGTERM.
set -Eeuo pipefail
REPO=/home/blisswork/projects/Bliss-Work/Bliss-Work
SCR=${SCR:-/tmp/claude-1000/s/988480801016/scratchpad/bench}
IMG=golang:1.26-alpine@sha256:3ad57304ad93bbec8548a0437ad9e06a455660655d9af011d58b993f6f615648
MEMS=${EVENTS:-40}; MEMBERS=${MEMBERS:-4000}
avail=$(awk '/MemAvailable/ {print $2}' /proc/meminfo); [ "$avail" -ge 10485760 ] || { echo "low memory $avail" >&2; exit 75; }
ID=bw-nsh-$$; NET=$ID-net; PG=$ID-pg; KF=$ID-kafka; SVC=$ID-svc
cleanup() { docker unpause "$PG" >/dev/null 2>&1 || true; docker rm -f -v "$PG" "$KF" "$SVC" >/dev/null 2>&1 || true; docker network rm "$NET" >/dev/null 2>&1 || true; }
trap cleanup EXIT INT TERM
mkdir -p "$SCR/ns-out"
# 1. build a static binary (no network: module cache volume)
docker run --rm -v "$REPO/services":/repo/services:ro -v "$SCR/ns-out":/out -v bw-ws-gm:/go/pkg/mod \
  -e GOFLAGS=-buildvcs=false -e GOCACHE=/tmp/gocache -e GOPROXY=off -e CGO_ENABLED=0 --tmpfs /tmp:rw,exec,size=3g \
  -w /repo/services/notification-svc "$IMG" go build -o /out/ns ./cmd/server
# 2. events
python3 -I - "$SCR/ns-out/events.jsonl" "$MEMS" "$MEMBERS" <<'PY'
import json,sys,uuid
out,n,m=sys.argv[1],int(sys.argv[2]),int(sys.argv[3])
org=str(uuid.uuid4()); ch=str(uuid.uuid4()); sender=str(uuid.uuid4())
members=[str(uuid.uuid4()) for _ in range(m)]
with open(out,"w") as f:
    for i in range(n):
        f.write(json.dumps({"type":"channel.message.created","eventId":str(uuid.uuid4()),"orgId":org,"channelId":ch,"messageId":str(uuid.uuid4()),
          "senderId":sender,"senderUsername":"bench","channelName":"general","body":"hello %d"%i,"members":members})+"\n")
PY
# 3. stack
docker network create --internal "$NET" >/dev/null
docker run -d --name "$PG" --network "$NET" --tmpfs /var/lib/postgresql/data:rw,size=2g -e POSTGRES_PASSWORD=x -e POSTGRES_DB=notificationdb postgres:17-alpine -c fsync=off -c synchronous_commit=off -c max_connections=100 >/dev/null
docker run -d --name "$KF" --network "$NET" -e KAFKA_NODE_ID=1 -e KAFKA_PROCESS_ROLES=broker,controller -e KAFKA_LISTENERS=PLAINTEXT://:9092,CONTROLLER://:9093 \
  -e KAFKA_ADVERTISED_LISTENERS=PLAINTEXT://$KF:9092 -e KAFKA_CONTROLLER_LISTENER_NAMES=CONTROLLER -e KAFKA_LISTENER_SECURITY_PROTOCOL_MAP=CONTROLLER:PLAINTEXT,PLAINTEXT:PLAINTEXT \
  -e KAFKA_CONTROLLER_QUORUM_VOTERS=1@localhost:9093 -e KAFKA_INTER_BROKER_LISTENER_NAME=PLAINTEXT -e KAFKA_OFFSETS_TOPIC_REPLICATION_FACTOR=1 \
  -e KAFKA_TRANSACTION_STATE_LOG_REPLICATION_FACTOR=1 -e KAFKA_TRANSACTION_STATE_LOG_MIN_ISR=1 -e KAFKA_GROUP_INITIAL_REBALANCE_DELAY_MS=0 \
  -e KAFKA_MESSAGE_MAX_BYTES=5242880 -e KAFKA_AUTO_CREATE_TOPICS_ENABLE=false apache/kafka:3.9.0 >/dev/null
for i in $(seq 1 90); do docker exec "$KF" /opt/kafka/bin/kafka-broker-api-versions.sh --bootstrap-server localhost:9092 >/dev/null 2>&1 && docker exec "$PG" pg_isready -U postgres -d notificationdb >/dev/null 2>&1 && break; sleep 1; done
for t in task.events.v1 auth.events messaging.events.v1 billing.events.v1 notification.events.v1.dlq; do
  docker exec "$KF" /opt/kafka/bin/kafka-topics.sh --bootstrap-server localhost:9092 --create --topic $t --partitions 3 --replication-factor 1 --config max.message.bytes=5242880 >/dev/null; done
echo "stack ready"
count() { docker exec "$PG" psql -U postgres -d notificationdb -Atc "select count(*) from notifications" 2>/dev/null || echo 0; }
start_svc() {
  docker rm -f "$SVC" >/dev/null 2>&1 || true
  docker run -d --name "$SVC" --network "$NET" -v "$SCR/ns-out":/app:ro -e NOTIFICATION_DATABASE_URL="postgres://postgres:x@$PG:5432/notificationdb?sslmode=disable" \
    -e KAFKA_BROKERS="$KF:9092" -e JWKS_URL=http://127.0.0.1:1/jwks -e LOG_LEVEL=info "$IMG" /app/ns >/dev/null
  for i in $(seq 1 60); do docker logs "$SVC" 2>&1 | grep -q "listening" && break; sleep 1; done
  sleep 6   # let the consumer join the group
}
stop_timed() {  # natural exit time (generous -t so nothing is SIGKILLed unless truly stuck)
  local s e; s=$(date +%s.%N); docker stop -t 60 "$SVC" >/dev/null; e=$(date +%s.%N)
  local code; code=$(docker inspect "$SVC" --format '{{.State.ExitCode}}')
  printf "natural stop time=%.2fs exit_code=%s\n" "$(echo "$e - $s" | bc)" "$code"
  docker logs "$SVC" 2>&1 | grep -E "shutdown signal|workers drained|drain timed out|stopped|abandon|shutdown" | tail -4 | cut -c1-200
}
echo "=== A. idle"; start_svc; stop_timed
echo "=== B. under load (mid-batch)"; start_svc
docker exec -i "$KF" /opt/kafka/bin/kafka-console-producer.sh --bootstrap-server localhost:9092 --topic messaging.events.v1 < "$SCR/ns-out/events.jsonl" 2>/dev/null
sleep 4; echo "notifications so far: $(count)"; stop_timed; echo "notifications after stop: $(count)"
echo "=== C. under load, Postgres frozen at SIGTERM"; start_svc
docker exec -i "$KF" /opt/kafka/bin/kafka-console-producer.sh --bootstrap-server localhost:9092 --topic messaging.events.v1 < "$SCR/ns-out/events.jsonl" 2>/dev/null
sleep 4; docker pause "$PG" >/dev/null; stop_timed; docker unpause "$PG" >/dev/null
