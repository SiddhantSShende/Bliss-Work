# Member activity record

What BlissWork records about how people work, who can see it, how long it is
kept, and how to operate it.

Owned by `telemetry-svc` (Python/FastAPI, port 8006, database `telemetrydb`).

**Last verified:** 2026-11-05 against the working tree (code and migrations only — not a running system, not a Windows desktop).

---

## 1. What is collected

| Signal | Source | Trust |
|---|---|---|
| Sign-in, sign-out, workspace switch | `auth.events`, emitted by auth-svc in the same transaction as the state change | **server-observed** |
| Messages sent, tasks allocated / acknowledged / completed / reviewed, forwards, blocks | `messaging.events.v1`, `task.events.v1` | **server-observed** |
| Section visited and dwell time, focus/blur, idle, heartbeat | client beacon (`POST /telemetry/beacon`) | self-reported |
| Refused screen-capture attempts (`screenshot.attempted`, category `security`) | client beacon, from whichever host detected it | self-reported |
| Foreground application (executable name) and OS idle time — **Windows desktop only** | `apps/desktop/src/main/activity-tracker.ts` → renderer → the same beacon, as `app.focus` / `os.idle` events (§7) | self-reported |
| Active / idle / away / in-meeting **intervals** from keyboard and pointer activity — times and state tokens only | the cursor engine in every client → `POST /telemetry/intervals` (§10) | self-reported, and **primary** wherever it exists |

`source` is stored on every row and rendered distinctly in the UI and the
export. Server-observed rows are derived from events the services emitted while
doing the work and cannot be forged, suppressed or inflated by a client;
everything else is a claim made by software running on the member's machine.
**That distinction is load-bearing the moment anyone uses this screen to make a
decision about a person.**

### Window titles, sites visited — not collected

Earlier versions collected window titles (encrypted, behind a per-machine
consent) and sites visited (browser extension). Both were removed on 2026-09-07
(commit `10d17352`, "remoing external activity tracking"): the desktop hands
over an executable name and timestamps only, and there is no extension. The
`Source` value `extension`, the `ingest_tokens` table and the `site_usage_daily`
rollup table are **leftovers of that design** — still in the schema (and still
purged on org deletion), but nothing in `app/` reads or writes them. `detail_enc`
is still in use, for the encrypted message preview.

### Not collected, deliberately

- **Full URLs in aggregates.** The registrable domain is stored in the clear
  because every aggregate groups by it; the path lives encrypted and is only
  ever read one row at a time on the timeline.
- **Message bodies.** A preview of the first 120 characters is stored, encrypted
  — never the conversation. Structured payloads (media, locations) are reduced
  to their readable prefix ("🖼️ 3 photos"), so attachment ids and shared
  coordinates cannot reach the telemetry store even though the raw body rides
  the Kafka event.
- **Names and email addresses.** `telemetrydb` holds `user_id`s only; the client
  joins them against auth-svc's directory. A compromise of this database yields
  behaviour without identity.

## 2. Who can see it

One function, `app/routes/subject.py::resolve_subject`, is the entire
enforcement point:

- every member may read **their own** record (`/telemetry/members/me/*`, or
  Settings → Activity, `/app/settings/activity`);
- only an `org_admin` may read **anyone else's**;
- the org-wide views (`/telemetry/org/summary`, `scope=org` export) are
  admin-only via `require_admin`.

Members are told, in the product, that this exists — a notice in the Members
list and a permanent entry in Settings. That is a deliberate product decision,
not decoration: monitoring people without telling them is unlawful in much of
the world and corrosive everywhere else.

## 3. Retention — and the separate question of visibility

Two different windows. Confusing them is the easiest mistake to make here.

**Visibility (`VISIBLE_WINDOW_DAYS`, default 7)** is how far back the
per-event detail can be *browsed*: the member timeline and the session list.
Those are the intrusive surfaces — a minute-by-minute record of one named
person — and there is no operational reason to scroll a quarter of them. It is
enforced server-side by clamping the query, not by the range picker, so the
limit holds for anything talking to the API. It deletes nothing.

