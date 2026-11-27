#!/usr/bin/env python3
"""Cross-implementation contract check for the meeting lifecycle.

Go (services/messaging-svc) and Rust (rust-services/messaging-svc) are alternative implementations of one
contract (docs/architecture/meeting-lifecycle.md). This does not run either; it reads both and fails if they
disagree on the things a divergence would silently break: grace periods, the termination-reason taxonomy,
metric names, the configuration variable, and the presence of each rule. Pure stdlib; run from anywhere.
"""
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
GO = ROOT / "services/messaging-svc"
RS = ROOT / "rust-services/messaging-svc/src"
errors: list[str] = []


def read(p: pathlib.Path) -> str:
    return p.read_text(encoding="utf-8")


def check(cond: bool, msg: str) -> None:
    if not cond:
        errors.append(msg)


go_life = read(GO / "internal/store/calls_lifecycle.go")
go_metrics = read(GO / "internal/metrics/calls.go")
go_cfg = read(GO / "internal/config/config.go")
go_sweep = read(GO / "internal/api/calls_sweepers.go")
go_life_api = read(GO / "internal/api/calls_lifecycle.go")
rs_sweep = read(RS / "store/calls_sweep.rs")
rs_sweeper = read(RS / "calls_sweeper.rs")
rs_cfg = read(RS / "config.rs")
rs_api = read(RS / "calls_api.rs")
rs_write = read(RS / "store/calls_write.rs")

# ── grace periods ────────────────────────────────────────────────────────────
go_grace = int(re.search(r"MeetingReconnectGrace\s*=\s*(\d+)\s*\*\s*time\.Second", go_life).group(1))
rs_grace = int(re.search(r"MEETING_RECONNECT_GRACE_SECONDS: i32 = (\d+)", rs_sweep).group(1))
check(go_grace == rs_grace, f"reconnect grace differs: Go {go_grace}s, Rust {rs_grace}s")
go_host = int(re.search(r"HostGracePeriod\s*=\s*(\d+)\s*\*\s*time\.Second", go_life).group(1))
rs_host = int(re.search(r"HOST_GRACE_PERIOD_SECONDS: i32 = (\d+)", rs_sweep).group(1))
check(go_host == rs_host, f"1:1 grace differs: Go {go_host}s, Rust {rs_host}s")
go_tick = int(re.search(r"CallSweepInterval\s*=\s*(\d+)\s*\*\s*time\.Second", go_sweep).group(1))
rs_tick = int(re.search(r"CALL_SWEEP_INTERVAL: Duration = Duration::from_secs\((\d+)\)", rs_sweeper).group(1))
check(go_tick == rs_tick, f"sweep interval differs: Go {go_tick}s, Rust {rs_tick}s")
check(2 * go_tick <= go_grace, "sweep tick must be at most half the reconnect grace")
go_skew = int(re.search(r"presenceResurrectSkew\s*=\s*(\d+)\s*\*\s*time\.Second", go_life).group(1))
rs_skew = int(re.search(r"PRESENCE_RESURRECT_SKEW_SECONDS: i32 = (\d+)", rs_sweep).group(1))
check(go_skew == rs_skew, f"presence skew differs: Go {go_skew}s, Rust {rs_skew}s")

# ── configuration variable and its default ───────────────────────────────────
check('"CALL_RECONNECT_GRACE_SECONDS", 90' in go_cfg, "Go does not read CALL_RECONNECT_GRACE_SECONDS (default 90)")
check('"CALL_RECONNECT_GRACE_SECONDS", 90' in rs_cfg, "Rust does not read CALL_RECONNECT_GRACE_SECONDS (default 90)")

# ── termination reasons ──────────────────────────────────────────────────────
go_reasons = dict(re.findall(r'EndReason(\w+)\s*=\s*"(\w+)"', go_metrics))
rs_reasons = dict(re.findall(r'pub const (\w+): &str = "(\w+)";', re.search(r"pub mod end_reason \{(.*?)\n\}", rs_sweeper, re.S).group(1)))
check(sorted(go_reasons.values()) == sorted(rs_reasons.values()),
      f"termination reasons differ: Go {sorted(go_reasons.values())} vs Rust {sorted(rs_reasons.values())}")

# ── metric names ─────────────────────────────────────────────────────────────
METRICS = [
    "messaging_meetings_terminated_total",
    "messaging_meetings_terminated_unexpectedly_total",
    "messaging_meeting_reconnections_total",
    "messaging_meeting_heartbeat_timeouts_total",
    "messaging_active_meetings",
    "messaging_meeting_cleanup_operations_total",
    "messaging_meeting_lifecycle_transition_failures_total",
]
rs_metric_src = rs_sweep + rs_sweeper + rs_api
for m in METRICS:
    check(f'"{m}"' in go_metrics, f"Go does not define {m}")
    check(f'"{m}"' in rs_metric_src, f"Rust does not emit {m}")

