#!/usr/bin/env bash
# cargo audit, with the lock-file-only advisory exceptions in .cargo/audit.toml re-verified:
# an ignored advisory is only acceptable while its crate is NOT in the real build graph.
#
#   BLISS_RUN='tools/dev/audit.sh' tools/dev/cargo.sh        # inside the toolchain container
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
for crate in rsa libsqlite3-sys sqlx-mysql sqlx-sqlite; do
  # `cargo tree -i` prints "nothing to print" (and no tree) when the crate is not in the graph.
  if ! cargo tree --workspace --all-features --target all -i "$crate" 2>&1 | grep -q 'nothing to print'; then
    echo "FAIL: '$crate' is now in the build graph, so its ignored advisory is a REAL exposure:" >&2
    cargo tree --workspace --all-features --target all -i "$crate" >&2 || true
    exit 1
  fi
done
# chrono (RUSTSEC-2026-0543, unmaintained) IS in the build graph and is ignored on one condition:
# its only direct dependents are telemetry-svc and integrations-svc (owner decision D-C1; rskafka left the workspace with the rdkafka
# switch, D-10). Anything new that starts using it must be looked at.
dependents="$(cargo tree --workspace --all-features --target all -i chrono -e normal --depth 1 2>/dev/null | grep -E '^[|` ]*[├└]' | sed -E 's/^[^a-zA-Z]*([a-zA-Z0-9_-]+) .*/\1/' | sort -u | tr '\n' ' ')"
if [ "$dependents" != "integrations-svc telemetry-svc " ]; then
  echo "FAIL: chrono's direct dependents are now: ${dependents:-<none>} (expected only integrations-svc and telemetry-svc); the RUSTSEC-2026-0543 ignore no longer applies" >&2
  exit 1
fi
echo "ignored advisories apply only to crates absent from the build graph (verified); chrono only via integrations-svc and telemetry-svc (verified)"
cargo audit
