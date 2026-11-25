# Workspace analytics, project visibility, meeting duration governance (2026-11-25)

Uncommitted. Tests were run in throwaway containers (Postgres, Python 3.13, Go 1.26, Node 22) and removed
afterwards; nothing was built or installed on the host itself.

| # | Requirement | Status |
|---|---|---|
| 1 | Project Performance shows every project | Done, tested |
| 2 | "All time" analytics filter | Done, tested |
| 3 | Incomplete projects visible in every window | Done, tested |
| 4 | Completed projects visible to project members | Rule already correct; regression test + refresh fix added (see §3) |
| 5 | Meeting duration limits by plan | Done, tested |
| 6 | 10-minute meeting-ending notice | Done, tested (server + client); not exercised end to end through Kafka/ws-gateway |

## 1. Findings (existing implementation)

- **Analytics**: `task-svc/app/routes/tasks_analytics.py::workspace_overview`. The 10-project cap was backend-only
  (`ranked_ids[:10]`); the frontend renders what it gets. Projects were derived only from tasks whose
  `created_at` fell in the window, and the page showed its empty state whenever the window had zero tasks.
  Project lifecycle is `ACTIVE | COMPLETED` only (no archive/delete; "not started" = ACTIVE with no tasks).
- **Project visibility**: `projects_read.py::_AUTHORIZED_PROJECT` = creator OR sender/assignee of a task or schedule
  in the project. Identical for ACTIVE and COMPLETED. There is no project-members table.
- **Meetings**: messaging-svc (Go). All schedule endpoints share `parseSchedule` (only bound: 0..720 min). There is
  no meeting edit/reschedule endpoint; a series PATCH cannot change duration, so duration is set only at creation.
  Entitlement source of truth is auth-svc `billing/entitlement.py` (`TRIAL | PAID | COMPLIMENTARY`); `orgs.plan`
  and the JWT `plan` claim are retired and are NOT used.
- **Real time**: outbox → Kafka → ws-gateway (event-type allow-list) → client `queryBridge`; toasts are sonner.

## 2. Analytics (Req 1–3)

`tasks_analytics.py`: cap removed; `allTime=true` param (start = earliest task visible to the caller, empty
previous-period baseline so deltas/trends are null); Project Performance = tasks created in window ∪ ACTIVE
projects ∪ COMPLETED with `completed_at` in window, de-duplicated, non-admins limited by `_AUTHORIZED_PROJECT`.
Projects included only by the incomplete/completed rule have no in-window tasks, so they show whole-history
completed/total (not 0/0) and a null trend. KPIs, workload, activity and flow stay strictly window-bound. Ties
order by name then id. Frontend: "All time" pill (workspace analytics only), `allTime` sent instead of `from`,
empty state only when there are no tasks and no projects, Project Performance scrolls inside its card.

## 3. Completed projects (Req 4)

Decision: "members assigned to that project". That is what `_AUTHORIZED_PROJECT` already does, and a new test
(`test_completed_project_is_visible_to_every_assigned_member_but_nobody_else`) proves it for the creator, a
completed assignee, a LEFT assignee, an IGNORED assignee, with a non-member, another-org admin and a removed
assignee all denied (list and detail). I could not reproduce a creator-only defect in the backend. The one
real gap found is client-side: completing a project invalidates only the completer's cache, so other members
saw the project as ACTIVE until their 60 s cache expired. Opening Completed → Completed Projects now refetches.
If a member still cannot see a completed project, they are probably not assigned to anything in it (e.g. only a
channel member): send an example project and user.

## 4. Meeting limits (Req 5)

- Mapping: `PAID` / `COMPLIMENTARY` with access → 180 min; `TRIAL`, no access, suspended, or auth-svc unreachable → 60.
- auth-svc `GET /internal/v1/orgs/{id}/entitlement` gains `subscriptionType` and `access` (additive).
- messaging-svc `api/meeting_limits.go`: cached lookup (60 s; failures cached 15 s), `limitSchedule` applied in
  channel-call, meeting (incl. recurring) and scheduled/timed direct-call creation. An explicit duration above the
  cap → 400 `meeting_duration_exceeds_plan` (`details.maxMinutes`). "No end time" and "meet now" get
  `ends_at = start + plan maximum`, so the sweeper ends them. A plain one-to-one chat ring (no schedule, no
  duration) and ad-hoc conferences are not meetings and stay uncapped. Existing meetings are untouched.