# ── rules present in both ────────────────────────────────────────────────────
for what, go_has, rs_has in [
    ("empty-call sweep", "ExpireEmptyCalls" in go_life and "ExpireEmptyCalls(" in go_sweep,
     "expire_empty_calls" in rs_sweep and "expire_empty_calls" in rs_sweeper),
    ("1:1-only hostless rule", "oneToOneSQL(\"c\")" in go_life, "one_to_one_sql(\"c\")" in rs_sweep),
    ("room_finished defers a group call", "RoomFinishedInGrace" in go_life and "RoomFinishedInGrace" in go_life_api.replace("store.RoomFinishedInGrace", "RoomFinishedInGrace"),
     "RoomFinishedOutcome::InGrace" in rs_sweep and "RoomFinishedOutcome::InGrace" in rs_api),
    ("new session restores presence", "left_at = NULL" in go_life, "left_at = NULL" in rs_sweep),
    ("connection-lost leave never ends a call", "LeaveCallConnectionLost" in read(GO / "internal/store/calls.go"),
     "leave_call_connection_lost" in rs_write),
    ("stale-join guard via webhook createdAt", "presenceResurrectSkew" in go_life, "PRESENCE_RESURRECT_SKEW_SECONDS" in rs_sweep),
]:
    check(go_has, f"Go is missing: {what}")
    check(rs_has, f"Rust is missing: {what}")

# the old buggy shapes must be gone from BOTH
check("ExpireEmptyConferences" not in go_life + go_sweep, "Go still references ExpireEmptyConferences")
check("expire_empty_conferences" not in rs_sweep + rs_sweeper, "Rust still references expire_empty_conferences")
check(not re.search(r'return warn\("call sweep failed", "(hostless|abandoned|empty)', rs_sweeper),
      "Rust sweep still aborts the remaining rules when one rule fails")
check(not re.search(r'"call sweep failed", "(hostless|abandoned|empty_conference)", err\)\s*\n\s*return', go_sweep),
      "Go sweep still aborts the remaining rules when one rule fails")

# ── label sets: identical in Go and Rust (the series each side registers at zero) ──────────────────
go_const = dict(re.findall(r'(Cleanup\w+|EndReason\w+)\s*=\s*"(\w+)"', go_metrics))
rs_metrics = read(RS / "metrics.rs")


def go_list(name: str) -> list[str]:
    body = re.search(rf"var {name} = \[\]string\{{(.*?)\n\}}", go_metrics, re.S).group(1)
    return [go_const[t] if t in go_const else t.strip('"') for t in re.findall(r'(EndReason\w+|"\w+")', body)]


def rs_list(name: str) -> list[str]:
    body = re.search(rf"pub const {name}: \[&str; \d+\] = \[(.*?)\];", rs_metrics, re.S).group(1)
    return re.findall(r'"(\w+)"', body)


for go_name, rs_name in [("AllEndReasons", "ALL_END_REASONS"), ("UnexpectedEndReasons", "UNEXPECTED_END_REASONS"),
                         ("FailureRules", "FAILURE_RULES")]:
    g, r = go_list(go_name), rs_list(rs_name)
    check(g == r, f"{go_name} differs: Go {g} vs Rust {r}")
go_series_body = re.search(r"var CleanupSeries = \[\]\[2\]string\{(.*?)\n\}", go_metrics, re.S).group(1)
go_pairs = [(a, go_const.get(b, b)) for a, b in re.findall(r'\{"(\w+)",\s*(\w+)\}', go_series_body)]
rs_pairs = re.findall(r'\("(\w+)", "(\w+)"\)', re.search(r"pub const CLEANUP_SERIES.*?= \[(.*?)\];", rs_metrics, re.S).group(1))
check(go_pairs == rs_pairs, f"CleanupSeries differs: Go {go_pairs} vs Rust {rs_pairs}")
check(set(go_list("UnexpectedEndReasons")) <= set(go_list("AllEndReasons")), "an unexpected reason is not a termination reason")

