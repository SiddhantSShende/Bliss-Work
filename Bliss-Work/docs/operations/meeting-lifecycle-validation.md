# Controlled production validation: meeting lifecycle

**Status: prepared, NOT executed.** It needs real people on real browsers; nobody — least of all an automated session — should
invent users, meetings or credentials to stand in for them. Everything here is run by named humans with their own accounts, in
an org they choose, and the evidence is collected read-only with `scripts/meeting-validation-evidence.sh`.

What is being validated: the fix for meetings ending by themselves (`docs/architecture/meeting-lifecycle.md`). Which image is
live decides which scenarios apply — check first (§0).

## 0. Before anyone joins

| Check | How | Expect |
|---|---|---|
| Image | `docker ps --format '{{.Names}} {{.Image}}' \| grep messaging` | `…:3d28c0ce-meetfix1` (fix) or a later tag; **not** `3d28c0ce` (pre-fix) |
| Grace | `docker exec <replica> printenv CALL_RECONNECT_GRACE_SECONDS` | unset (= 90) or the value you intend |
| Reconciliation present | `scripts/meeting-validation-evidence.sh live` shows a real `marked_absent` column | column exists only once migration 0049 is applied; scenarios **R1–R2 apply only then** |
| Quiet host | `scripts/meeting-validation-evidence.sh live` | note any real LIVE calls; do not restart anything while they exist |
| Baseline | `scripts/meeting-validation-evidence.sh snapshot` | counters saved; re-run before each scenario |

People: **3 testers** (A = host, B and C = participants), each on their own machine/browser profile, plus **one observer** at a
terminal on the VM. A throw-away meeting titled `lifecycle validation <date>` in an org the testers own. The observer never joins.
Duration budget: about 50 minutes; S3 is a wall-clock wait of 15 minutes, so run S4–S6 *during* it.

Abort at once, and roll back (§4), if: a tester is ended out of a meeting that no scenario says should end; `messaging-svc`
becomes unhealthy; or any scenario's "must not" line below happens.

## 1. Scenarios

Each: do → expect → evidence (`… call <call-id>` on the observer's terminal; `SINCE=30m` narrows the log window).

**S1 — baseline.** A creates the meeting (no end time, or end ≥ 1 h), B and C join, all three unmute. *Expect:* three connected
rows; `messaging_active_meetings` = 1. *Must not:* any `call lifecycle transition` line for this call.

**S2 — host reload.** A presses F5 and rejoins from the same link. *Expect:* meeting stays LIVE throughout; A is `connected`
again within seconds; `messaging_meeting_reconnections_total{reason="presence_restored"}` +1; B and C never see "meeting ended".

**S3 — token refresh and a meeting past 13 minutes.** Leave everyone in for **15 minutes** (the room token lasts 15 min and the
client refreshes at ~12). *Expect:* at ≈12:00–12:40 each client briefly reconnects (a video blip); the call is LIVE at 13:00 and
15:00; `reconnections{presence_restored}` +1 per participant; `call_participant_stints` shows a closed and a reopened stint per
person near the 12-minute mark; **A's row has `left_at` NULL afterwards**. *Must not:* `reason="empty"|"one_to_one_gone"|"room_finished"`
terminations, and not a single `call ended`. This is the exact scenario that used to end meetings at ~12 min 20 s.

**S4 — temporary host network loss.** A sets the browser **Offline** (DevTools → Network) for, in turn: 20 s, 60 s, 150 s, going
online between each. *Expect:* with B and C still connected the meeting **never ends**, for any of the three. 20 s: A resumes
without any server involvement. 60 s: a full SFU reconnect; A's row closes then restores (`presence_restored`). 150 s: LiveKit
gives up, A's client shows "disconnected", and **the call stays LIVE** with `leaveCall` sent as `connection_lost` (no
`call ended by host leaving` line); A then clicks Join and is the host again. *Must not:* `call ended by host leaving` for A's drop.

**S5 — participant reconnects inside the grace.** B goes offline for 40 s, returns. *Expect:* meeting LIVE; B's row restored; no
`empty` ending. Repeat with B and C offline **together** for 40 s (simultaneous disconnections) while A stays: LIVE throughout.

**S6 — nobody left but the host drops too (empty expiry).** C and B press Leave. A goes Offline and stays offline. *Expect:* the
call stays LIVE for the grace (≈90 s) and ends within ≈2 min of the last departure with `termination_reason="empty"`,
`unexpected=true`, **exactly one** `call.ended`. Cross-check: `messaging_meetings_terminated_total{reason="empty"}` +1 and the same
for `…_unexpectedly_total`. *Must not:* an ending sooner than the grace; two endings.

**S7 — explicit termination.** New meeting, A, B, C in. A presses **End for everyone**. *Expect:* ended at once, `reason="host_ended"`
(counted in `terminated_total`, **not** in `unexpectedly_total`), B and C see "ended"; a second End/reload changes nothing.
Also: a new meeting where A presses **Leave** (not End) ends it with `host_left` (existing policy: a deliberate host Leave ends the call).

**S8 — scheduled end.** Schedule a meeting with the shortest duration the org's plan allows (≥ 5 min), start it, keep B in.
*Expect:* at `ends_at` (± one 30 s sweep) the call ends with `scheduled_end`, **not** counted as unexpected; the "10 minutes left"
notice appears only if the duration was long enough.

**R1 — lost-webhook phantom (only with the reconciliation build; prefer staging).** Simulating a *lost* `participant_left` in
production means breaking the webhook path, which is not acceptable on live infrastructure. Validate R1 on a staging stack
(`webhook.urls` pointed at a dead port while B is killed with `kill -9` on the browser), expecting: B marked absent on the next
sweep, still connected-looking for one grace, then closed (`reconcile`/`closed` +1, one `participant_left` event), and the *call*
ending only a further grace later if nobody else is in it. On production, validate only the safe half: a live meeting with three
people for 10 minutes produces `reconcile`/`marked` **0** and `closed` **0** (the reconciler never touches people the SFU lists).

**R2 — SFU unreachable.** Staging only: block messaging-svc → LiveKit API; expect `reconcile`/`sfu_error` to rise and **nothing**
else to change (no marks, no closes, no endings).

## 2. Recording results

For every scenario: the call id, the wall-clock times, the observer's `… call <id>` output, pass/fail against *Expect* and
*Must not*, and the tester's own observation of what they saw. A scenario passes only if **both** the tester's experience and
the database/log evidence agree.

## 3. Pass criteria for "meeting no longer ends unexpectedly"

S2–S5 pass with **zero** unexpected endings; S3 shows the 12-minute refresh with the host's row restored; S6–S8 end exactly once with
the right reasons and the right unexpected/expected classification. Then watch for a week: `messaging_meetings_terminated_unexpectedly_total{reason!="empty"}`
should be ~0 outside real inactivity, and the alerts in `infra/observability/prometheus/rules/meetings.yml` quiet.

## 4. Rollback

`make prod-up service=messaging-svc IMAGE_TAG=3d28c0ce` restores the pre-fix image. It is additive-schema-safe: migration 0049 only
adds a nullable column the old binary never reads. Reconciliation alone can be turned off without a rollback by setting
`CALL_PRESENCE_RECONCILE=false` on messaging-svc and recreating it.