Aggregates are deliberately **not** bounded by it. `/telemetry/summary`,
`/telemetry/org/summary` and the export answer "how has this workload trended",
which needs the longer arc, and they expose totals rather than a play-by-play.

**Retention** is how long the data is *kept*:

- **Raw events: 90 days** (`RAW_RETENTION_DAYS`). `activity_events` is
  partitioned by day, so expiry is a `DROP TABLE` rather than a multi-million-row
  `DELETE` competing with every other service for autovacuum.
- **Daily rollups: kept forever.** `activity_daily` and `app_usage_daily` (the
  `site_usage_daily` table is no longer populated — §1) are what make a year-over-year chart possible after the
  events behind it are gone.
- **Sessions: 90 days** after they end.
- **Cursor-primary intervals (`source=cursor_primary`): `INTERVAL_RETENTION_DAYS`
  (default 90 days).** A reconciled row is eligible after that age; an
  unreconciled row is protected until the 2x safety valve (180 days by default).
- **Derived intervals (`legacy_os`, `legacy_renderer`, `server_derived`):
  `DERIVED_INTERVAL_RETENTION_DAYS` (default 30 days).** This setting may not
  exceed `INTERVAL_RETENTION_DAYS`. Reconciled rows are eligible after 30 days;
  unreconciled rows are protected until the 2x safety valve (60 days by default).
  `activity_daily` rollups remain after interval inputs are deleted. The table
  is not partitioned; see §10 and the Phase 8 report.
- **Kafka dedup keys: 7 days.**

> **Setting names — verified 2026-11-05.** `telemetry-svc` reads its settings with
> no environment prefix (`app/config.py`: `SettingsConfigDict(env_file=None,
> extra="ignore")`), so the variables include `RAW_RETENTION_DAYS`,
> `VISIBLE_WINDOW_DAYS`, `INTERVAL_RETENTION_DAYS`, and
> `DERIVED_INTERVAL_RETENTION_DAYS`. Checked by instantiating the real `Settings` class:
> `RAW_RETENTION_DAYS=7` gives 7; `TELEMETRY_RAW_RETENTION_DAYS=7` gives 90 (ignored).
> `.env.prod.example` used to set the **prefixed** name (`TELEMETRY_RAW_RETENTION_DAYS=90`); compose does not remap it, so editing that line in `.env.prod` would have
> **silently not changed retention**. *Verified on the production host 2026-11-05:* the live `.env.prod` and the running `telemetry-svc` carry only the prefixed name, so the
> effective retention today is the code default, 90 days — equal to the intended value, so nothing is wrong today. **Phase 8 (2026-11-05):** the template now ships
> `RAW_RETENTION_DAYS=90`, `INTERVAL_RETENTION_DAYS=90`, and
> `DERIVED_INTERVAL_RETENTION_DAYS=30`; `tests/test_config_env_names.py` pins
> the unprefixed names, defaults, and retention constraints. The live `.env.prod` was deliberately
> not touched; to make it match, rename the key there and recreate `telemetry-svc` (an authorized operator step, Phase 8 report §9).

## 4. The nightly jobs

Both are systemd timers; `infra/systemd/` is the source of truth.

| Unit | When | What |
|---|---|---|
| `blisswork-telemetry-rollup.timer` | 01:30 UTC | Rolls yesterday into the daily aggregates. **Before** the 02:30 backup, so each dump contains the day that just closed. |
| `blisswork-telemetry-prune.timer` | 04:30 UTC | Drops expired raw partitions. **After** the backup and after the 04:00 attachment GC — this job deletes data, so the most recent dump must predate it. |

**The prune refuses to run** if a day it is about to drop was never rolled up,
and exits non-zero so the unit goes red. Rollups are the only thing that
survives, so dropping an unrolled day destroys it permanently and silently. If
that fires:

```bash
ROLLUP_DAY=YYYY-MM-DD bash scripts/telemetry-rollup.sh
```

Backfill a range, or re-check without deleting:

```bash
ROLLUP_FROM=2026-07-01 ROLLUP_TO=2026-07-31 bash scripts/telemetry-rollup.sh
PRUNE_DRY_RUN=1 bash scripts/telemetry-prune.sh
```