# ── every metric a dashboard or alert references exists in BOTH implementations ───────────────────────
INFRA = ROOT / "infra/observability"
ours = [INFRA / "dashboards/meeting-lifecycle.json", INFRA / "prometheus/rules/meetings.yml"]
defined_go = set(re.findall(r'Name:\s*"(messaging_\w+)"', go_metrics))
rs_emitting = rs_sweep + rs_sweeper + rs_api + rs_metrics + read(RS / "store/calls_sweep.rs")
# Metrics the Go service owns outright that Rust re-emits by the same name (older call funnel).
for f in ours:
    text = read(f)
    for name in sorted(set(re.findall(r"\b(messaging_[a-z_]+)", text))):
        base = re.sub(r"_(bucket|sum|count)$", "", name)
        check(base in defined_go, f"{f.name} queries {name}, which Go does not define")
        check(f'"{base}"' in rs_emitting, f"{f.name} queries {name}, which Rust does not emit")

# ── lost-webhook reconciliation parity ────────────────────────────────────────────────────────────
go_rec = read(GO / "internal/store/calls_reconcile.go")
rs_all = rs_sweep + rs_sweeper + rs_api + read(RS / "livekit.rs")
go_livekit = read(GO / "internal/livekit/rooms.go")
rs_livekit = read(RS / "livekit.rs")
for what, go_has, rs_has in [
    ("reconcile transition", "func (s *Store) ReconcilePresence" in go_rec, "pub async fn reconcile_presence" in rs_sweep),
    ("reconcile candidates", "ReconcileCandidates" in go_rec, "reconcile_candidates" in rs_sweep),
    ("SKIP LOCKED on the call row", "FOR UPDATE SKIP LOCKED" in go_rec, "FOR UPDATE SKIP LOCKED" in rs_sweep),
    ("only SFU-confirmed rows (session_id)", "session_id IS NOT NULL" in go_rec, "session_id IS NOT NULL" in rs_sweep),
    ("close re-checks the session", "session_id = $3" in go_rec, "session_id = $3" in rs_sweep),
    ("room-scoped roomAdmin grant", '"roomAdmin": true, "room": room' in read(GO / "internal/livekit/rooms.go"),
     '"roomAdmin": true, "room": room' in read(RS / "livekit.rs")),
    ("kill switch CALL_PRESENCE_RECONCILE", '"CALL_PRESENCE_RECONCILE", true' in go_cfg, '"CALL_PRESENCE_RECONCILE", true' in rs_cfg),
    ("SFU failure => do nothing", "the SFU could not be asked" in go_sweep, "the SFU could not be asked" in rs_sweeper),
    ("marker cleared by token requests", read(GO / "internal/store/calls.go").count("sfu_missing_since = NULL") >= 2,
     rs_write.count("sfu_missing_since = NULL") >= 2),
    ("unknown participant state is rejected", "func (p RoomParticipant) KnownState()" in go_livekit and "!p.KnownState()" in go_sweep,
     "fn known_state(&self)" in rs_livekit and "!participant.known_state()" in rs_sweeper),
    ("reconciliation enforces a 90-second minimum", "grace < MeetingReconnectGrace" in go_rec,
     "grace_seconds.max(MEETING_RECONNECT_GRACE_SECONDS)" in rs_sweep),
]:
    check(go_has, f"Go is missing: {what}")
    check(rs_has, f"Rust is missing: {what}")
# The real LiveKit payloads both implementations are tested against must be the SAME bytes.
for name in ["real_webhooks.jsonl", "real_list_participants_two.json", "real_list_participants_empty.json"]:
    g, r = GO / "internal/livekit/testdata" / name, ROOT / "rust-services/messaging-svc/tests/fixtures" / name
    check(g.exists() and r.exists() and g.read_bytes() == r.read_bytes(), f"real-payload fixture {name} differs between Go and Rust (or is missing)")
check((GO / "migrations/0049_call_participant_sfu_missing.sql").exists(), "migration 0049 (sfu_missing_since) is missing")
_m = (GO / "migrations/0049_call_participant_sfu_missing.sql").read_bytes()
check(b"\r" not in _m, "migration 0049 must be LF-only: Go checksums the raw bytes, Rust the CRLF-normalised text - a CR would make the two runners disagree about the shared ledger")
check(b"SET LOCAL lock_timeout" in _m and b"ADD COLUMN sfu_missing_since timestamptz" in _m and b"DROP" not in _m.upper().replace(b"-- ", b""), "migration 0049 must be the lock_timeout-guarded additive ALTER, with nothing destructive")

if errors:
    print("meeting lifecycle contract: FAIL")
    for e in errors:
        print("  -", e)
    sys.exit(1)
print(f"meeting lifecycle contract: OK (reconnect grace {go_grace}s, 1:1 grace {go_host}s, tick {go_tick}s, "
      f"{len(go_reasons)} reasons, {len(METRICS)} metrics, label sets and reconciliation in parity)")
