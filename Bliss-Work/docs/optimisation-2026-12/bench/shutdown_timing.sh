#!/usr/bin/env bash
# Measure ws-gateway's SIGTERM sequence in an isolated stack (internal Docker network, disposable Redis + single-node Kafka).
# usage: shutdown_timing.sh [sizes, e.g. 100,1000,5000]   env: MIN_AVAIL_KB (default 10485760)
set -Eeuo pipefail
SIZES="${1:-100,1000,5000}"
REPO=/home/blisswork/projects/Bliss-Work/Bliss-Work
IMG=golang:1.26-alpine@sha256:3ad57304ad93bbec8548a0437ad9e06a455660655d9af011d58b993f6f615648
avail=$(awk '/MemAvailable/ {print $2}' /proc/meminfo); [ "$avail" -ge "${MIN_AVAIL_KB:-10485760}" ] || { echo "low memory: $avail kB" >&2; exit 75; }
ID=bw-shut-$$; NET=$ID-net; RD=$ID-redis; KF=$ID-kafka
cleanup() { docker rm -f -v "$RD" "$KF" >/dev/null 2>&1 || true; docker network rm "$NET" >/dev/null 2>&1 || true; }
trap cleanup EXIT INT TERM
docker network create --internal "$NET" >/dev/null
docker run -d --name "$RD" --network "$NET" redis:7.4-alpine --save "" --appendonly no >/dev/null
docker run -d --name "$KF" --network "$NET" \
  -e KAFKA_NODE_ID=1 -e KAFKA_PROCESS_ROLES=broker,controller \
  -e KAFKA_LISTENERS=PLAINTEXT://:9092,CONTROLLER://:9093 -e KAFKA_ADVERTISED_LISTENERS=PLAINTEXT://$KF:9092 \
  -e KAFKA_CONTROLLER_LISTENER_NAMES=CONTROLLER -e KAFKA_LISTENER_SECURITY_PROTOCOL_MAP=CONTROLLER:PLAINTEXT,PLAINTEXT:PLAINTEXT \
  -e KAFKA_CONTROLLER_QUORUM_VOTERS=1@localhost:9093 -e KAFKA_INTER_BROKER_LISTENER_NAME=PLAINTEXT \
  -e KAFKA_OFFSETS_TOPIC_REPLICATION_FACTOR=1 -e KAFKA_TRANSACTION_STATE_LOG_REPLICATION_FACTOR=1 -e KAFKA_TRANSACTION_STATE_LOG_MIN_ISR=1 \
  -e KAFKA_GROUP_INITIAL_REBALANCE_DELAY_MS=0 -e KAFKA_AUTO_CREATE_TOPICS_ENABLE=false \
  apache/kafka:3.9.0 >/dev/null
for i in $(seq 1 90); do
  docker exec "$KF" /opt/kafka/bin/kafka-broker-api-versions.sh --bootstrap-server localhost:9092 >/dev/null 2>&1 && break
  sleep 1; [ "$i" = 90 ] && { echo "kafka not ready" >&2; docker logs "$KF" 2>&1 | tail -5; exit 1; }
done
echo "stack ready (kafka up after ${i}s)"
docker run --rm --network "$NET" --ulimit nofile=262144:262144 \
  -v "$REPO":/repo:ro -v bw-ws-gm:/go/pkg/mod \
  -e GOFLAGS=-buildvcs=false -e GOCACHE=/tmp/gocache -e GOPROXY=off --tmpfs /tmp:rw,exec,size=3g \
  -e WS_GATEWAY_TEST_KAFKA_BROKERS="$KF:9092" -e WS_GATEWAY_TEST_REDIS_URL="redis://$RD:6379/0" \
  -e WS_GATEWAY_SHUTDOWN_TIMING=1 -e WS_GATEWAY_SHUTDOWN_TIMING_SIZES="$SIZES" \
  -w /repo/services/ws-gateway "$IMG" go test -count=1 -timeout 15m -run TestShutdownTiming -v ./internal/server/
