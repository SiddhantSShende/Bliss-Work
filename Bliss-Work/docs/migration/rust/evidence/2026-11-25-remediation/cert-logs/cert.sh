#!/usr/bin/env bash
# Independent release build of each service: fresh target dir, one `cargo build -p <pkg> --release --locked` each.
export PATH=$HOME/.cargo/bin:$PATH
export CARGO_TARGET_DIR=/home/blisswork/work/cargo-target-cert CARGO_BUILD_JOBS=8 CARGO_TERM_COLOR=never
R=/home/blisswork/work/rust-migration-wc/Bliss-Work/docs/migration/rust/evidence/2026-11-25-remediation/cert-logs
A=/home/blisswork/work/cert-artifacts
SRC=/home/blisswork/work/rust-migration-wc/Bliss-Work/rust-services
FLOOR_GB=60
cd $SRC
: > $R/results.tsv
( while sleep 10; do a=$(df --output=avail -BG / | tail -1 | tr -dc 0-9); if [ "$a" -lt "$FLOOR_GB" ]; then echo "WATCHDOG avail=${a}G" >> $R/results.tsv; pkill -f "cargo-target-cert"; pkill -u $UID -x cargo; break; fi; done ) &
wd=$!
declare -A BINS=(
 [auth-svc]="auth-svc" [billing-svc]="billing-svc" [doc-converter]="doc-converter" [email-worker]="email-worker"
 [integrations-svc]="integrations-svc" [messaging-svc]="messaging-svc prune-event-tables gc-attachments redrive-dead-letters backfill-threads"
 [notification-svc]="notification-svc" [sticky-relay]="sticky-relay" [sticky-svc]="sticky-svc" [task-svc]="task-svc"
 [telemetry-svc]="telemetry-svc" [ws-gateway]="ws-gateway delivery-svc outbox-redrive")
run(){ # label, artifact-suffix, bins..., -- cargo args
  local label=$1 suffix=$2; shift 2; local bins=$1; shift; local args=("$@")
  local t0=$(date +%s)
  systemd-run --user --scope -q -p MemoryMax=8G -p CPUQuota=800% nice -n 10 cargo build "${args[@]}" > $R/$label.log 2>&1
  local rc=$? t1=$(date +%s)
  printf "%s\t%s\t%ss\tcargo build %s\n" "$label" "$rc" "$((t1-t0))" "${args[*]}" >> $R/results.tsv
  if [ $rc -eq 0 ]; then mkdir -p $A/$label; for b in $bins; do [ -f $CARGO_TARGET_DIR/release/$b ] && cp -p $CARGO_TARGET_DIR/release/$b $A/$label/$b$suffix; done; fi
}
for p in auth-svc billing-svc doc-converter email-worker integrations-svc messaging-svc notification-svc sticky-relay sticky-svc task-svc telemetry-svc ws-gateway; do
  run $p "" "${BINS[$p]}" -p $p --release --locked
done
# feature configurations / Dockerfile-exact commands
run email-worker-no-default-features ".nosmtp" "email-worker" -p email-worker --release --locked --no-default-features
run email-worker-all-features "" "email-worker" -p email-worker --release --locked --all-features
run email-worker-dockerfile-cmd ".dockerfile" "email-worker" -p email-worker --release --locked --features smtp-lettre
run ws-gateway-dockerfile-cmd ".dockerfile" "ws-gateway delivery-svc outbox-redrive" -p ws-gateway --release --locked --bin ws-gateway --bin delivery-svc --bin outbox-redrive
echo "DONE" >> $R/results.tsv
kill $wd 2>/dev/null
