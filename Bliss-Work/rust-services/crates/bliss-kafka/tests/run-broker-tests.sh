#!/usr/bin/env bash
# Run tests/broker.rs against a REAL, throwaway Kafka 3.9 broker (single-node KRaft) that has a
# PLAINTEXT listener and a SASL_PLAINTEXT listener (PLAIN, SCRAM-SHA-256, SCRAM-SHA-512). The
# broker lives on a private --internal network in labelled containers; nothing here touches a
# production container.
#
#   KAFKA_IMAGE=apache/kafka:3.9.0 crates/bliss-kafka/tests/run-broker-tests.sh
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../../.." && pwd)"
KAFKA_IMAGE="${KAFKA_IMAGE:-apache/kafka:3.9.0}"
NET="bk-test-net-$$"; NAME="bk-test-kafka-$$"; LABEL="bliss.rust.parity=1"
cleanup() { docker rm -f "$NAME" >/dev/null 2>&1 || true; docker network rm "$NET" >/dev/null 2>&1 || true; }
trap cleanup EXIT

docker network create --internal --label "$LABEL" "$NET" >/dev/null
docker run -d --name "$NAME" --network "$NET" --network-alias bk-kafka --label "$LABEL" --memory 1g --cpus 1 --pids-limit 512 \
  -e KAFKA_NODE_ID=1 -e KAFKA_PROCESS_ROLES=broker,controller \
  -e KAFKA_LISTENERS=PLAINTEXT://:9092,SASL://:9094,CONTROLLER://:9093 \
  -e KAFKA_ADVERTISED_LISTENERS=PLAINTEXT://bk-kafka:9092,SASL://bk-kafka:9094 \
  -e KAFKA_CONTROLLER_LISTENER_NAMES=CONTROLLER \
  -e KAFKA_LISTENER_SECURITY_PROTOCOL_MAP=CONTROLLER:PLAINTEXT,PLAINTEXT:PLAINTEXT,SASL:SASL_PLAINTEXT \
  -e KAFKA_CONTROLLER_QUORUM_VOTERS=1@bk-kafka:9093 -e KAFKA_INTER_BROKER_LISTENER_NAME=PLAINTEXT \
  -e KAFKA_SASL_ENABLED_MECHANISMS=PLAIN,SCRAM-SHA-256,SCRAM-SHA-512 \
  -e KAFKA_OPTS=-Djava.security.auth.login.config=/etc/kafka/jaas.conf -v "$here/kafka-jaas.conf:/etc/kafka/jaas.conf:ro" \
  -e KAFKA_OFFSETS_TOPIC_REPLICATION_FACTOR=1 -e KAFKA_TRANSACTION_STATE_LOG_REPLICATION_FACTOR=1 -e KAFKA_TRANSACTION_STATE_LOG_MIN_ISR=1 \
  -e KAFKA_GROUP_INITIAL_REBALANCE_DELAY_MS=0 -e KAFKA_AUTO_CREATE_TOPICS_ENABLE=false -e KAFKA_HEAP_OPTS="-Xmx512m -Xms256m" \
  "$KAFKA_IMAGE" >/dev/null
K="docker exec $NAME /opt/kafka/bin"
for i in $(seq 1 60); do $K/kafka-topics.sh --bootstrap-server localhost:9092 --list >/dev/null 2>&1 && break; sleep 1; done
$K/kafka-topics.sh --bootstrap-server localhost:9092 --list >/dev/null 2>&1 || { echo "kafka did not become ready"; docker logs "$NAME" | tail -30; exit 1; }
$K/kafka-topics.sh --bootstrap-server localhost:9092 --create --topic bk-test --partitions 6 --replication-factor 1 >/dev/null
for u in "bob:SCRAM-SHA-256=[password=bob-secret]" "carol:SCRAM-SHA-512=[password=carol-secret]"; do
  $K/kafka-configs.sh --bootstrap-server localhost:9092 --alter --add-config "${u#*:}" --entity-type users --entity-name "${u%%:*}" >/dev/null
done
echo "== broker ready: topic bk-test (6 partitions), SASL users alice (PLAIN), bob (SCRAM-256), carol (SCRAM-512)"

cd "$root"
# Build on the default network first (a cold cache needs the registry); the test run below is on an
# --internal network with no internet, so it runs offline against what was just fetched.
BLISS_RUST_CPUS="${BLISS_RUST_CPUS:-4}" BLISS_RUST_MEM="${BLISS_RUST_MEM:-6g}" BLISS_EXTRA_ENV="CARGO_BUILD_JOBS=3" \
BLISS_RUN='cargo test -p bliss-kafka --test broker --locked --no-run 2>&1 | tail -n 2' tools/dev/cargo.sh
BLISS_RUST_CPUS="${BLISS_RUST_CPUS:-4}" BLISS_RUST_MEM="${BLISS_RUST_MEM:-6g}" BLISS_DOCKER_NET="$NET" \
BLISS_EXTRA_ENV="CARGO_BUILD_JOBS=3 CARGO_NET_OFFLINE=true BLISS_TEST_KAFKA=bk-kafka:9092 BLISS_TEST_KAFKA_SASL=bk-kafka:9094 BLISS_TEST_TOPIC=bk-test" \
BLISS_RUN='cargo test -p bliss-kafka --test broker --locked -- --ignored --test-threads=1' tools/dev/cargo.sh
