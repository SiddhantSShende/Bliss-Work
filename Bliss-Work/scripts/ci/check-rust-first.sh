#!/usr/bin/env bash
# Rust-first policy check (no docker, no network, no secrets): every application service built from
# services/<name>/Dockerfile in docker-compose.prod.yml must either
#   (a) be in RUST_DEFAULT_SERVICES (Makefile) with docker-compose.rust.d/<name>.yml and rust-services/<name>/Dockerfile, or
#   (b) be listed, with a reason and an unexpired review date, in docs/migration/rust/RUST_APPROVED_EXCEPTIONS.txt.
# It also rejects stale entries (an exception for a service that no longer exists, or that has since become a default).
#   scripts/ci/check-rust-first.sh [ROOT]        ROOT defaults to the Bliss-Work directory
set -euo pipefail
root="${1:-$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)}"
cd "$root"
compose=docker-compose.prod.yml
exc=docs/migration/rust/RUST_APPROVED_EXCEPTIONS.txt
today="${CHECK_TODAY:-$(date -u +%F)}"
fail=0; err() { echo "FAIL: $*" >&2; fail=1; }

defaults=" $(sed -n 's/^RUST_DEFAULT_SERVICES[[:space:]]*:=[[:space:]]*//p' Makefile | head -1) "
[ "$defaults" != "  " ] || err "RUST_DEFAULT_SERVICES not found in Makefile"

# Rust auth-svc guard: Python auth-svc is authoritative for the AEIV subscription lifecycle; Rust must not become an active target
# until docs/migration/rust/RUST_AUTH_SVC_PARITY_APPROVAL.txt records independent parity approval (Approved-By + Parity-Report lines).
approval=docs/migration/rust/RUST_AUTH_SVC_PARITY_APPROVAL.txt
approved=0
if [ -f "$approval" ] && grep -qE '^Approved-By:[[:space:]]*[^[:space:]]' "$approval" && grep -qE '^Parity-Report:[[:space:]]*[^[:space:]]' "$approval"; then approved=1; fi
grep -qE '^RUST_BLOCKED_SERVICES[[:space:]]*:=.*auth-svc' Makefile || err "Makefile lost the Rust auth-svc guard: RUST_BLOCKED_SERVICES must name auth-svc"
[ "$(grep -c 'RUST AUTH-SVC GUARD' Makefile)" -ge 2 ] || err "Makefile lost one of the two Rust auth-svc guard checks (parse-time \$(error) and deploy-time rust_apply_args)"
if [ "$approved" = 0 ] && [[ "$defaults" == *" auth-svc "* ]]; then err "auth-svc is a Rust default but $approval records no parity approval"; fi

mapfile -t dirs < <(grep -oE 'dockerfile:[[:space:]]*services/[a-z0-9-]+/Dockerfile' "$compose" | sed -E 's#.*services/([a-z0-9-]+)/Dockerfile#\1#' | sort -u)
[ "${#dirs[@]}" -gt 0 ] || err "no services/<name>/Dockerfile build found in $compose"

declare -A exc_line
if [ -f "$exc" ]; then
  while IFS= read -r line; do
    [[ "$line" =~ ^[[:space:]]*(#|$) ]] && continue
    IFS='|' read -r name reason ref review <<<"$line"
    name="$(echo "$name" | xargs)"; reason="$(echo "$reason" | xargs)"; ref="$(echo "$ref" | xargs)"; review="$(echo "$review" | xargs)"
    [ -n "$name" ] && [ -n "$reason" ] && [ -n "$ref" ] || { err "$exc: malformed line (need: service | reason | reference | review-by): $line"; continue; }
    [[ "$review" =~ ^[0-9]{4}-[0-9]{2}-[0-9]{2}$ ]] || { err "$exc: '$name' has no valid review-by date"; continue; }
    [[ "$review" < "$today" ]] && err "exception for '$name' expired on $review: migrate it or renew the decision"
    exc_line[$name]=1
  done < "$exc"
else
  err "$exc is missing"
fi

for d in "${dirs[@]}"; do
  if [[ "$defaults" == *" $d "* ]]; then
    [ -f "docker-compose.rust.d/$d.yml" ] || err "$d is a Rust default but docker-compose.rust.d/$d.yml is missing"
    [ -f "rust-services/$d/Dockerfile" ] || err "$d is a Rust default but rust-services/$d/Dockerfile is missing"
    [ -z "${exc_line[$d]:-}" ] || err "$d is a Rust default AND listed as an exception: remove the stale exception"
  elif [ -n "${exc_line[$d]:-}" ]; then
    echo "exception: $d (approved, see $exc)"
  else
    err "$d is built from services/$d/Dockerfile but is neither a Rust default nor an approved exception"
  fi
done
for n in "${!exc_line[@]}"; do
  printf '%s\n' "${dirs[@]}" | grep -qx "$n" || err "exception '$n' is not a service in $compose (stale entry)"
done
for d in $defaults; do
  printf '%s\n' "${dirs[@]}" | grep -qx "$d" || err "RUST_DEFAULT_SERVICES names '$d' which is not built from services/$d/Dockerfile in $compose"
done
[ "$fail" = 0 ] && echo "rust-first policy OK: ${#dirs[@]} services, $(($(echo $defaults | wc -w))) Rust defaults, ${#exc_line[@]} approved exceptions"
exit "$fail"
