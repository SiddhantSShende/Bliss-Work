#!/usr/bin/env bash
# Like-for-like performance comparison, legacy (Python) vs Rust, on the isolated parity stack.
# Same container limits (2 CPUs, 1280 MB), same traffic (tools/loadgen), same LibreOffice
# (the Rust image is the `parity-legacy-lo` build). One implementation runs at a time.
#
#   doc-converter/tests/parity/bench.sh > .parity-out/bench.json
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../../.."
export LEGACY_IMAGE="${LEGACY_IMAGE:-task-board/doc-converter:63ecf26b}" RUST_IMAGE="bliss/doc-converter-rust:${TAG:-parity-legacy-lo}"
COMPOSE=(docker compose -f doc-converter/tests/parity/docker-compose.parity.yml)
NET=bliss-rust-parity-doc-converter_parity
SCRATCH="$(mktemp -d)"; trap '"${COMPOSE[@]}" down --remove-orphans >/dev/null 2>&1 || true; rm -rf "$SCRATCH"' EXIT
FX=/work/doc-converter/tests/fixtures
# The client is a RELEASE build: it must not be the bottleneck.
load() { BLISS_DOCKER_NET="$NET" BLISS_RUN="target/release/loadgen $*" tools/dev/cargo.sh; }

mem_mib() {   # "28.4MiB" -> 28.4
  python3 -I -c 'import sys,re
v=sys.stdin.read().split()[0]; n=float(re.match(r"[0-9.]+",v).group()); u=v[len(re.match(r"[0-9.]+",v).group()):]
print(round(n*{"B":1/1048576,"KiB":1/1024,"MiB":1,"GiB":1024}[u],1))'
}
stat_mem() { docker stats --no-stream --format '{{.MemUsage}}' "$1" | mem_mib; }

"${COMPOSE[@]}" down --remove-orphans >/dev/null 2>&1 || true
echo "{"; first=1
for impl in legacy rust; do
  svc="$impl-default"; ctr="bliss-rust-parity-doc-converter-$svc-1"
  "${COMPOSE[@]}" down --remove-orphans >/dev/null 2>&1 || true
  t0=$(date +%s.%N); "${COMPOSE[@]}" up -d "$svc" >/dev/null 2>&1
  until [ "$(docker inspect -f '{{.State.Health.Status}}' "$ctr" 2>/dev/null)" = healthy ]; do sleep 0.2; done
  t1=$(date +%s.%N); sleep 3
  idle=$(stat_mem "$ctr")
  ( while :; do stat_mem "$ctr" >> "$SCRATCH/mem.$impl"; sleep 0.3; done ) & sampler=$!
  url="http://$svc:9000"
  a=$(load --url "$url" --target /healthz --connections 32 --duration 8)
  b=$(load --url "$url" --method POST --target "'/convert?kind=docx'" --body-file /work/doc-converter/tests/parity/fixtures-generated/exe.bin --connections 32 --duration 8)
  c=$(load --url "$url" --method POST --target "'/convert?kind=docx'" --body-file $FX/fixture.docx --connections 2 --duration 15)
  d=$(load --url "$url" --method POST --target "'/convert?kind=xlsx'" --body-file $FX/fixture.xlsx --connections 2 --duration 15)
  kill $sampler 2>/dev/null || true; wait $sampler 2>/dev/null || true
  peak=$(sort -n "$SCRATCH/mem.$impl" | tail -1); after=$(stat_mem "$ctr")
  [ $first = 1 ] || echo ","; first=0
  printf '"%s": {"start_to_healthy_s": %.1f, "mem_idle_mib": %s, "mem_peak_mib": %s, "mem_after_mib": %s,\n  "healthz_32conn": %s,\n  "overload_32conn": %s,\n  "convert_docx_2conn": %s,\n  "convert_xlsx_2conn": %s}' \
    "$impl" "$(echo "$t1 - $t0" | bc)" "$idle" "$peak" "$after" "$a" "$b" "$c" "$d"
done
echo; echo "}"
