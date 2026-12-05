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
  [ ! -f "$here/Makefile.release" ] || cp "$here/Makefile.release" "$T/"   # included by the Makefile; the parse-only guard tests need it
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

# ── Rust auth-svc guard (Python auth-svc is authoritative for the AEIV subscription lifecycle) ─────────────────────────────────────────────
APPR=docs/migration/rust/RUST_AUTH_SVC_PARITY_APPROVAL.txt
mk; sed -i 's/^RUST_DEFAULT_SERVICES.*/& auth-svc/' "$T/Makefile"; expect "auth-svc as a Rust default without parity approval fails" 1 "records no parity approval" X=1
mk; sed -i '/^RUST_BLOCKED_SERVICES/d' "$T/Makefile"; expect "removing the guard variable fails" 1 "lost the Rust auth-svc guard" X=1
mk; sed -i 's/RUST AUTH-SVC GUARD/XX/g' "$T/Makefile"; expect "removing the guard messages fails" 1 "lost one of the two" X=1
expect_make() {  # name, want_exit, want_substring, [make args...]  -- parse-only (`help` target, -n): never runs a deploy
  local name="$1" want="$2" sub="$3"; shift 3
  local out rc; out="$(cd "$T" && make -n --no-print-directory help "$@" 2>&1)"; rc=$?
  local ok=1; [ "$rc" = "$want" ] || ok=0
  [ -z "$sub" ] || grep -qF -- "$sub" <<<"$out" || ok=0
  if [ "$ok" = 1 ]; then pass=$((pass+1)); echo "ok   - $name"; else failn=$((failn+1)); echo "FAIL - $name (exit $rc, wanted $want, substring '$sub')"; echo "$out" | sed 's/^/       /'; fi
  rm -rf "$T"
}
mk; expect_make "make refuses RUST_SERVICES=auth-svc" 2 "RUST AUTH-SVC GUARD" RUST_SERVICES=auth-svc
mk; expect_make "make refuses a set that includes auth-svc" 2 "RUST AUTH-SVC GUARD" "RUST_SERVICES=doc-converter auth-svc"
mk; mkdir -p "$T/.deploy"; echo "doc-converter auth-svc" > "$T/.deploy/rust-active"; expect_make "make refuses when the rust-active state names auth-svc" 2 "RUST AUTH-SVC GUARD"
mk; sed -i 's/^RUST_DEFAULT_SERVICES.*/& auth-svc/' "$T/Makefile"; expect_make "make refuses auth-svc as a default" 2 "RUST AUTH-SVC GUARD"
mk; expect_make "make accepts the default Rust set" 0 ""
mk; expect_make "make accepts RUST_SERVICES=none" 0 "" RUST_SERVICES=none
mk; printf 'Approved-By: someone\n' > "$T/$APPR"; expect_make "an approval without a parity report still refuses" 2 "RUST AUTH-SVC GUARD" RUST_SERVICES=auth-svc
mk; printf 'Approved-By:\nParity-Report:\n' > "$T/$APPR"; expect_make "an approval with empty values still refuses" 2 "RUST AUTH-SVC GUARD" RUST_SERVICES=auth-svc
mk; printf 'Approved-By: a named reviewer\nParity-Report: docs/migration/rust/some-parity-report.md\n' > "$T/$APPR"; expect_make "a complete approval record lifts the guard" 0 "" RUST_SERVICES=auth-svc
echo "$pass passed, $failn failed"; [ "$failn" = 0 ]
