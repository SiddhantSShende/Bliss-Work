# Meeting lifecycle contract

Both implementations of messaging-svc — Go (`services/messaging-svc`, what production runs) and Rust
(`rust-services/messaging-svc`, not deployed) — must satisfy this contract. It is the spec the two sets of
tests (`services/messaging-svc/internal/store/calls_meeting_continuity_db_test.go` — Postgres-backed — and the unit tests in
`rust-services/messaging-svc/src/{store/calls_sweep,calls_sweeper,livekit,config}.rs`) are written against, and `scripts/check-meeting-lifecycle-contract.py` verifies that the two implementations agree on the
constants, termination reasons, metric names and label sets, reconciliation rules, the configuration variables, and the
real-LiveKit fixtures below. The Rust service has its own Postgres-backed tests
(`rust-services/messaging-svc/tests/meeting_pg.rs`, run by `tests/run-pg-tests.sh`) plus unit tests in
`src/{store/calls_sweep,calls_sweeper,livekit,config,metrics}.rs`.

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

A call moves to `ENDED` only through one of these, each stating its reason (metric label `reason`):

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

## Presence rules

* A token request (`JOIN`, `REFRESH`, `SWITCH`) sets `joined_at` if null and clears `left_at`.
* SFU `participant_left` closes the row **only** if its session id is the stored one (or none stored) — stale echoes are ignored.
* SFU `participant_joined` records the session id; when the session id **changes** it also clears `left_at` on a LIVE call
  (the new connection is proof of presence), unless the webhook's own `createdAt` shows the recorded departure came more than
  15 s after that connection formed (a stale join delivered out of order). A duplicate join has the stored sid and does nothing.
* A host who is gone does not stop a group call; a host who returns keeps their seat.
* The client reports `{"reason":"connection_lost"}` on `/leave` when LiveKit exhausts reconnecting: the row closes, nothing ends.

## Lost-webhook reconciliation (phantom participants)

A departure normally arrives as the SFU's `participant_left` webhook. When it is **lost** the roster row stays "connected" for
ever (a phantom): the call can never be seen as empty and stays LIVE until its scheduled end — or for ever without one.
The reconciler compares the roster with what the SFU reports and closes rows the SFU has stopped listing, under these rules:

1. **Never act on an unknown.** If `ListParticipants` fails or times out, nothing happens to that call this pass (not a mark, not a
   close). An empty answer is the truth only because an unknown room is `200 {"participants":[]}`; every other failure is an error.
2. **Never act on one observation.** The first pass that does not find a participant records `call_participants.sfu_missing_since`;
   a row is closed only when that marker is older than the reconnect grace **and** a fresh listing taken for that pass still does
   not show them. Every join path clears the marker: a token request (`JOIN`/`REFRESH`/`SWITCH`), a new SFU session, a pass that
   finds them present. A reconnect in flight therefore always wins.
3. **Only rows the SFU has confirmed once** (`session_id` set). A 1:1 on the P2P path, or a token minted and never used, has no SFU
   session, and the SFU's silence about it means nothing.
4. **Close the row, never the call.** Whether the call is then empty is the empty-call rule's decision, a further full grace later:
   a phantom-only meeting ends ≈ 2 graces + 2 sweep ticks after the lost webhook, and a mistake costs one participant a rejoin.
5. **Idempotent, atomic, replica-safe.** The call row is taken `FOR UPDATE SKIP LOCKED` (a second replica skips it); participant rows
   are locked `FOR UPDATE`; every UPDATE re-checks the state it was decided on (open, same `session_id`, marker present and old).
6. **It never re-opens a closed row.** A leave request closes a row slightly before the client drops its SFU connection, so a snapshot
   in that window would resurrect someone who just left. Presence is restored only by the join paths.
7. **Postgres only.** No Redis; no new source of lifecycle truth. Kill switch: `CALL_PRESENCE_RECONCILE=false`.

The SFU call is `ListParticipants` with a **room-scoped `roomAdmin`** grant (verified against v1.13.5: `roomCreate` alone and
`roomAdmin` without a room are both 401). That token can read one call's roster and do nothing else.

## What real LiveKit does (captured, not assumed)

`internal/livekit/testdata/` (and the identical `rust-services/messaging-svc/tests/fixtures/`) are payloads from a real
`livekit-server` v1.13.5 with real SDK participants:

* `createdAt` is a **quoted int64** in unix seconds; participant `state` is the enum **name** (`ACTIVE`, `DISCONNECTED`).
* On a deliberate refresh reconnect, `participant_left` (old sid) is delivered **before** `participant_joined` (new sid) — the race
  that stranded hosts.
* A `kill -9`'d client is declared dead by the SFU after **≈20 s**; `room_finished` follows the last departure by **≈20 s**
  (`departureTimeout: 20`), so any all-disconnect longer than that used to end the meeting.
* `ListParticipants` still shows a just-killed client as `ACTIVE` for those ≈20 s: the SFU's view lags, which is why the reconciler
  needs more than one observation.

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
| `room_finished` | `EndCallFromSFU(grace)` → outcome | `end_call_from_sfu(grace)` → outcome |
| Connection-lost leave | `LeaveCallConnectionLost` | `leave_call_connection_lost` |
| Duplicate events | idempotent (status guard, sid guard) | same |

## Observability

Every label value is from a closed set defined once per implementation (`AllEndReasons`, `UnexpectedEndReasons`,
`CleanupSeries`, `FailureRules` in Go; the same-named constants in `rust-services/messaging-svc/src/metrics.rs`) and every series is
registered at zero at start, so rate alerts have something to evaluate. Dashboard: `infra/observability/dashboards/meeting-lifecycle.json`;
alerts: `infra/observability/prometheus/rules/meetings.yml` (promtool-tested in `tests/rules/meeting_rules.test.yml`).

Metrics (both implementations, same names): `messaging_meetings_terminated_total{call_type,reason}`,
`messaging_meetings_terminated_unexpectedly_total{call_type,reason}`, `messaging_meeting_reconnections_total{call_type,reason}`,
`messaging_meeting_heartbeat_timeouts_total{call_type}` (the SFU's keepalive is the heartbeat; no app-level one exists),
`messaging_active_meetings`, `messaging_meeting_cleanup_operations_total{rule,outcome}`,
`messaging_meeting_lifecycle_transition_failures_total{rule}`. Existing: `messaging_call_dropped_total`, `messaging_call_reconnect_total`.

Structured logs carry `impl` (`go`|`rust`), `call_id`, `participant_id`, `previous_state`, `new_state`, `termination_reason`,
`sfu_event_at`, `decision`, `grace`. They never carry tokens, links or session secrets.

Alert idea: `rate(messaging_meetings_terminated_unexpectedly_total{reason!="abandoned"}[15m])` against `messaging_active_meetings`.

## Configuration

| Variable | Default | Meaning |
|---|---|---|
| `CALL_RECONNECT_GRACE_SECONDS` | 90 | nobody-connected grace before a group call is ended as empty; also the absence grace of reconciliation |
| `CALL_PRESENCE_RECONCILE` | true | lost-webhook reconciliation; `false` switches off the one rule that closes a participant row on the SFU's say-so |

Schema: migration `0049_call_participant_sfu_missing.sql` adds one nullable column, `call_participants.sfu_missing_since`
(additive, idempotent, no rewrite; binaries that predate it never read or write it, so a rolling deploy in either order is safe).
No Redis key. No API change that an older client or server cannot ignore (`/leave` takes an optional body).