## 5. First deploy

`infra/postgres/init/*` runs ONCE, on an empty data volume. Production's
Postgres was initialized long ago, so the database and role must be created by
hand — this is the single most likely way for the first telemetry deploy to
fail:

```bash
TELEMETRY_DB_PASSWORD='…' bash scripts/create-telemetry-db.sh   # idempotent
# then set TELEMETRY_DATABASE_URL in .env.prod to match, and:
make prod-deploy

sudo cp infra/systemd/blisswork-telemetry-*.{service,timer} /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now blisswork-telemetry-rollup.timer blisswork-telemetry-prune.timer
```

The role must be a **non-superuser that owns the `public` schema**. Postgres
lets a superuser bypass Row-Level Security entirely, so a service connecting as
`taskboard` would read every org's activity with the per-org policies silently
doing nothing. `create-telemetry-db.sh` verifies both properties and refuses to
report success otherwise.

## 6. Operating notes

- **The beacon is the highest-frequency JSON POST in the product** — a batch per
  open client every 30s. It is exactly the shape OWASP CRS anomaly scoring trips
  on. If beacons start 403ing, add a scoped exclusion keyed on
  `REQUEST_URI "^/api/telemetry/beacon"` in
  `infra/caddy/coraza/rules/99-tuning.conf` rather than lowering the paranoia
  level globally.
- **The Kafka consumer starts at `latest`, never `earliest`.** A fresh consumer
  group on `earliest` would replay every event these topics have ever held into
  partitions that were never created for those dates. Telemetry starts when it
  is switched on; it is not a backfill tool.
- **Rollup days are `ROLLUP_TIMEZONE` days** (default UTC). Changing it later
  requires recomputing every rollup, so decide while the history is short.
- **`telemetrydb` is in the nightly backup** (`scripts/backup-db.sh`).

## 7. Desktop app and idle tracking (Windows only)

*Verified in code 2026-11-05; not observed on a running desktop.*

- **Where.** `hasOsActivityTracking()` is true only on `win32`
  (`apps/desktop/src/shared/os-activity.ts`). macOS and Linux desktops record no
  foreground-application activity. Their active/idle time comes from the
  cursor-activity engine in the renderer (§10): on macOS it reads the OS idle
  counter through `main/os-input.ts`; on Linux it uses window events only, because
  the OS counter is not trustworthy under Wayland.
- **What.** `activity-tracker.ts` polls the foreground window (every 3 s) and the
  OS idle counter, and closes *spans*. A span on the wire is `{kind: "app", name,
  startedAt, endedAt, durationMs}` or `{kind: "idle", …}` — the executable name,
  **never its path, a window title, a URL or content** (`activity-outbox.ts`
  `toWire`).
- **How it travels.** Main never talks to the backend. Spans wait in a bounded
  in-memory outbox (500 spans, oldest dropped); the renderer collects them
  (`activity:drain`) and feeds its `TelemetryQueue`, which sends them through
  the ordinary **session-authenticated** `POST /telemetry/beacon`
  (`packages/app/src/lib/activitySpans.ts`). Spans are tagged with their owner
  and are discarded, not handed on, if a different user signs in.
- **Control.** Tracking starts when a user is signed in and stops on sign-out
  (`ipc-auth.ts`). **No per-machine consent switch exists in the code** — the
  earlier "opt-in per machine" design went with the removed agent. Members are
  told by `ActivityNotice` and can see their own record under My activity.
  Whether that notice-only basis is acceptable for the markets BlissWork is sold
  in is a legal/product decision this document cannot make: **needs owner review**.
- **No pairing tokens.** There are no agent secrets, no pairing endpoints and no
  token revocation on `user.removed` / `user.deactivated`: the consumer
  deliberately ignores membership-lifecycle events (`event_map.py`).

## 8. Removed: browser extension, device pairing, macOS sensor

