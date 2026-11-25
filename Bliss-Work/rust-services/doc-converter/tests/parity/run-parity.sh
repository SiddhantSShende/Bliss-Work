#!/usr/bin/env bash
# Reproduce the doc-converter parity evidence, end to end, in an ISOLATED stack.
#
#   doc-converter/tests/parity/run-parity.sh [options]
#
#   --image dev|parity-legacy-lo   Rust image under test (default parity-legacy-lo):
#                                    parity-legacy-lo  Rust binary on the EXACT LibreOffice of the
#                                                      legacy image (isolates the port from package drift)
#                                    dev               production-style image (current Debian packages)
#   --mode live|golden             live: diff against a running legacy service (default)
#                                  golden: diff against the committed Python goldens
#   --capture-golden               first (re)capture goldens from fresh legacy instances
#   --control                      diff legacy against a 2nd legacy instance (harness noise floor)
#   --scenarios-dir NAME           scenario directory under tests/parity (default scenarios;
#                                  `scenarios-large` after `gen_parity_assets.py --large`, live mode only)
#   --keep                         leave the stack running afterwards
#
# Safety: the stack is its own compose project on an `internal: true` network with no
# published ports; it cannot reach, or be reached from, the production containers.
# Every container it starts carries the label bliss.rust.parity=1 and is removed on exit.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../../.."            # rust-services/
RS="$PWD"; PROJECT_ROOT="$(cd .. && pwd)"
IMAGE_TAG=parity-legacy-lo; MODE=live; CAPTURE=0; CONTROL=0; KEEP=0; SCEN=scenarios
while [ $# -gt 0 ]; do case "$1" in
  --image) IMAGE_TAG="$2"; shift 2;; --mode) MODE="$2"; shift 2;;
  --capture-golden) CAPTURE=1; shift;; --control) CONTROL=1; shift;; --keep) KEEP=1; shift;;
  --scenarios-dir) SCEN="$2"; shift 2;;
  *) echo "unknown option $1" >&2; exit 2;; esac; done

export LEGACY_IMAGE="${LEGACY_IMAGE:-task-board/doc-converter:63ecf26b}"
export RUST_IMAGE="bliss/doc-converter-rust:${IMAGE_TAG}"
COMPOSE=(docker compose -f doc-converter/tests/parity/docker-compose.parity.yml)
NET=bliss-rust-parity-doc-converter_parity
OUT=".parity-out/${MODE}-${IMAGE_TAG}-${SCEN}"; [ "$CONTROL" = 1 ] && OUT=".parity-out/control"
GOLDEN=doc-converter/tests/parity/golden/python
LEGACY_LABEL="python-doc-converter@${LEGACY_IMAGE} ($(docker inspect -f '{{.Id}}' "$LEGACY_IMAGE" | cut -c8-19))"
cleanup() { [ "$KEEP" = 1 ] || "${COMPOSE[@]}" --profile control down --remove-orphans >/dev/null 2>&1 || true; }
trap cleanup EXIT

echo "== build tools"; tools/dev/cargo.sh build -p parity-runner -p golden-capture 2>&1 | tail -1
if [ "$CONTROL" = 0 ]; then
  echo "== build image $RUST_IMAGE"
  ARGS=(-f rust-services/doc-converter/Dockerfile -t "$RUST_IMAGE")
  [ "$IMAGE_TAG" = parity-legacy-lo ] && ARGS+=(--build-arg "RUNTIME_BASE=$LEGACY_IMAGE")
  (cd "$PROJECT_ROOT" && nice -n 15 docker build -q "${ARGS[@]}" .) | tail -1
fi

fresh() {   # recreate every instance so metrics counters start at zero
  "${COMPOSE[@]}" --profile control down --remove-orphans >/dev/null 2>&1 || true
  "${COMPOSE[@]}" --profile control up -d "$@" 2>&1 | grep -iE 'error' || true
  for svc in "$@"; do
    for _ in $(seq 1 40); do
      [ "$(docker inspect -f '{{.State.Health.Status}}' "bliss-rust-parity-doc-converter-${svc}-1" 2>/dev/null)" = healthy ] && continue 2
      sleep 2
    done
    echo "instance $svc did not become healthy" >&2; return 1
  done
}
runner() { BLISS_DOCKER_NET="$NET" BLISS_RUN="$1" tools/dev/cargo.sh; }
LEGACY_SVCS=(legacy-default legacy-tiny-output legacy-short-timeout legacy-one-slot)
RUST_SVCS=(rust-default rust-tiny-output rust-short-timeout rust-one-slot)

if [ "$CAPTURE" = 1 ]; then
  echo "== capture goldens from fresh legacy instances"; fresh "${LEGACY_SVCS[@]}"
  rm -rf "$GOLDEN"
  for p in default tiny-output short-timeout one-slot; do
    runner "target/debug/golden-capture run --scenarios doc-converter/tests/parity/scenarios --base-url http://legacy-$p:9000 --implementation '$LEGACY_LABEL' --profile $p --out $GOLDEN" 2>&1 | grep -E 'skipped|error' || true
  done
  python3 -I - <<'EOF'
import base64, json   # keep two reference excerpts that unit tests embed
g = "doc-converter/tests/parity/golden/"
def body(n): return base64.b64decode(json.load(open(g + "python/" + n + ".json"))["response"]["body"]["b64"])
open(g + "python-metrics.txt", "wb").write(body("990_metrics"))
open(g + "python-501.html", "wb").write(body("018_put_convert"))
EOF
fi

rm -rf "$OUT"
if [ "$CONTROL" = 1 ]; then
  echo "== control: legacy vs a second legacy instance"
  fresh legacy-default legacy-control legacy-tiny-output legacy-short-timeout legacy-one-slot
  CFG=doc-converter/tests/parity/parity.control.json; EXTRA=""
else
  echo "== fresh instances"; fresh "${LEGACY_SVCS[@]}" "${RUST_SVCS[@]}"
  CFG=doc-converter/tests/parity/parity.json; EXTRA=""
  [ "$MODE" = golden ] && EXTRA="--legacy-golden $GOLDEN"
fi
echo "== parity ($MODE, $IMAGE_TAG) -> $OUT"
set +e
runner "target/debug/parity-runner --scenarios doc-converter/tests/parity/$SCEN --config $CFG --out $OUT $EXTRA" > "$OUT.txt" 2>&1
rc=$?
set -e
grep -E '^\[(FAIL|ERROR)|^\[PASS \(' "$OUT.txt" || true
tail -1 "$OUT.txt"
exit $rc
