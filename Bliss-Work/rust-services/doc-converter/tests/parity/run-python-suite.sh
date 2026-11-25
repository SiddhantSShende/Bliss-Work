#!/usr/bin/env bash
# Run the ORIGINAL, UNMODIFIED Python HTTP test suite (services/doc-converter/tests/test_server.py)
# against the Rust service, in the isolated parity stack. The suite is mounted read-only from
# the legacy tree; nothing in it is copied or changed.
#
#   doc-converter/tests/parity/run-python-suite.sh [parity-legacy-lo|dev]
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../../.."
PROJECT_ROOT="$(cd .. && pwd)"
TAG="${1:-parity-legacy-lo}"
export LEGACY_IMAGE="${LEGACY_IMAGE:-task-board/doc-converter:63ecf26b}" RUST_IMAGE="bliss/doc-converter-rust:${TAG}"
COMPOSE=(docker compose -f doc-converter/tests/parity/docker-compose.parity.yml)
trap '"${COMPOSE[@]}" --profile control down --remove-orphans >/dev/null 2>&1 || true' EXIT

"${COMPOSE[@]}" --profile control down --remove-orphans >/dev/null 2>&1 || true
"${COMPOSE[@]}" up -d rust-default rust-tiny-output rust-short-timeout rust-one-slot 2>&1 | grep -iE 'error' || true
for svc in rust-default rust-tiny-output rust-short-timeout rust-one-slot; do
  for _ in $(seq 1 40); do
    [ "$(docker inspect -f '{{.State.Health.Status}}' "bliss-rust-parity-doc-converter-${svc}-1")" = healthy ] && continue 2; sleep 2
  done; echo "$svc not healthy" >&2; exit 1
done

# The legacy image supplies Python 3.13; the legacy tests and the shared fixtures are mounted read-only.
docker run --rm --network bliss-rust-parity-doc-converter_parity --read-only --tmpfs /tmp --cap-drop ALL \
  --memory 512m --pids-limit 128 --entrypoint python \
  -v "$PROJECT_ROOT/services/doc-converter/tests:/app/tests:ro" \
  -v "$PWD/doc-converter/tests/fixtures:/fx:ro" \
  -e FIXTURE_DIR=/fx \
  -e CONVERTER_URL=http://rust-default:9000 \
  -e CONVERTER_TINY_OUTPUT_URL=http://rust-tiny-output:9000 \
  -e CONVERTER_SHORT_TIMEOUT_URL=http://rust-short-timeout:9000 \
  -e CONVERTER_ONE_SLOT_URL=http://rust-one-slot:9000 \
  "$LEGACY_IMAGE" -m unittest tests.test_server -v 2>&1