Removed 2026-09-07 (`10d17352`): the browser extension (`apps/extension`), the
pairing-token agent API (`routes/agent.py`), the desktop `activity-agent.ts`, and
`macos-permissions.ts` with its Screen Recording onboarding. The previous text of
this section (the macOS permission and degradation design, and its unverified
status) is recoverable with `git show 8e2fe50a:Bliss-Work/docs/TELEMETRY.md`.
**Nothing about macOS foreground-application tracking is implemented today**; if
it is ever rebuilt, start from that history, and note that the macOS behaviour it
describes was never run on a Mac.

## 9. Right to erasure

The per-org DEK model applies here as it does elsewhere: deleting an org's
`org_keys` row makes every `detail_enc`, `ip_enc` and `user_agent_enc` value
permanently unreadable in O(1). The timeline degrades gracefully — surrounding
metadata still renders, and the undecryptable detail is simply absent rather
than 500ing the page.

## 10. Cursor-primary measurement

*Implemented 2026-11-05; verified against a scratch Postgres and jsdom — not deployed, and never run on a real Windows, macOS or Linux desktop. Full design, evidence, platform matrix, measurements and checklist: [CURSOR_PRIMARY_TELEMETRY_IMPLEMENTATION.md](CURSOR_PRIMARY_TELEMETRY_IMPLEMENTATION.md).*

Every client runs one shared engine (`packages/shared/src/activity/`) that turns keyboard and pointer activity into non-overlapping **ACTIVE / IDLE / AWAY / MEETING / FOCUS intervals** and sends them to `POST /telemetry/intervals`. It is the **primary** source of activity time; the legacy beacon counters are restated by the server as lower-ranked intervals and are consulted only for instants the cursor engine did not observe. `app/reconcile.py` is the only place that decides precedence, and it never adds durations: two sources or two devices describing the same minute produce one minute.

- **Stored:** state, source, start/end, confidence, evidence *tokens* (`pointer`, `click`, `key`, `os_idle`, …), an away reason, an optional task id, a platform label. **Never:** coordinates or paths, screenshots, keystroke or clipboard contents, window titles, URLs. The schema has no column for them and the API rejects unknown fields.
- **Where it lands:** `activity_intervals` (forced RLS, migration `0013`); reconciled day totals go in new `activity_daily.rec_*` columns. Days that were never reconciled keep reading their legacy columns unchanged, and a range containing both is labelled `mixed`.
- **Org control:** `GET`/`PUT /telemetry/settings` (read: any member; write: org admin) — an on/off switch and the idle threshold (60–3600 s). Off stops new measurement for everyone in the org; nothing already recorded is touched. **The switch defaults to ON** (`org_tracking_settings`: no row means enabled, `interval_tracking_enabled DEFAULT true`, threshold 300 s), so every org is measured until an admin turns it off; there is no per-member or per-machine consent step (verified 2026-11-05 in migration `0013` and the code — see the open consent decision in §7). The column is `interval_tracking_enabled` (the companion document calls it `enabled`).
- **Limits:** 60 requests/min per user, 200 intervals per request, **10,000 stored intervals per user per 24 h** (`MAX_INTERVALS_PER_USER_DAY`); `FIRST_BEAT_MAX_CREDIT_MS` (120000) and `MAX_NEW_SESSIONS_PER_MINUTE` (10) bound what a brand-new legacy session may claim.
- **Volume and late delivery.** A seeded 8-hour device-day measured about
  960–1,920 legacy-derived rows versus 57–105 cursor-primary rows; this is a
  test workload, not production traffic. Derived rows now have the shorter
  30-day default while cursor-primary rows retain 90 days. The nightly prune
  keeps unreconciled inputs through their respective 2x safety valves, then
  deletes them; daily rollups are retained. The late-arrival rollup does not
  recompute a day outside the derived retention window, since its original
  inputs may already have expired. `activity_intervals` remains unpartitioned:
  partitioning was evaluated and deferred, and production growth and vacuum
  behavior remain unmeasured. See [the Phase 8 report](CURSOR_PRIMARY_TELEMETRY_PHASE_8_REPORT.md).
- **Self-reported.** A modified client can claim ACTIVE for every minute it is connected; the wall-clock bound limits the damage, it does not prove presence. Do not use these figures as the sole basis for a decision about a person.
