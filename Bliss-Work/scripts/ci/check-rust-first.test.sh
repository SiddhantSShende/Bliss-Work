#!/usr/bin/env bash
# Local tests for scripts/ci/check-rust-first.sh (no docker, no network). Each case builds a throwaway copy of the inputs the policy reads and
# asserts the exit code and the message. Run: bash scripts/ci/check-rust-first.test.sh
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
policy="$here/scripts/ci/check-rust-first.sh"
pass=0; failn=0
mk() {  # fresh fixture root
  T="$(mktemp -d)"; mkdir -p "$T/docs/migration/rust" "$T/docker-compose.rust.d" "$T/rust-services"
  cp "$here/Makefile" "$here/docker-compose.prod.yml" "$T/"
  cp -r "$here/docker-compose.rust.d/." "$T/docker-compose.rust.d/"
  for d in "$here"/rust-services/*/Dockerfile; do mkdir -p "$T/rust-services/$(basename "$(dirname "$d")")"; : > "$T/rust-services/$(basename "$(dirname "$d")")/Dockerfile"; done
  cp "$here/docs/migration/rust/RUST_APPROVED_EXCEPTIONS.txt" "$T/docs/migration/rust/"
}
expect() {  # name, want_exit(0|1), want_substring, [env...]
  local name="$1" want="$2" sub="$3"; shift 3
  local out rc; out="$(env "$@" bash "$policy" "$T" 2>&1)"; rc=$?
  local ok=1; [ "$rc" = "$want" ] || ok=0
  [ -z "$sub" ] || grep -qF -- "$sub" <<<"$out" || ok=0
  if [ "$ok" = 1 ]; then pass=$((pass+1)); echo "ok   - $name"; else failn=$((failn+1)); echo "FAIL - $name (exit $rc, wanted $want, substring '$sub')"; echo "$out" | sed 's/^/       /'; fi
  rm -rf "$T"
}
EXC=docs/migration/rust/RUST_APPROVED_EXCEPTIONS.txt

mk; expect "real tree passes" 0 "rust-first policy OK" X=1
mk; expect "expired exception fails" 1 "expired on" CHECK_TODAY=2027-02-01
mk; sed -i '/^graph-gw/d' "$T/$EXC"; expect "service with no default and no exception fails" 1 "graph-gw is built from services/graph-gw/Dockerfile but is neither"  X=1
mk; rm "$T/docker-compose.rust.d/sticky-svc.yml"; expect "Rust default without overlay fails" 1 "docker-compose.rust.d/sticky-svc.yml is missing" X=1
mk; rm "$T/rust-services/sticky-svc/Dockerfile"; expect "Rust default without Rust Dockerfile fails" 1 "rust-services/sticky-svc/Dockerfile is missing" X=1
mk; echo "messaging-svc | reason only" >> "$T/$EXC"; expect "malformed exception line fails" 1 "malformed line" X=1
mk; sed -i 's/ | 2026-12-31$/ | soon/' "$T/$EXC"; expect "exception without a valid review date fails" 1 "no valid review-by date" X=1
mk; echo "ghost-svc | nothing | none | 2026-12-31" >> "$T/$EXC"; expect "stale exception for a non-existent service fails" 1 "ghost-svc' is not a service" X=1
mk; echo "sticky-svc | already Rust | none | 2026-12-31" >> "$T/$EXC"; expect "default that is also an exception fails" 1 "Rust default AND listed as an exception" X=1
mk; rm "$T/$EXC"; expect "missing exceptions file fails" 1 "is missing" X=1
mk; sed -i 's/^RUST_DEFAULT_SERVICES.*/RUST_DEFAULT_SERVICES := doc-converter ghost-svc/' "$T/Makefile"; expect "default naming a non-service fails" 1 "ghost-svc' which is not built" X=1
echo "$pass passed, $failn failed"; [ "$failn" = 0 ]