- `GET /api/v1/meetings/limits` feeds the UI: ScheduleCallDialog offers only allowed lengths (3h on paid; "No end
  time" removed once the cap is known); NewMeetingDialog validates end − start with the plan message.
- Env: `MEETING_AUTH_URL` (default `http://auth-svc:8001`) and `MEETING_AUTH_INTERNAL_TOKEN`; falls back to
  `EXTMAIL_AUTH_*`, then `AUTH_INTERNAL_TOKEN`, which `.env.prod` already carries. If auth-svc cannot be reached every org reads as free.

## 5. 10-minute notice (Req 6)

- Migration `0048_call_ending_warning.sql`: `calls.ending_warned_for timestamptz` (idempotent).
- The 30 s call sweeper claims LIVE calls with `ends_at` within 10 min and `ending_warned_for IS DISTINCT FROM
  ends_at` (`FOR UPDATE SKIP LOCKED`, marks it in the same transaction), then emits `call.ending_soon` to everyone
  currently in the call through the outbox. A failed emit releases the claim so the next tick retries.
  Exactly once per end time across replicas; a moved end time re-arms it for the NEW end only; ended, cancelled,
  not-live and no-end calls are never warned. Delivery is therefore within the sweep interval (up to ~30 s after
  the 10-minute mark).
- ws-gateway allow-list (`contract.go`, and the not-yet-deployed Rust copy `contract.rs`) gains the type.
- Client: `queryBridge` → `meetingEndingNotice.ts` (sonner, top-right, 4.5 s, no close button, id = `callId:endsAt`,
  de-duplicated per page and across tabs through localStorage). `useMeetingEndingNotice` in `CallRoom` reconciles
  from the server `endsAt` for late joiners and reconnects (one notice, same key). Never from the reconnect replay.

## 6. Tests run

| Suite | Result |
|---|---|
| task-svc `test_workspace_overview_analytics.py` + `test_project_completion.py` (real Postgres) | 38 passed (11 new) |
| auth-svc `test_internal_org_entitlement.py` | 13 passed |
| messaging-svc `go build ./...`, `go vet` (api, store, config, cmd) | clean |
| messaging-svc new unit tests (limits) + 5 new DB tests for the ending-soon claim | passed |
| messaging-svc `./internal/api` (full package), `kafka`, `livekit`, `middleware`, `readcache`, `recurrence` | passed |
| ws-gateway `internal/contract`, notification-svc `internal/consumer` | passed |
| app `tsc --noEmit` | 1 pre-existing error (`InviteImportDialog.test.tsx`) |
| shared vitest | 303 passed |
| app vitest (full) | 2981 passed, 7 failed (see below) |
| `scripts/check-locales.mjs` | OK (9 locales) |

Failures not caused by this work: messaging-svc `TestChannelSeen*`, `TestChannelReadCursor*` and
`TestMigrate_UpgradeFromProductionSchema` fail identically on unmodified `HEAD`; `extmail/syncer` hung
(10 min timeout) and `internal/media` needs `packages/shared/fixtures` outside the mount, so neither was
usable here. The 7 app failures (`adhocCall`, `client.staticMap`, `notification.kinds`, `Settings.theme`) are in
files this change does not touch; four are jsdom/Node errors (`URL must be of scheme file`, `object.stream is
not a function`). They were not re-run against `HEAD`.

Not verified: sonner's per-toast `position: "top-right"` against the single bottom-right `<Toaster>` (supported in
the pinned sonner ^1.7 as far as I know, but not looked at in a browser), the full Kafka → ws-gateway → client
path, desktop (Electron) rendering, and the Python/Go behaviour against a production-shaped database.

## 7. Deployment

1. auth-svc (new fields; old messaging-svc ignores them). 2. messaging-svc (migration 0048 runs at boot; new
code reads the auth-svc fields; without them everyone is capped at 60). 3. ws-gateway (allow-list; until then
`call.ending_soon` is dropped, harmlessly). 4. task-svc. 5. Web + desktop frontends.
Worker/service restarts only; no env change required if `AUTH_INTERNAL_TOKEN` is in messaging-svc's env.
