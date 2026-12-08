#!/usr/bin/env bash
# Read-only evidence collector for the controlled production meeting validation
# (docs/architecture/meeting-lifecycle.md, Controlled production validation). It WRITES NOTHING to production: SELECTs on messagingdb inside a read-only
# session, GETs of /metrics, and log reads. It needs no credentials beyond the docker socket this host already has, and it never
# prints tokens, emails or call links - user ids and timestamps only.
#
#   scripts/meeting-validation-evidence.sh snapshot            # before a scenario: remember the counters
#   scripts/meeting-validation-evidence.sh call <call-id>      # during/after: roster, status, log lines, counter deltas
#   scripts/meeting-validation-evidence.sh live                # every call that is LIVE right now
set -euo pipefail
PG=${PG_CONTAINER:-task-board-prod-postgres-1}
REPLICAS=${REPLICAS:-"task-board-prod-messaging-svc-1 task-board-prod-messaging-svc-2"}
SNAP=${SNAP_FILE:-/tmp/meeting-validation.snapshot}
METRICS='^messaging_(active_meetings|meetings_terminated|meeting_|call_dropped|call_reconnect|call_connected)'

psql_ro() { docker exec -e PGOPTIONS='-c default_transaction_read_only=on' "$PG" psql -U taskboard -d messagingdb -X -P pager=off "$@"; }
valid_uuid() { [[ "$1" =~ ^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$ ]] || { echo "not a call id: $1" >&2; exit 2; }; }

# Migration 0049 (sfu_missing_since) is only present once the reconciliation build is deployed; work on either schema.
has_marker() { [ "$(psql_ro -Atc "select count(*) from information_schema.columns where table_name='call_participants' and column_name='sfu_missing_since'")" = 1 ]; }

# Sum of each series across replicas, "name{labels} value" sorted - so a before/after diff is meaningful.
counters() {
  for c in $REPLICAS; do
    ip=$(docker inspect "$c" --format '{{range .NetworkSettings.Networks}}{{.IPAddress}} {{end}}' | awk '{print $1}')
    curl -fsS --max-time 5 "http://$ip:8004/metrics" | grep -E "$METRICS" || true
  done | awk '{v=$NF; $NF=""; s[$0]+=v} END {for (k in s) printf "%s %s\n", k, s[k]}' | sort
}

case "${1:-}" in
  snapshot)
    counters > "$SNAP"; echo "snapshot of $(wc -l < "$SNAP") series saved to $SNAP at $(date -u +%FT%TZ)" ;;
  live)
    marked="null::int as marked_absent"; has_marker && marked="count(*) filter (where p.sfu_missing_since is not null) as marked_absent"
    psql_ro -c "select c.id, c.kind, c.started_at, c.ends_at,
                  count(*) filter (where p.joined_at is not null and p.left_at is null) as connected, $marked
                from calls c left join call_participants p on p.call_id=c.id
                where c.status='LIVE' group by c.id order by c.started_at desc" ;;
  call)
    id=${2:?call id}; valid_uuid "$id"
    echo "== call"; psql_ro -c "select id, kind, status, started_at, ends_at, ended_at, (ended_at - started_at) as lasted from calls where id='$id'"
    echo "== roster (ids only)"
    marker="null::timestamptz as sfu_missing_since"; has_marker && marker="sfu_missing_since"
    psql_ro -c "select left(user_id::text,8) as user, role, joined_at, left_at, (session_id is not null) as sfu_seen, $marker from call_participants where call_id='$id' order by role, joined_at"
    echo "== attendance stints"
    psql_ro -c "select left(user_id::text,8) as user, joined_at, left_at from call_participant_stints where call_id='$id' order by user_id, joined_at" 2>/dev/null || echo "(no stints table on this schema)"
    echo "== lifecycle log lines (both replicas)"
    for c in $REPLICAS; do docker logs --since "${SINCE:-3h}" "$c" 2>&1 | grep -F "$id" | grep -E "lifecycle transition|call ended|presence|participant|reconcile|room" | cut -c1-260 | sed "s/^/[${c##*-}] /"; done || true
    if [ -f "$SNAP" ]; then
      echo "== counter deltas since the snapshot ($(date -u -r "$SNAP" +%FT%TZ))"
      diff <(cat "$SNAP") <(counters) | grep -E '^[<>]' | sed 's/^< /before: /; s/^> /after:  /' || echo "(no change)"
    else echo "(no snapshot taken: run 'snapshot' before the scenario to see counter deltas)"; fi ;;
  *) sed -n 2,12p "$0"; exit 2 ;;
esac
