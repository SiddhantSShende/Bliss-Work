# Meeting lifecycle contract

## Purpose

Both implementations of messaging-svc — Go (`services/messaging-svc`, what production runs) and Rust
(`rust-services/messaging-svc`, not deployed, blocked — see [Rust port status](#rust-port-status)) — must satisfy this contract: when a
call/meeting starts, who is "present", and the complete list of ways it may end. It is the spec that the Go and Rust tests are written
against and that `scripts/check-meeting-lifecycle-contract.py` cross-checks. This document also holds the operational material for the
lifecycle work: the migration 0049 / lost-webhook reconciliation rollout, the Rust port status, the controlled production validation
procedure and the provenance of the real-LiveKit fixtures. (Merged from five documents; see *Related documentation*.)

## Scope and status

| Item | Status |
|---|---|
| Go lifecycle fix (grace period, termination taxonomy, metrics, presence rules) | Implemented. Per the validation runbook and project notes, Go runs in production as image tag `…:3d28c0ce-meetfix1` (pre-fix tag: `3d28c0ce`). **Not re-verified live in this consolidation.** |
| Lost-webhook reconciliation (`sfu_missing_since`, `CALL_PRESENCE_RECONCILE`) and migration 0049 | Implemented in source (Go and Rust). **Not deployed:** no production container was restarted, migration 0049 was not run, the 0049 snapshot test was never run. |
| Rust messaging-svc | Lifecycle implemented in source; **Blocked** from serving production (external mail not ported; see below). Never deployed. |
| Controlled production validation (S1–S8, R1–R2) | Prepared, **not executed**. Needs named human testers. |
| Contract check script | Currently **fails to run** (see [Contract check](#contract-check-script)) — a script/source-formatting mismatch, not a documented contract violation. |

Tests: Go — `services/messaging-svc/internal/store/calls_meeting_continuity_db_test.go` (Postgres-backed). Rust — unit tests in
`rust-services/messaging-svc/src/{store/calls_sweep,calls_sweeper,livekit,config,metrics}.rs` plus Postgres-backed
`rust-services/messaging-svc/tests/meeting_pg.rs` (run by `tests/run-pg-tests.sh`).

## Ownership

| Responsibility | Owner |
|---|---|
| Create / schedule / join / token / lobby / roster / host / End / Leave | messaging-svc (Go or Rust — one of the two serves a deployment) |
| Participant presence (`call_participants.joined_at` / `left_at` / `session_id`) | messaging-svc, **PostgreSQL is the only authority** (no Redis state) |
| Media signalling, ICE, SFU keepalive (ping/pong) | LiveKit; reports to messaging-svc by signed webhook |
| Event fan-out (`call.*`) | messaging-svc outbox → Kafka → ws-gateway / notification-svc |
| Meeting analytics mirror (`call.ended` consumer) | telemetry-svc (Python, Rust): **consumes only**, never ends a call |
| Background termination | the call sweeper in **every** messaging-svc replica (30 s tick, `FOR UPDATE SKIP LOCKED`) |

Redis is used by messaging-svc for caches and rate limits only; it holds no meeting state and no expiry event can end a meeting.

## States

`SCHEDULED → LIVE → ENDED` (plus `CANCELLED`). "Recovering" is not a stored state: a participant is *recovering* while
their roster row is closed (`left_at` set) inside the reconnect grace; a call is recovering while nobody is connected inside the
grace. Both are derived, so there is nothing to get stuck in.

## Termination rules — the complete list

A call moves to `ENDED` only through one of these, each stating its reason (metric label `reason`). There are exactly nine reasons; Go
(`EndReason*` in `internal/metrics/calls.go`) and Rust (`end_reason` in `calls_sweeper.rs`) must carry the same set.

| Rule | Reason | Applies to |
|---|---|---|
| Host presses End | `host_ended` | all |
| Host presses Leave (explicit, announced) | `host_left` | all except conferences (>2 seats ad-hoc) |
| Last pending ring declined / unanswered | `declined`, `ring_unanswered` | calls nobody had joined |
| Scheduled end reached (maximum duration) | `scheduled_end` | calls with `ends_at` |
| 1:1: other side gone longer than 10 s | `one_to_one_gone` | ad-hoc 1:1 only |
| Nobody connected for the reconnect grace (90 s) | `empty` | every call that is not a 1:1 |
| `room_finished` **and** roster empty past the grace | `room_finished` | every call that is not a 1:1 (1:1: immediately) |
| Nobody connected for 12 h, no scheduled end | `abandoned` | calls without `ends_at` |

Everything else must **not** end a call, in particular: an unannounced host disconnect while anyone else is connected, a
WebSocket/ICE drop, the scheduled token-refresh reconnect, a late or duplicated webhook, and a client reporting
`{"reason":"connection_lost"}` on `/leave`.

Every transition is idempotent: `endCallTx` only reports a call it actually moved out of `SCHEDULED`/`LIVE`, so exactly one
replica announces `call.ended`, and a second End/sweep/webhook is a quiet no-op.

Sweep rules run independently: a failure in one rule (hostless / abandoned / empty) must not abort the remaining rules. The old shapes
`ExpireEmptyConferences` / `expire_empty_conferences` and a sweep that returns on the first failed rule must be gone from both
implementations.

## Presence rules

* A token request (`JOIN`, `REFRESH`, `SWITCH`) sets `joined_at` if null and clears `left_at`.
* SFU `participant_left` closes the row **only** if its session id is the stored one (or none stored) — stale echoes are ignored.
* SFU `participant_joined` records the session id; when the session id **changes** it also clears `left_at` on a LIVE call
  (the new connection is proof of presence), unless the webhook's own `createdAt` shows the recorded departure came more than
  15 s after that connection formed (a stale join delivered out of order; `presenceResurrectSkew` / `PRESENCE_RESURRECT_SKEW_SECONDS`). A
  duplicate join has the stored sid and does nothing.
* A host who is gone does not stop a group call; a host who returns keeps their seat.
* The client reports `{"reason":"connection_lost"}` on `/leave` when LiveKit exhausts reconnecting: the row closes, nothing ends
  (`LeaveCallConnectionLost` / `leave_call_connection_lost`).

## Lost-webhook reconciliation (phantom participants)

A departure normally arrives as the SFU's `participant_left` webhook. When it is **lost** the roster row stays "connected" for
ever (a phantom): the call can never be seen as empty and stays LIVE until its scheduled end — or for ever without one.
The reconciler compares the roster with what the SFU reports and closes rows the SFU has stopped listing, under these rules:

1. **Never act on an unknown.** If `ListParticipants` fails or times out, nothing happens to that call this pass (not a mark, not a
   close). An empty answer is the truth only because an unknown room is `200 {"participants":[]}`; every other failure is an error.
   A participant in an unknown `state` enum is likewise rejected (`KnownState` / `known_state`).
2. **Never act on one observation.** The first pass that does not find a participant records `call_participants.sfu_missing_since`;
   a row is closed only when that marker is older than the reconnect grace **and** a fresh listing taken for that pass still does
   not show them. Every join path clears the marker: a token request (`JOIN`/`REFRESH`/`SWITCH`), a new SFU session, a pass that
   finds them present. A reconnect in flight therefore always wins.
3. **Only rows the SFU has confirmed once** (`session_id` set). A 1:1 on the P2P path, or a token minted and never used, has no SFU
   session, and the SFU's silence about it means nothing.
4. **Close the row, never the call.** Whether the call is then empty is the empty-call rule's decision, a further full grace later:
   a phantom-only meeting ends ≈ 2 graces + 2 sweep ticks after the lost webhook, and a mistake costs one participant a rejoin.
5. **Idempotent, atomic, replica-safe.** The call row is taken `FOR UPDATE SKIP LOCKED` (a second replica skips it); participant rows
   are locked `FOR UPDATE`; every UPDATE re-checks the state it was decided on (open, same `session_id` — `session_id = $3` — marker present and old).
6. **It never re-opens a closed row.** A leave request closes a row slightly before the client drops its SFU connection, so a snapshot
   in that window would resurrect someone who just left. Presence is restored only by the join paths.
7. **Postgres only.** No Redis; no new source of lifecycle truth. Kill switch: `CALL_PRESENCE_RECONCILE=false`.

The reconciliation grace has a **90-second minimum** enforced in the store even if a shorter `CALL_RECONNECT_GRACE_SECONDS` is supplied
(a larger value is honoured).

The SFU call is `ListParticipants` with a **room-scoped `roomAdmin`** grant (verified against LiveKit v1.13.5: `roomCreate` alone and
`roomAdmin` without a room are both 401). That token can read one call's roster and do nothing else.

## What real LiveKit does (captured, not assumed)

Provenance of the fixtures: `services/messaging-svc/internal/livekit/testdata/` (identical, byte for byte, to
`rust-services/messaging-svc/tests/fixtures/`; files `real_webhooks.jsonl`, `real_list_participants_two.json`,
`real_list_participants_empty.json`) were captured on 2026-11-26 from a throwaway `livekit-server` v1.13.5 (the version production pins)
on loopback with real `server-sdk-go` participants — not hand-written. Scenarios, in order: host and guest join; the host disconnects
deliberately and reconnects a second later (the client's scheduled token refresh); the guest process is `kill -9`'d (the SFU detected it
after 20.3 s); the host leaves (`room_finished` arrived 19.55 s later, `departureTimeout: 20`). The throwaway server's TURN password was
removed from `room_finished`; the fixtures use a fixture API key and a public test secret. The contract script fails if the two copies
differ. They pin down what the lifecycle fix depends on and previously assumed:

* `createdAt` is a **quoted int64** in unix seconds; participant `state` is the enum **name** (`ACTIVE`, `DISCONNECTED`).
* On a deliberate refresh reconnect, `participant_left` (old sid) is delivered **before** `participant_joined` (new sid) — the race
  that stranded hosts.
* A `kill -9`'d client is declared dead by the SFU after **≈20 s**; `room_finished` follows the last departure by **≈20 s**
  (`departureTimeout: 20`), so any all-disconnect longer than that used to end the meeting.
* `ListParticipants` still shows a just-killed client as `ACTIVE` for those ≈20 s: the SFU's view lags, which is why the reconciler
  needs more than one observation.
* `ListParticipants` of a room that no longer exists is `200 {"participants":[]}`, not an error.

## Timing relationships

```
SFU dead-client detection (ping timeout)        ≲ 20 s
client reconnect window (resume → full rejoin)  ≲ 45 s
token round trip + join                         a few s
──────────────────────────────────────────────────────
reconnect grace  (CALL_RECONNECT_GRACE_SECONDS)   90 s   must exceed the sum above
sweep tick                                        30 s   ≤ grace / 2
worst case, last person gone → call ENDED         ≈ 120 s
room_finished                                     never ends a group call before the grace
token refresh                         every ~12 min (0.8 × 15 min TTL)  — a deliberate reconnect, must be invisible
```

The 1:1 rule keeps its 10 s grace (`HostGracePeriod`): with two people, the one left behind has nobody to talk to.

## Behaviour table (Go / Rust parity)

| Behaviour | Go | Rust |
|---|---|---|
| Creation, join, token | `calls_*.go` | `calls_api.rs` |
| Heartbeat / presence | SFU webhook → `MarkJoinedFromSFUAt` / `MarkLeftFromSFU` | `mark_joined_from_sfu_at` / `mark_left_from_sfu` |
| Temporary disconnect | row closes; nothing ends | same |
| Reconnection | new sid restores presence | same |
| Host disconnect | group call continues; 1:1 ends after 10 s | same |
| Empty meeting | `ExpireEmptyCalls` (grace 90 s) | `expire_empty_calls` |
| Explicit termination | `EndCall` / host `LeaveCall` | `end_call` / `leave_call` |
| `room_finished` | `EndCallFromSFU(grace)` → outcome (`RoomFinishedInGrace`) | `end_call_from_sfu(grace)` → `RoomFinishedOutcome::InGrace` |
| Connection-lost leave | `LeaveCallConnectionLost` | `leave_call_connection_lost` |
| Reconciliation | `ReconcilePresence`, `ReconcileCandidates` (`internal/store/calls_reconcile.go`) | `reconcile_presence`, `reconcile_candidates` (`store/calls_sweep.rs`) |
| Duplicate events | idempotent (status guard, sid guard) | same |

## Observability

Every label value is from a closed set defined once per implementation (`AllEndReasons`, `UnexpectedEndReasons`,
`CleanupSeries`, `FailureRules` in Go; `ALL_END_REASONS`, `UNEXPECTED_END_REASONS`, `CLEANUP_SERIES`, `FAILURE_RULES` in
`rust-services/messaging-svc/src/metrics.rs`) and every series is registered at zero at start, so rate alerts have something to
evaluate. Dashboard: `infra/observability/dashboards/meeting-lifecycle.json`; alerts: `infra/observability/prometheus/rules/meetings.yml`
(promtool-tested in `infra/observability/tests/rules/meeting_rules.test.yml`).

Metrics (both implementations, same names): `messaging_meetings_terminated_total{call_type,reason}`,
`messaging_meetings_terminated_unexpectedly_total{call_type,reason}`, `messaging_meeting_reconnections_total{call_type,reason}`,
`messaging_meeting_heartbeat_timeouts_total{call_type}` (the SFU's keepalive is the heartbeat; no app-level one exists),
`messaging_active_meetings`, `messaging_meeting_cleanup_operations_total{rule,outcome}`,
`messaging_meeting_lifecycle_transition_failures_total{rule}`. Existing: `messaging_call_dropped_total`, `messaging_call_reconnect_total`.
Reconciliation uses `rule="reconcile"` with outcomes including `marked`, `confirmed`, `closed`, `sfu_error`.

Structured logs carry `impl` (`go`|`rust`), `call_id`, `participant_id`, `previous_state`, `new_state`, `termination_reason`,
`sfu_event_at`, `decision`, `grace`. They never carry tokens, links or session secrets.

Alert idea: `rate(messaging_meetings_terminated_unexpectedly_total{reason!="abandoned"}[15m])` against `messaging_active_meetings`.

## Configuration

| Variable | Default | Meaning |
|---|---|---|
| `CALL_RECONNECT_GRACE_SECONDS` | 90 | nobody-connected grace before a group call is ended as empty; also the absence grace of reconciliation (90 s floor) |
| `CALL_PRESENCE_RECONCILE` | true | lost-webhook reconciliation; `false` switches off the one rule that closes a participant row on the SFU's say-so |

Schema: migration `0049_call_participant_sfu_missing.sql` (in `services/messaging-svc/migrations/`) adds one nullable column,
`call_participants.sfu_missing_since` (timestamptz, no default; additive, idempotent, no rewrite; binaries that predate it never read or
write it, so a rolling deploy in either order is safe). The file must be LF-only (Go checksums the raw bytes, Rust the CRLF-normalised
text — a CR would make the two runners disagree about the shared ledger), must contain `SET LOCAL lock_timeout` (3 s per the rollout notes) and contain
nothing destructive. No Redis key. No API change that an older client or server cannot ignore (`/leave` takes an optional body).

## Operational instructions

### Rollout of migration 0049 and reconciliation (Go) — Not deployed

Scope: the **Go** `messaging-svc` only. The already deployed Go lifecycle fix must stay in the candidate image; do not swap in Rust.

**How 0049 gets applied.** Go `Store.Migrate` applies numbered SQL files in lexical order, under one transaction and an advisory lock,
before the service serves, as the service role with transaction-local RLS bypass. So 0049 is applied by starting the reviewed Go image;
there is no separate production `psql` step and no standalone migration binary. If migration startup fails the instance is not healthy.
The 3 s lock timeout makes blocked DDL fail rather than queue normal call traffic behind it. Old and new images are schema-compatible in
either order. **Do not roll back by dropping the column.**

**Release gates (all required before an authorized rollout)**

1. Isolate the intended meeting-reconciliation changes; at the time of writing the worktree had unrelated concurrent edits and is not a
   deployable release checkout.
2. Release from the approved clean `Prod-Sid` tree with an immutable commit/image tag — not `latest`, not a dirty-tree tag.
3. The new image contains the deployed Go lifecycle fix, the reviewed reconciliation implementation and migration 0049.
4. The rollback image is the **verified Go image that already contains the lifecycle fix**; record its tag and immutable image ID before
   rollout (do not assume the previous deployment marker identifies it).
5. The messaging DB role has the ownership/ALTER rights the Go migration runner needs and normal grants for the reconciler's column
   updates. Never elevate it to superuser or `BYPASSRLS`.
6. Read the migration ledger and column metadata first: expected state is 0048 as the latest ledger entry and no `sfu_missing_since`
   column. If the column exists, stop and verify type/nullability/default and ledger state (0049 deliberately fails on an unledgered column).
7. Confirm a production DB backup/restore point and operational approval. (None was taken or accessed during the preparation.)

**Snapshot gate (disposable DB only, never production).** Use an isolated copy of a production-shaped database at migration 0048 with a
populated ledger and ≥100 `call_participants` rows, connecting as the unprivileged messaging role. The Go test checks fail-fast lock
behaviour and transaction rollback, nullable/no-default schema, unchanged rows/indexes/RLS/policies/triggers/grants/owner, service-role
update access, trigger behaviour, ledger checksum, idempotency and an `EXPLAIN` plan. The Rust test then verifies its runner accepts the
Go-written ledger without reapplying 0049 (checksum agreement; it is not permission to deploy Rust). **[WRITE — on the snapshot only]**
Both executed 0049 against the disposable DB; neither has been run:

```bash
cd services/messaging-svc
MESSAGING_SNAPSHOT_DATABASE_URL='postgres://messaging_user:...@snapshot-host/messaging_snapshot' \
  go test ./internal/store -run '^TestMigrate0049Snapshot$' -count=1 -v

cd rust-services    # snapshot already migrated by the Go test, same migration directory
MSG_PG_SNAPSHOT_URL='postgres://messaging_user:...@snapshot-host/messaging_snapshot' \
MSG_PG_MIGRATIONS='../services/messaging-svc/migrations' \
MSG_PG_EXPECT_ALREADY_APPLIED=1 \
  cargo test -p messaging-svc --features pg-tests --test meeting_pg \
    migration_runner_agrees_with_the_go_ledger_on_a_production_snapshot -- --ignored --exact
```

The Rust PostgreSQL integration tests also apply the migration while creating their test template, so they apply 0049 too. Skipped DB
tests are not passing evidence.

**Image build** (from the repository root; the Go Dockerfile uses sibling shared modules; do not build a release from a dirty tree, and
note the production host must not be used as a build host):

```bash
IMAGE_TAG="<immutable-commit-tag>"
docker build -f services/messaging-svc/Dockerfile -t "task-board/messaging-svc:${IMAGE_TAG}" .
docker image inspect "task-board/messaging-svc:${IMAGE_TAG}"
```

Record image ID/digest with the reviewed commit. The normal release pipeline may build/publish instead.

**Deployment sequence** (`docker-compose.prod.yml` loads `.env.prod` for messaging-svc; keep the existing LiveKit URL/key/secret and DB URL,
never copy them into commands or reports). All steps **[WRITE]** and need explicit release authorization:

1. Confirm the candidate still selects Go for messaging-svc (`make prod-rust-status` plus the effective Compose config).
2. In `.env.prod` set `CALL_RECONNECT_GRACE_SECONDS=90` and **`CALL_PRESENCE_RECONCILE=false`** (the switch disables reconciliation,
   **not** Go's startup migrations), then release with the immutable tag from the clean approved `Prod-Sid` checkout:
   `make prod-deploy IMAGE_TAG="<tag>"` (this is the full standard release, not service-only). Do not run the SQL manually.
3. Wait for health; verify (read-only) every instance runs the intended Go image, `/readyz` succeeds, `schema_migrations` lists
   `0049_call_participant_sfu_missing.sql`, and the column is `timestamp with time zone`, `is_nullable = YES`, no default.
4. Only then set `CALL_PRESENCE_RECONCILE=true` in `.env.prod` and recreate messaging-svc:
   `make prod-up env=prod service=messaging-svc IMAGE_TAG="<tag>"`.
5. Run the controlled validation below with real, consenting testers. Do not simulate lost webhooks or block LiveKit on production.

The Makefile production deploy requires a clean `Prod-Sid` checkout, an immutable release tag and a verified rollback release (see
[DEPLOY.md](../DEPLOY.md)).

**Post-deployment checks.** `make prod-health`, `make prod-smoke`; each replica healthy and on the approved Go image. Read-only SQL:

```sql
SELECT data_type, is_nullable, column_default
FROM information_schema.columns
WHERE table_schema = current_schema() AND table_name = 'call_participants' AND column_name = 'sfu_missing_since';

SELECT filename, checksum, applied_at FROM schema_migrations
WHERE filename = '0049_call_participant_sfu_missing.sql';
```

Check `messaging_meeting_cleanup_operations_total{rule="reconcile"}`: no unexpected `sfu_error` increase; `marked`/`confirmed`/`closed`
agree with the fresh SFU listing; a failed listing or unknown LiveKit state produces no participant-row changes. No unexpected meeting
terminations or transition failures. Reconciliation closes a participant row only; the empty-call rule alone ends an empty meeting after
its own further grace. On production keep a real meeting occupied and confirm the reconciler closes no listed participant; destructive /
lost-webhook / SFU-outage scenarios belong in staging.

**Rollback.** If reconciliation misbehaves: first set `CALL_PRESENCE_RECONCILE=false`, then recreate messaging-svc with the last verified
Go image that already contains the lifecycle fix (read the tag from the recorded live image inventory, not from a document or
`.deploy/last-good`): `make prod-up env=prod service=messaging-svc IMAGE_TAG="<verified-lifecycle-fix-tag>"` **[WRITE]**. Migration 0049
has no down migration and needs none; leave `sfu_missing_since` in place (older binaries ignore it, later joins clear it). If the release's
own health gate fails, use its automatic rollback and verify the restored image is the lifecycle-fix image. Afterwards confirm replicas
healthy, reconciliation off, no process trying to run Rust messaging-svc, no new unexpected terminations; re-enable only after a reviewed
fix and release.
*Tag caution (reconciling two source runbooks):* the validation runbook gave `IMAGE_TAG=3d28c0ce` as the rollback. That is the **pre-fix**
image and reintroduces meetings ending at ≈12 min; for a reconciliation problem prefer the kill switch or `3d28c0ce-meetfix1`
(lifecycle fix without reconciliation), and confirm either tag against the live image inventory.

### Controlled production validation (prepared, NOT executed)

It needs real people on real browsers; nobody — least of all an automated session — should invent users, meetings or credentials. It is run
by named humans with their own accounts in an org they choose; evidence is collected read-only with `scripts/meeting-validation-evidence.sh`
(`live`, `snapshot`, `call <call-id>`; `SINCE=30m` narrows the log window).

**§0 Before anyone joins**

| Check | How | Expect |
|---|---|---|
| Image | `docker ps --format '{{.Names}} {{.Image}}' \| grep messaging` | `…:3d28c0ce-meetfix1` (fix) or later; **not** `3d28c0ce` (pre-fix) |
| Grace | `docker exec <replica> printenv CALL_RECONNECT_GRACE_SECONDS` | unset (= 90) or the intended value |
| Reconciliation present | `scripts/meeting-validation-evidence.sh live` shows a real `marked_absent` column | exists only once migration 0049 is applied; R1–R2 apply only then |
| Quiet host | same script | note any real LIVE calls; do not restart anything while they exist |
| Baseline | `scripts/meeting-validation-evidence.sh snapshot` | counters saved; re-run before each scenario |

People: **3 testers** (A = host, B and C = participants) on separate machines/browser profiles, plus **one observer** at a terminal on the
VM who never joins. Throw-away meeting titled `lifecycle validation <date>` in an org the testers own. About 50 minutes; S3 is a 15-minute
wall-clock wait, so run S4–S6 during it. Abort at once and roll back if a tester is ended out of a meeting no scenario says should end,
`messaging-svc` becomes unhealthy, or any "must not" below happens.

**Scenarios** (do → expect → evidence via `… call <call-id>`)

| ID | Do | Expect | Must not |
|---|---|---|---|
| S1 baseline | A creates the meeting (no end time, or end ≥ 1 h); B, C join; all unmute | three connected rows; `messaging_active_meetings` = 1 | any `call lifecycle transition` line for this call |
| S2 host reload | A presses F5 and rejoins from the same link | stays LIVE; A `connected` again within seconds; `messaging_meeting_reconnections_total{reason="presence_restored"}` +1; B, C never see "meeting ended" | |
| S3 token refresh / >13 min | keep everyone in for **15 min** (token lasts 15 min, client refreshes at ~12) | at ≈12:00–12:40 each client briefly reconnects (video blip); LIVE at 13:00 and 15:00; `reconnections{presence_restored}` +1 per participant; `call_participant_stints` shows a closed and a reopened stint per person near 12 min; **A's row has `left_at` NULL afterwards** | `reason="empty"\|"one_to_one_gone"\|"room_finished"` terminations; any `call ended`. (This used to end meetings at ~12 min 20 s.) |
| S4 host network loss | A sets browser **Offline** for 20 s, 60 s, 150 s in turn, online between | with B, C connected the meeting **never ends**. 20 s: A resumes without server involvement; 60 s: full SFU reconnect, A's row closes then restores (`presence_restored`); 150 s: LiveKit gives up, A's client shows "disconnected", call stays LIVE, `leaveCall` sent as `connection_lost`; A clicks Join and is host again | `call ended by host leaving` for A's drop |
| S5 participant reconnect in grace | B offline 40 s, returns; repeat with B and C offline **together** 40 s while A stays | LIVE throughout; B's row restored | an `empty` ending |
| S6 empty expiry | C and B press Leave; A goes Offline and stays | LIVE for the grace (≈90 s); ends within ≈2 min of last departure with `termination_reason="empty"`, `unexpected=true`, **exactly one** `call.ended`; `terminated_total{reason="empty"}` +1 and `…_unexpectedly_total` +1 | ending sooner than the grace; two endings |
| S7 explicit termination | new meeting; A presses **End for everyone**; separately a new meeting where A presses **Leave** | End: ended at once, `host_ended` (in `terminated_total`, **not** `unexpectedly_total`), B/C see "ended"; a second End/reload changes nothing. Leave: ends with `host_left` (existing policy: a deliberate host Leave ends the call) | |
| S8 scheduled end | schedule the shortest duration the org's plan allows (≥5 min), start, keep B in | at `ends_at` (± one 30 s sweep) ends with `scheduled_end`, **not** counted unexpected; the "10 minutes left" notice appears only if the duration was long enough | |
| R1 lost-webhook phantom (reconciliation build; prefer staging) | on staging, point `webhook.urls` at a dead port while B is killed with `kill -9` on the browser | B marked absent on the next sweep, looks connected for one grace, then closed (`reconcile`/`closed` +1, one `participant_left` event); the *call* ends a further grace later only if nobody else is in it. On production validate only the safe half: three people for 10 min give `reconcile`/`marked` **0** and `closed` **0** | breaking the webhook path on live infrastructure |
| R2 SFU unreachable (staging only) | block messaging-svc → LiveKit API | `reconcile`/`sfu_error` rises and **nothing** else changes | any mark, close or ending |

**Recording and pass criteria.** Per scenario record call id, wall-clock times, the observer's `… call <id>` output, pass/fail against
*Expect*/*Must not* and the tester's own observation; a scenario passes only if tester experience **and** database/log evidence agree.
"Meeting no longer ends unexpectedly" = S2–S5 with **zero** unexpected endings; S3 shows the 12-minute refresh with the host's row restored;
S6–S8 end exactly once with correct reasons and unexpected/expected classification. Then watch for a week:
`messaging_meetings_terminated_unexpectedly_total{reason!="empty"}` should be ≈0 outside real inactivity and the `meetings.yml` alerts quiet.

## Rust port status

Status: **plan only. Nothing has been run against production and nothing in the repo deploys Rust messaging-svc.** The lifecycle fix is
implemented in both Go and Rust, but that does not make the Rust service deployable.

**Blockers (independent of the lifecycle work)**

| Blocker | Evidence |
|---|---|
| **External mail is not implemented in Rust and the service refuses to start with it on.** | `rust-services/messaging-svc/src/config.rs`: a valid `EXTMAIL_ENABLED=true` is refused with "EXTMAIL_ENABLED is not implemented" (test `enabling_ext_mail_is_refused_and_the_variable_is_named`). Production runs with external mail **on** (`external mail enabled workers=true`), a paid-plan feature. Listed as an approved exception (B1, review-by 2026-12-31) in `docs/migration/rust/RUST_APPROVED_EXCEPTIONS.txt`. |
| No compose override | `docker-compose.rust.d/messaging-svc.yml` does not exist (re-checked 2026-12-04); `RUST_DEFAULT_SERVICES` excludes it. |
| Parity audit predates later Go changes | the Go legacy source moved after the Rust port's snapshot (external mail, meeting limits). |

**Gates, in order (all required)**

| # | Gate | How checked |
|---|---|---|
| G1 | External mail ported, `EXTMAIL_ENABLED` accepted, its own tests green | out of scope here |
| G2 | Parity audit against the **current** Go service (not the 2026-11-23 snapshot) | diff API surface and event schemas |
| G3 | Lifecycle contract holds | `python3 scripts/check-meeting-lifecycle-contract.py` → OK (currently does not run; see below) |
| G4 | Rust unit tests | `rust-services/tools/dev/cargo.sh test -p messaging-svc` |
| G5 | Rust PostgreSQL integration tests | `rust-services/messaging-svc/tests/run-pg-tests.sh` (throwaway Postgres, RLS enforcing, no route out) |
| G6 | Go and Rust against the same real-LiveKit payloads | fixtures byte-identical (G3) and both parse them |
| G7 | Migration 0049 applied by the Go service first | `select 1 from information_schema.columns where table_name='call_participants' and column_name='sfu_missing_since'` |
| G8 | Image builds | `docker build -f rust-services/messaging-svc/Dockerfile .` from the repo root, tag `task-board/messaging-svc-rust:<sha>`; never reuse the Go tag |
| G9 | Disk/memory headroom, no concurrent deploy | `df -h /` ≥ 20 % free; `make prod-rust-status`; deploy lock free |

No source records results for G4/G5 against the current tree; the header of `config.rs` still says the Rust service was "written without a
compiler; never compiled or executed" — treat any "gates green" claim elsewhere as needing re-verification.

**Rollout (once G1–G9 are green) — every step is [WRITE]**

1. **Shadow.** Start the Rust image as a separate compose project on a non-routed port against a **restored copy** of `messagingdb`; run
   S1–S8 against it; compare `/metrics` label sets with Go (identical names and labels).
2. **Add the override** `docker-compose.rust.d/messaging-svc.yml` (image `…-rust`, build, healthcheck; env inherited) in a reviewed commit;
   do not touch `RUST_DEFAULT_SERVICES` yet.
3. **One replica.** `RUST_SERVICES=messaging-svc make prod-deploy` rolls both replicas; to canary one, recreate only
   `task-board-prod-messaging-svc-2` from the Rust override and leave `-1` on Go. Mixed replicas are valid for lifecycle (shared DB and
   contract); first confirm nothing else (external mail workers — Rust has none) is split across them.
4. **Watch 30 min** on the *Meeting lifecycle* dashboard: `messaging_meeting_lifecycle_transition_failures_total` flat,
   `messaging_meetings_terminated_unexpectedly_total{reason!="empty"}` ≈ 0, `…cleanup_operations_total{rule="reconcile",outcome="sfu_error"}`
   flat, no `call sweep failed` lines; one real meeting through S2/S3/S7.
5. Second replica; add `messaging-svc` to `RUST_DEFAULT_SERVICES` only after a week of clean metrics.

Abort and roll back immediately on: a meeting ending that no rule explains; `sfu_error` or transition failures sustained for 5 minutes; a
Rust container unhealthy; tester evidence disagreeing with database evidence.

**Rollback:** fast per-service — `make prod-fallback service=messaging-svc` (exists only once the override does); explicit tag —
`make prod-up service=messaging-svc IMAGE_TAG=<last-good Go tag>` (`3d28c0ce` pre-fix, `3d28c0ce-meetfix1` lifecycle fix without
reconciliation); reconciliation only — `CALL_PRESENCE_RECONCILE=false` and recreate. Data: nothing to undo (0049 is one nullable column no
older binary reads; no down migration; marked rows are ignored by old binaries and cleared by the next join; no Redis state). After a
rollback rerun the step-4 checks against Go and record why.

This plan does not deploy Rust, enable it by default, edit `RUST_DEFAULT_SERVICES`, or take a production backup (needs
`BACKUP_ENCRYPTION_KEY` from the owner).

## Contract check script

`python3 -I scripts/check-meeting-lifecycle-contract.py` (stdlib only, reads files, runs nothing). Despite its docstring it does **not parse this
Markdown**; it reads the Go and Rust sources and asserts they agree on:

* reconnect grace (`MeetingReconnectGrace` / `MEETING_RECONNECT_GRACE_SECONDS`), 1:1 grace (`HostGracePeriod` / `HOST_GRACE_PERIOD_SECONDS`),
  sweep tick (`CallSweepInterval` / `CALL_SWEEP_INTERVAL`; must be ≤ half the grace), presence skew; the `CALL_RECONNECT_GRACE_SECONDS`
  (default 90) and `CALL_PRESENCE_RECONCILE` (default true) variables;
* the termination-reason set, the seven metric names listed under *Observability*, and the label-set constants (`AllEndReasons`,
  `UnexpectedEndReasons`, `FailureRules`, `CleanupSeries`);
* every metric name used in `meeting-lifecycle.json` / `meetings.yml` exists in both implementations;
* presence of each rule (empty-call sweep, 1:1-only hostless rule, `room_finished` deferral, new-session presence restore, connection-lost
  leave, stale-join guard) and the reconciliation rules (candidates, `FOR UPDATE SKIP LOCKED`, `session_id IS NOT NULL`, room-scoped
  `roomAdmin` grant, kill switch, "the SFU could not be asked" ⇒ do nothing, marker cleared by token requests, unknown-state rejection,
  90 s minimum);
* the three real-LiveKit fixtures are byte-identical between Go and Rust; migration 0049 exists, is LF-only, lock_timeout-guarded and additive.

**Result on 2026-12-04 (run during this consolidation):** `FAIL` before reaching any assertion — `AttributeError: 'NoneType' object has no
attribute 'group'` in `rs_list("UNEXPECTED_END_REASONS")`. Cause: in `rust-services/messaging-svc/src/metrics.rs` the constant is formatted
`pub const UNEXPECTED_END_REASONS: [&str; 4] =` followed by a newline and `[`, while the script's regex requires `] = [` on one line.
This is a script/source-formatting mismatch, independent of this document (the script does not read it); the contract assertions after that
point were therefore not exercised. Fix is either rustfmt layout or a `\s*` in the regex — neither was changed here.

## Known limitations

* Nothing in the reconciliation / migration 0049 path has run against a snapshot or production; no unit/contract result is recorded as
  current in the sources.
* Go (production) and Rust are alternative implementations; only one serves a deployment. Rust is blocked (above).
* Reconciliation's worst-case lag for a phantom-only meeting is ≈ 2 graces + 2 sweep ticks.
* Redis holds no meeting state, so Redis loss cannot end or strand a meeting (by design).

## Related documentation

(merged from `docs/deployment/meeting-reconciliation-deploy.md`, `docs/deployment/rust-messaging-svc-meeting-lifecycle.md`,
`docs/operations/meeting-lifecycle-validation.md` and `services/messaging-svc/internal/livekit/testdata/README.md`.)
[DEPLOY.md](../DEPLOY.md), [DEPLOYMENT_AND_INFRASTRUCTURE.md](../operations/DEPLOYMENT_AND_INFRASTRUCTURE.md) (Rust-first deploy and release
pipelines), [../migration/rust/SERVICE_MIGRATIONS.md](../migration/rust/SERVICE_MIGRATIONS.md), [WEBSOCKET_ARCHITECTURE.md](WEBSOCKET_ARCHITECTURE.md).

## Last verified

2026-12-04 — consolidated from 6 source documents (the original contract plus the five merged ones). Re-checked in the tree: the contract
script was run (result above); `docker-compose.rust.d/messaging-svc.yml` is absent; `config.rs` still refuses `EXTMAIL_ENABLED=true`;
`scripts/meeting-validation-evidence.sh` exists; migration 0049 exists. Not re-verified against any live system.
