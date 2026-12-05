#!/usr/bin/env bash
# Throwaway Postgres 17 + Redis 7.4 + Kafka 3.9 for the #[ignore]d integration tests.
#
#   tools/dev/itest-infra.sh up        start (idempotent); prints the env the tests read
#   tools/dev/itest-infra.sh env       print the env again (needs `up` first)
#   tools/dev/itest-infra.sh test ARGS run `cargo test ARGS` inside the toolchain container on the
#                                      infra network with that env (e.g.: test -p auth-svc -- --ignored)
#   tools/dev/itest-infra.sh down      remove everything this script created
#
# Isolation (production runs on this host): its own docker network with NO route out (--internal),
# no published ports, no volumes (Postgres/Kafka data on tmpfs, Redis unpersisted), capped CPU/memory,
# random credentials generated per `up`, every object labelled bliss.rust.itest=1 and named bliss-itest-*.
# It never reads .env.prod, never joins the production network and never touches a production volume;
# `down` only removes objects carrying that label.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."   # rust-services/
NET=bliss-itest-net; PG=bliss-itest-pg; RD=bliss-itest-redis; KF=bliss-itest-kafka
LABEL=bliss.rust.itest=1
STATE="${XDG_CACHE_HOME:-$HOME/.cache}/bliss-itest.env"

down() {
  docker rm -f $PG $RD $KF >/dev/null 2>&1 || true
  docker network rm $NET >/dev/null 2>&1 || true
  rm -f "$STATE"
}

up() {
  if docker inspect $PG >/dev/null 2>&1 && [ -f "$STATE" ]; then echo "already up" >&2; cat "$STATE"; return 0; fi
  down
  local pw; pw() { head -c 18 /dev/urandom | base64 | tr -dc 'A-Za-z0-9'; }
  local ADMIN_PW APP_PW BYP_PW; ADMIN_PW=$(pw); APP_PW=$(pw); BYP_PW=$(pw)
  docker network create --internal --label $LABEL $NET >/dev/null
  docker run -d --name $PG --network $NET --label $LABEL --memory 1g --cpus 2 --pids-limit 256 --cap-drop ALL \
    --cap-add CHOWN --cap-add SETUID --cap-add SETGID --cap-add FOWNER --cap-add DAC_OVERRIDE --security-opt no-new-privileges \
    --tmpfs /var/lib/postgresql/data:size=1g -e POSTGRES_PASSWORD="$ADMIN_PW" postgres:17-alpine \
    -c fsync=off -c synchronous_commit=off -c full_page_writes=off -c shared_buffers=128MB -c max_connections=200 >/dev/null
  # redis:7.4-alpine's entrypoint drops from root to the redis user with
  # setresuid/setresgid. Keep the test container capability-minimal while
  # granting only the two transitions that this pinned image requires.
  docker run -d --name $RD --network $NET --label $LABEL --memory 256m --cpus 1 --pids-limit 128 --cap-drop ALL \
    --cap-add SETUID --cap-add SETGID \
    --security-opt no-new-privileges redis:7.4-alpine redis-server --save "" --appendonly no >/dev/null
  docker run -d --name $KF --network $NET --label $LABEL --memory 1g --cpus 2 --pids-limit 512 --cap-drop ALL \
    --security-opt no-new-privileges --tmpfs /tmp:size=512m \
    -e KAFKA_NODE_ID=1 -e KAFKA_PROCESS_ROLES=broker,controller \
    -e KAFKA_LISTENERS=PLAINTEXT://:9092,CONTROLLER://:9093 \
    -e KAFKA_ADVERTISED_LISTENERS=PLAINTEXT://$KF:9092 \
    -e KAFKA_CONTROLLER_LISTENER_NAMES=CONTROLLER \
    -e KAFKA_LISTENER_SECURITY_PROTOCOL_MAP=CONTROLLER:PLAINTEXT,PLAINTEXT:PLAINTEXT \
    -e KAFKA_CONTROLLER_QUORUM_VOTERS=1@localhost:9093 \
    -e KAFKA_OFFSETS_TOPIC_REPLICATION_FACTOR=1 -e KAFKA_TRANSACTION_STATE_LOG_REPLICATION_FACTOR=1 \
    -e KAFKA_TRANSACTION_STATE_LOG_MIN_ISR=1 -e KAFKA_AUTO_CREATE_TOPICS_ENABLE=true \
    -e KAFKA_LOG_DIRS=/tmp/kraft-logs -e KAFKA_HEAP_OPTS="-Xmx512m -Xms256m" \
    apache/kafka:3.9.0 >/dev/null
  for _ in $(seq 1 60); do docker exec $PG pg_isready -U postgres >/dev/null 2>&1 && break; sleep 1; done
  docker exec $PG pg_isready -U postgres >/dev/null
  # Same role model as run-db-tests.sh: the service role is NOT a superuser and does NOT bypass RLS.
  docker exec -i $PG psql -v ON_ERROR_STOP=1 -U postgres -q <<SQL
CREATE ROLE bliss_app    LOGIN PASSWORD '$APP_PW' NOSUPERUSER NOBYPASSRLS CREATEDB;
CREATE ROLE bliss_bypass LOGIN PASSWORD '$BYP_PW' NOSUPERUSER BYPASSRLS;
SQL
  for _ in $(seq 1 60); do docker exec $RD redis-cli ping 2>/dev/null | grep -q PONG && break; sleep 1; done
  for _ in $(seq 1 90); do
    docker exec $KF /opt/kafka/bin/kafka-broker-api-versions.sh --bootstrap-server localhost:9092 >/dev/null 2>&1 && break; sleep 2
  done
  docker exec $KF /opt/kafka/bin/kafka-broker-api-versions.sh --bootstrap-server localhost:9092 >/dev/null 2>&1 \
    || { echo "kafka did not become ready" >&2; docker logs --tail 20 $KF >&2; exit 1; }
  umask 077
  cat > "$STATE" <<ENV
BLISS_TEST_PG_HOST=$PG
BLISS_TEST_ADMIN_PW=$ADMIN_PW
BLISS_TEST_APP_PW=$APP_PW
BLISS_TEST_BYPASS_PW=$BYP_PW
BLISS_TEST_REDIS=redis://$RD:6379
REDIS_URL=redis://$RD:6379
BLISS_TEST_KAFKA=$KF:9092
KAFKA_BROKERS=$KF:9092
BLISS_DOCKER_NET=$NET
ENV
  cat "$STATE"
}

case "${1:-}" in
  up)   up ;;
  env)  cat "$STATE" ;;
  down) down ;;
  test)
    shift
    [ -f "$STATE" ] || { echo "run '$0 up' first" >&2; exit 1; }
    # shellcheck disable=SC2046
    export BLISS_DOCKER_NET=$NET
    export BLISS_RUST_CPUS="${BLISS_RUST_CPUS:-4}" BLISS_RUST_MEM="${BLISS_RUST_MEM:-6g}"
    # Build online first (the infra network is internal, so crates cannot be fetched on it).
    BLISS_DOCKER_NET= flock -w 7200 "$HOME/.cache/bliss-cargo.lock" tools/dev/cargo.sh test "$@" --no-run 2>&1 | tail -3
    BLISS_EXTRA_ENV="CARGO_NET_OFFLINE=true $(grep -v '^BLISS_DOCKER_NET' "$STATE" | tr '\n' ' ')" \
      flock -w 7200 "$HOME/.cache/bliss-cargo.lock" tools/dev/cargo.sh test "$@"
    ;;
  *) sed -n 2,14p "$0"; exit 2 ;;
esac
