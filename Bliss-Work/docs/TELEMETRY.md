# Member activity record

> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `docs/CURSOR_PRIMARY_TELEMETRY_IMPLEMENTATION.md` | [Cursor-primary activity measurement](#merged-record-cursor-primary-activity-measurement) | `ba83eab429f5e661` |


What BlissWork records about how people work, who can see it, how long it is
kept, and how to operate it.

Owned by `telemetry-svc` (Python/FastAPI, port 8006, database `telemetrydb`).

**Last verified:** 2026-11-05 against the working tree (code and migrations only — not a running system, not a Windows desktop).

**Updated 2026-12-23:** the organisation switch now also gates the raw client-reported capture events (§11), and Sections 1, 7 and 10 carry factual corrections. The Python and Rust implementations were changed together; the Rust half has **not been compiled or run** (§11.5).

---

## 1. What is collected

| Signal | Source | Trust |
|---|---|---|
| Sign-in, sign-out, workspace switch | `auth.events`, emitted by auth-svc in the same transaction as the state change | **server-observed** |
| Messages sent, tasks allocated / acknowledged / completed / reviewed, forwards, blocks | `messaging.events.v1`, `task.events.v1` | **server-observed** |
| Section visited and dwell time, focus/blur, idle, heartbeat | client beacon (`POST /telemetry/beacon`) | self-reported |
| Refused screen-capture attempts (`screenshot.attempted`, category `security`) | client beacon, from whichever host detected it | self-reported |
| Foreground application (executable name) and OS idle time — **Windows desktop only** | `apps/desktop/src/main/activity-tracker.ts` → renderer → the same beacon, as `app.focus` / `os.idle` events (§7). **Stored only while the organisation's tracking switch is on (§11)** | self-reported |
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

### 6a. Heatmap time zones and half-hour slots (2026-12-05)

**The rule.** UTC is the only canonical storage and bucketing basis. The server never decides what hour "9 AM" is for a
viewer; every viewer sees activity in their own zone, converted in the client with the zone database.

**What is stored.** `activity_daily.rec_by_slot` (migration `0015_rec_by_slot.sql`, additive, nullable): sparse jsonb
`{"<slot index>": active_ms}` of the *reconciled* day. Slot `i` covers the real instants
`[window_start + i*30min, window_start + (i+1)*30min)`; `window_start` is the stored day's start in `ROLLUP_TIMEZONE`
(00:00 UTC in production, so 48 UTC half-hours; a 25-hour local day in a non-UTC rollup zone has 50). Values are
millisecond overlap durations of the reconciled timeline, so the slots of a day sum to exactly `rec_active_ms`. Written by
`reconcile::summarize` (Rust) / `reconcile.summarize` (Python) and refreshed by the same idempotent roller as every other
`rec_*` column. **NULL means not measured**: every row reconciled before 0015 and every legacy row. It is never derived from
`rec_by_hour` and never padded.

**What the API returns** (member summary only; the org-wide summary omits it): `timeZone` (the rollup zone that keys
`days`), `bucketSizeMinutes: 30`, `bucketBasis: "UTC"`, and `dailySlots: [{date, startsAt, activeSlots, measurement}]`.
`activeSlots` is a dense array (48 on an ordinary day) or `null` for a day that was not measured in half-hours.
`hourly` is unchanged (UTC-hour-of-day by UTC weekday) and is **not viewer-local**; no client may label it as clock hours.

**What the client does** (`packages/app/src/features/member/heatmapSlots.ts`): for each measured slot, take the instant
`startsAt + i*30min`, resolve its weekday and local half-hour with `Intl.DateTimeFormat({timeZone})` (so IST +5:30, DST
and other offsets use the real rules, never `hour + offset`), and add the slot to that cell. A slot is placed by its
midpoint: exact for any zone whose offset is a multiple of 30 minutes; in a quarter-hour zone (Nepal +5:45) a slot goes to the local
half-hour holding its midpoint (≤ 15 minutes of display displacement, total preserved). The default working window is the named
`DEFAULT_WORKING_WINDOW` (09:00–19:00 local, 20 columns); "outside these hours" is `total − inside` computed on the same
converted grid. Days with `activeSlots: null` are counted and named in the caption, never filled in.

**Backfill.** Days that still have raw `activity_intervals` get slots by re-running the idempotent rollup
(`python -m app.jobs.rollup --from=YYYY-MM-DD --to=YYYY-MM-DD` / the Rust `rollup` subcommand); repeated runs overwrite, never
add. Days whose raw intervals are gone, and legacy days (whose `by_hour` is a start-hour allocation that mixes span kinds),
stay NULL and the dashboard says so. A backfill is a production write and needs explicit authorisation.

**Why this was built (investigation, 2026-12-05).** Status: the investigation was read-only analysis (production DB read through a
session forced to `default_transaction_read_only=on`; SELECTs only); the fix below is **Implemented/unverified in production —
uncommitted source, not deployed, migration 0015 not applied in production** (as of 2026-12-05; re-check before relying on it).
- *Root cause (confirmed in code and data).* Capture and the reconciled rollup were correct. Production runs
  `ROLLUP_TIMEZONE=UTC`, so `activity_daily.rec_by_hour` is keyed by **UTC hour of day**, and the summary API returned a 7×24
  grid with no time zone. The deployed web bundle (built 2026-11-25 11:10 UTC, from the `WorkHeatmap` in
  `MemberAnalyticsCharts.tsx` at HEAD) drew `grid[weekday][9..18]` — ten hourly columns — under "9 AM … 6 PM" labels, i.e. **UTC
  hours labelled as the viewer's clock hours**. There was no double conversion; the conversion was missing at the last hop.
- *Reproduction.* For the affected member (identified by numeric match against the screenshot totals, not by viewing it) over
  2026-11-30 → 2026-12-05: independent recomputation from 4,439 raw `activity_intervals` rows gave 34.06 h active, **all inside
  09:00–19:00 IST and 0.00 h outside**, ~16.3 h at or after 14:00 IST; stored `rec_*` rows gave 33.85 h active / 3.68 h idle (the
  0.21 h gap is the still-open Saturday row). The "19 h more active outside these hours" caption is `total − shown` on the UTC grid:
  33.847 h − 14.894 h (UTC hours 9–18) = 18.953 h. Stored active time sat in UTC hours 3–13 (IST afternoon 14:30–19:00 = UTC
  9:00–13:30, drawn under the morning labels; nothing in UTC 14–18, so the right half of the grid looked empty).
- *Ten vs twenty columns.* Not a cache artefact (`index.html` is no-cache, assets are content-hashed): the served bundle simply
  predated the half-hour edit, and the API then carried only 24 hourly slots, so half-hour slots could not exist.
- *Do not "fix" it with `ROLLUP_TIMEZONE=Asia/Kolkata`.* The Rust service refuses any non-UTC value at startup
  (`config.rs`, owner decision D-T1), the setting is org-wide, it re-keys all history, and one org has viewers in many zones.
  Half-hour slots (not hours) are required because IST is +5:30.
- *Invalid assumptions in the earlier uncommitted "20-slot / rollup / queue" edits* (all discarded or superseded; none was ever
  built or deployed): (1) the heatmap indexed `grid[d][hour − 9]`, so it read UTC hours 0–9, copied each hourly value into two
  half-hour slots (45.4 h shown from a 33.85 h dataset, "outside" caption vanishing) and mis-ordered the labels; (2) the Python
  `rollup.py` `hours` CTE referenced a select-list alias in the same list (`column "bucket_hour" does not exist`), and once
  repaired was 60× wrong in units, dropped all but the last event per hour (`jsonb_object_agg` over per-event rows), created a
  spurious empty bucket for events ending on the hour and lost midnight-crossing events; (3) the `telemetryQueue.ts` flush change
  removed sent events/counters only after a successful send but kept the failed payload as `pendingRetry`, so legacy
  `activeMs/idleMs` were re-sent (double-counted) after any failed flush. `rollup.py` is back at HEAD (verified: no diff, 2026-12-05).
- *Allocation behaviour that stays.* The reconciled path is overlap-based and correct for the zone it is given (checked with
  IST test intervals: 9:30–10:30 IST → 30 min in each of two IST hours, but 60 min in a single UTC hour). The production Rust
  legacy rollup (`rust-services/telemetry-svc/src/workers.rs`, `EXTRACT(HOUR FROM occurred_at AT TIME ZONE $2)` + `SUM`)
  still assigns a span's **whole duration to its start hour** and mixes span kinds (a 2.5 h span starting 11:45 became
  `{"11": 9000000}`); that is why legacy `by_hour` is never drawn on the heatmap.

**Data-quality limits** (state of the member week above; other members and orgs were not recomputed, but the UTC-axis defect
applied to every viewer outside UTC).
- Source disagreement is real: the same week reads `cursor_primary` ACTIVE 33.81 h, `legacy_os` 34.31 h, `legacy_renderer`
  15.35 h; legacy `activity_daily.active_ms` for the week was 15.27 h because it counts only time inside the BlissWork window.
  A "live counter vs report" difference is therefore a different quantity, not a reconciled-report bug. 3 of 151 daily rows since
  2026-11-05 were still legacy; a range mixing legacy and reconciled days sums incompatible bases (the heatmap now counts and names
  unmeasured days instead).
- `days`, `weekdayAverages` and `activityBuckets` remain keyed by **UTC date**, while the client sends viewer-local `from/to`
  dates; harmless unless a viewer is active across the UTC midnight (05:30 IST). Only the heatmap and the peak-hours label
  are viewer-local. The Rust `time_zone` field is hard-coded `"UTC"`; Python echoes `settings.rollup_timezone`.
- Capture gaps seen (hypotheses, cause not established): one 54-minute unobserved hole and three short ones on Monday 2026-11-30,
  one 29-minute hole on Friday; the last legacy span at app quit lives only in the desktop main-process in-memory outbox.
  AWAY time (21.1 h, lock/suspend/quit) is excluded from active and idle by design.
- Quarter-hour zones (Nepal +05:45) displace a slot by up to 15 minutes in the display; DST fall-back folds the repeated hour
  into one cell, spring-forward leaves the skipped hour empty.
- Queue gaps not closed by this work: `telemetryQueue.ts` is in-memory only (a crash loses pending data), has no retry cap or
  backoff, and gives no flush guarantee at shutdown. The freeze-before-await correction was applied to the working tree by a
  concurrent session (not by this work; it, and the proposed diff `docs/telemetry/BLISSWORK_PHASE6B_TELEMETRY_PROPOSED_FIX.diff`, are
  that session's to commit); 48 tests (`telemetryQueue.test.ts`, `telemetry.test.tsx`) were reported passing. The queue feeds the
  legacy counters only, not the interval path behind the heatmap.

**Verification status** (figures are the remediation session's own report of 2026-12-05; **not re-run when this section was
written**). Rust `cargo test -p telemetry-svc --lib` 113 passed / 1 ignored; Rust Postgres integration (`--ignored`) all passed
including two new slot tests; Python telemetry-svc suite 216 passed plus a real-Postgres `rec_by_slot` integration test (1 passed,
rolled twice, identical); vitest `features/member` + i18n 193 passed (34 new), shared `activitySummary` 6 passed; `tsc --noEmit`,
eslint, `check-locales`, `check-migrations` clean; a production `vite build` with placeholder `VITE_*` succeeded and the bundle
no longer contains the 10-column heatmap. The regression fixture
(`packages/app/src/features/member/__fixtures__/memberWeekSlots.json`, sanitised, no ids) asserts 34.061 h raw, 0 h outside
09–19 IST and ~16.3 h after 14:00 IST. **Not run:** browser/visual check, multi-time-zone browser matrix, Windows/Electron run,
a live Rust↔Python differential, large-org load test (client conversion cost is O(days × 48) cached `Intl` calls; unmeasured), and
`check-migration-backcompat` (it cannot see an untracked file; additivity was checked by reading and by applying to throwaway
Postgres twice). The live API JSON for the investigated request was never captured; the `hourly` grid was reproduced from stored rows.

**Tree check, 2026-12-05.** Present and consistent with the above: `services/telemetry-svc/migrations/0015_rec_by_slot.sql`
(single `ADD COLUMN IF NOT EXISTS rec_by_slot jsonb`), Rust `reconcile.rs` (`Totals.by_slot`), `reconcile_store.rs` and
`analytics.rs` (`rec_by_slot::text`; org-wide reads select `NULL`), Python `reconcile.py`/`reconcile_store.py`/`analytics_sql.py`/
`analytics_dto.py`, `heatmapSlots.ts` (`DEFAULT_WORKING_WINDOW` = 09:00–19:00, `toLocalSlotGrid`, `windowSlotRange`,
`windowSplit`, `peakLocalHours`, `slotLabel`) and `WorkHeatmap` using it; strings added to the `members.json` locales. All of
it is uncommitted/untracked in the working tree.

**Deploy order and authorisation** (all steps are production writes — **[AUTH]**; nothing here has been run). Remaining before
deploying: a browser check in IST and one other zone; rebuild of the `telemetry-svc-rust` image and the web bundle; a decision on
committing the concurrent-session queue changes; an agreed rollout window. Do not push to `Prod-Sid` casually: a push triggers
auto-deploy.
1. **[AUTH]** Apply migration 0015 (additive; safe before any code; old code ignores the column).
2. **[AUTH]** Deploy the Rust telemetry-svc (the image running on 2026-12-05 was built from `3d28c0ce`, which has none of this).
3. **[AUTH]** Deploy the web bundle.
4. **[AUTH]** Backfill: re-run the idempotent rollup for each day with surviving raw intervals (e.g. from 2026-11-30), then
   confirm the sample member shows 0 h outside 09–19 IST. Until then reconciled days written before 0015 render as "not measured".
5. Rollback: redeploy the previous image and bundle; the column may stay.

**Open items / owner decisions.** (a) Authorise steps 1–4 and the commit/push path. (b) Decide whether quarter-hour zones
need 15-minute slots. (c) Decide whether the legacy start-hour rollup in `workers.rs` should be ported to overlap clipping or
retired, and whether a range mixing `measurement: "mixed"` days should warn. (d) The telemetry developer's accounting
contract for the 24 h split in `telemetryQueue.ts` (see the queue gaps above). (e) A per-org reporting zone is deliberately not
offered; revisit only together with D-T1. (f) Which client the user was running (web vs installed desktop; the `/downloads`
feed was empty) is unknown.

**Evidence artefacts kept outside this document** (`docs/telemetry/BLISSWORK_TELEMETRY_HEATMAP_EVIDENCE/` and one sibling diff in `docs/telemetry/`;
not Markdown; they may reference production data and must be reviewed before being shared):
- `recon.py` — independent per-instant reconciliation of one member's `activity_intervals` (source tier, then state; never
  sums overlaps) with per-UTC-day and IST-window totals; reproduces the figures above.
- `gaps.py` — checks overlap within each source+state and lists capture holes.
- `alloc_test.py` — runs the real Python `reconcile.summarize` over IST test intervals for bucket zone UTC vs `Asia/Kolkata`.
- `legacy_head.sql`, `legacy_new.sql`, `legacy_new_fixedalias.sql` — literal-row `SELECT`s (no table access) demonstrating the
  HEAD start-hour allocation and the defective/repaired uncommitted rollup CTE.
- `superseded/uncommitted-before-remediation.diff` — the discarded uncommitted edits to `MemberAnalyticsCharts.tsx`, `rollup.py`
  and `analytics_dto.py`; `superseded/telemetryQueue.ts.before` — a copy of the defective uncommitted `telemetryQueue.ts`
  (it still contains the `pendingRetryWasSet` double-count logic) taken before the concurrent session replaced it.
- The scripts read `ivs.csv`, a raw interval dump deliberately **not** kept in the repository; regenerate it with a read-only
  `SELECT source,state,reason,started_at,ended_at,device_id,clock_offset_ms FROM activity_intervals WHERE user_id=…` converted to
  epoch ms. (Absent from the directory as of 2026-12-05.)
- `docs/telemetry/BLISSWORK_PHASE6B_TELEMETRY_PROPOSED_FIX.diff` — a separate session's candidate patch for `telemetryQueue.ts`
  (freeze at build time; failed piece = `pendingRetry`), written against the older working-tree file; superseded in part by
  that session's own later edit and not applied as a replacement.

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
  **never a window title, a URL or content** (`activity-outbox.ts` `toWire`).
  *Correction 2026-12-23:* the previous wording said "never its path". That was
  imprecise. The main process **reads** the full executable path
  (`foreground-win32.ts`, `QueryFullProcessImageNameW`) and uses name plus path
  locally to decide whether two samples are the same application
  (`activity-spans.ts`). The path is **never uploaded**: `toWire` copies only the
  name, the timestamps and the duration. Read on the machine, not sent.
- **How it travels.** Main never talks to the backend. Spans wait in a bounded
  in-memory outbox (500 spans, oldest dropped); the renderer collects them
  (`activity:drain`) and feeds its `TelemetryQueue`, which sends them through
  the ordinary **session-authenticated** `POST /telemetry/beacon`
  (`packages/app/src/lib/activitySpans.ts`). Spans are tagged with their owner
  and are discarded, not handed on, if a different user signs in.
- **Control.** The tracker starts when a user is signed in and stops on sign-out
  (`ipc-auth.ts`). There is no per-machine or per-member consent switch in the
  code; the earlier "opt-in per machine" design went with the removed agent. What
  governs capture is the **organisation's tracking switch** (§10): since
  2026-12-23 the server stores `app.focus` / `os.idle` only while that switch is
  on (§11). Members are told by `ActivityNotice` and can see their own record
  under My activity. The organisation's established position is notice-based,
  organisation-controlled capture with no per-member consent step and no
  universal employee opt-out; this document records that position and the code
  implements it (§11.4).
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

*Implemented 2026-11-05; verified against a scratch Postgres and jsdom — not deployed, and never run on a real Windows, macOS or Linux desktop. Full design, evidence, platform matrix, measurements and checklist: [Cursor-primary activity measurement](#merged-record-cursor-primary-activity-measurement).*

Every client runs one shared engine (`packages/shared/src/activity/`) that turns keyboard and pointer activity into non-overlapping **ACTIVE / IDLE / AWAY / MEETING / FOCUS intervals** and sends them to `POST /telemetry/intervals`. It is the **primary** source of activity time; the legacy beacon counters are restated by the server as lower-ranked intervals and are consulted only for instants the cursor engine did not observe. `app/reconcile.py` is the only place that decides precedence, and it never adds durations: two sources or two devices describing the same minute produce one minute.

- **Stored:** state, source, start/end, confidence, evidence *tokens* (`pointer`, `click`, `key`, `os_idle`, …), an away reason, an optional task id, a platform label. **Never:** coordinates or paths, screenshots, keystroke or clipboard contents, window titles, URLs. The schema has no column for them and the API rejects unknown fields.
- **Where it lands:** `activity_intervals` (forced RLS, migration `0013`); reconciled day totals go in new `activity_daily.rec_*` columns. Days that were never reconciled keep reading their legacy columns unchanged, and a range containing both is labelled `mixed`.
- **Org control:** `GET`/`PUT /telemetry/settings` (read: any member; write: org admin) — an on/off switch and the idle threshold (60–3600 s). Off stops new measurement for everyone in the org (since 2026-12-23 this includes raw client-reported monitoring events, §11); nothing already recorded is touched. **The switch defaults to ON** (`org_tracking_settings`: no row means enabled, `interval_tracking_enabled DEFAULT true`, threshold 300 s), so every org is measured until an admin turns it off; *There is no per-member or per-machine consent step; since 2026-12-23 the org switch gates raw capture too, not only derived intervals (§11).* The column is `interval_tracking_enabled` (the companion document calls it `enabled`).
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
  behavior remain unmeasured. See [the Phase 8 report](#merged-record-cursor-primary-telemetry--phase-8-implementation-report).
- **Self-reported.** A modified client can claim ACTIVE for every minute it is connected; the wall-clock bound limits the damage, it does not prove presence. Do not use these figures as the sole basis for a decision about a person.


---

## 11. Organisation switch and raw capture (2026-12-23)

*Implemented in `services/telemetry-svc` (Python, tested against a disposable Postgres) and `rust-services/telemetry-svc` (Rust, the deployed one; **written but not compiled or run**, §11.5). Not deployed. Not run on Windows.*

### 11.1 Lifecycle, as found

1. **Capture (Windows only).** `activity-tracker.ts` samples the foreground window and OS idle time every 3 s. `activity-spans.ts` emits a *closed* span only when the application changes, idle starts or a rollover happens (idle threshold default 300 s). The executable name is uploaded; the path and window title are not (§7).
2. **Transport.** In-memory outbox (500 spans) → renderer `activity:drain` → `TelemetryQueue` → `POST /telemetry/beacon`. The client does not read the `accepted` count, so a server that silently drops events causes no error and no retry.
3. **Ingest.** `routes/ingest.py` (Python) / `beacon.rs` (Rust) → `insert_events` → `activity_events` (day-partitioned; `detail_enc` encrypted with the per-org key) → derived `legacy_os` rows in `activity_intervals` → rollups into `activity_daily` (§3).
4. **Retention.** Raw events 90 days (partitions dropped nightly); derived intervals 30 days; cursor-primary intervals 90 days; daily rollups indefinitely (§3).
5. **The gap found at HEAD (confirmed by reading the code).** The org switch (`interval_tracking_enabled`) gated only the *derived* intervals. With it off, raw `app.focus` / `os.idle` events were still stored.
6. **Not a writer today.** `app_usage_daily` and `activity_sessions` have no writer in the current code (only tests insert into them).

### 11.2 The ingest rule

`classify(action, category, state)` in `app/tracking.py` and `src/tracking.rs` (same logic):

| Org switch | Event | Result |
|---|---|---|
| on | anything | stored (unchanged behaviour) |
| off | `app.focus`, `os.idle` | dropped, whatever `category` the client claims |
| off | category `security` | stored |
| off | `attachment.opened`, `attachment.downloaded` | **mirror only**: the derived `file.*` security row is written and audit-forwarded as before; the engagement row is not stored |
| off | everything else | dropped |

- **Fail closed.** If the org-setting lookup fails the org is treated as OFF. The lookup runs in its own savepoint so one failure cannot abort the ingest transaction.
- A dropped event never reaches `activity_events`, derived intervals or rollups. Derived `legacy_*` intervals are gated on the same org flag.
- **Backwards compatible.** The beacon response shape is unchanged. Dropped events are dropped silently: HTTP 200, `accepted` simply smaller. The service logs `beacon_tracking_events_filtered` with counts only, never content.

### 11.3 Residual behaviour to know about

- With the org switch off, `user_sessions` rows and their `active_ms` / `idle_ms` counters are still accrued by the beacon (session bookkeeping, not application identity).
- Old clients that report OS-derived `activeMs` / `idleMs` batch counters still have that time credited to the session, because the counters travel outside the event list.
- **Client side (Phase 1).** The Windows desktop app now reads the same org switch (`GET /telemetry/settings`, `enabled`) and, while it is off, stops the main-process foreground/idle sampler (`activity:capture`) and discards anything the sampler still held, so nothing is collected or uploaded. Until the setting has been read once, finished spans stay in the host's memory and are not sent. The setting is re-read every 5 minutes, so an administrator's change takes effect on a running desktop app within about 5 minutes; if the server cannot be reached the last known value is kept (default ON), which matches the cursor-activity engine. The server rule above remains the backstop (an old client, or the minutes before a change is seen, still cannot store anything).
- **Defect found and fixed in the same path.** At HEAD (introduced 2026-12-05) every periodic `activity:drain` also stopped the foreground tracker, which then restarted only at the next access-token refresh, so Windows capture ran for a fraction of the time. Only the final sign-out drain stops it now. This was verified by unit tests and code reading, **not on a Windows machine**; the owner should compare captured hours before and after on a real device.
- Nothing already recorded is erased when the switch is turned off (retention in §3 applies).

### 11.4 Established organisational position (implemented, not open)

- **Basis and controls.** Activity tracking is an enterprise feature governed by the organisation's switch: notice (ActivityNotice + My activity + the Privacy Policy), role-based access (a member reads their own record, only `org_admin` reads others), no per-member consent step, no universal employee opt-out. Engineering did not and does not alter this.
- **Retention.** As implemented and documented in §3 (raw events 90 days, sessions 90 days, derived intervals 30 days, daily rollups kept); account deletion and organisation deletion behave as `docs/legal/ACCOUNT_DELETION_BEHAVIOUR.md` and the organisation-deletion matrix describe.

### 11.5 Verification status

- **Python:** `tests/test_tracking_policy.py` (pure rule) passes; the existing integration suite is unchanged.
- **Rust:** not compiled or run on this host (no toolchain image). `tracking.rs` (new, with unit tests), the `beacon.rs` edit and the `tests/beacon.rs` edit must be compiled and run (`cargo test -p telemetry-svc`) before this ships.
- **Client:** `telemetry.test.tsx` (org switch OFF/ON/unknown/unreachable/changes later, periodic vs final drain) and `main/ipc-auth.activity.test.ts` (6 tests) pass in a scratch tree; `tsc` clean for app and desktop.
- **Not done:** Windows validation; a run against a real client; production deployment.

## Merged record: Cursor-primary activity measurement

> **Former file:** `docs/CURSOR_PRIMARY_TELEMETRY_IMPLEMENTATION.md` (last modified 2026-11-26, SHA-256 `ba83eab429f5e661…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `docs/CURSOR_PRIMARY_TELEMETRY_PHASE_8_REPORT.md` | [Cursor-primary telemetry — Phase 8 implementation report](#merged-record-cursor-primary-telemetry--phase-8-implementation-report) | `b620978b0b2d0145` |
> | `docs/CURSOR_PRIMARY_TELEMETRY_VALIDATION_REPORT.md` | [Cursor-primary telemetry — validation report (Phase 7)](#merged-record-cursor-primary-telemetry--validation-report-phase-7) | `1a43d2540b098a6e` |


**Purpose.** How BlissWork measures when a person is active, idle, away or in a meeting from keyboard and pointer activity, how that measurement takes precedence over the earlier (legacy) accounting, how several devices are combined without counting any minute twice, and what is and is not verified.
**Scope.** The shared engine, the telemetry-svc ingest/reconcile/storage path, the web and desktop clients, the org setting, and the dashboard. The record as a whole (what else is collected, who sees it, retention, nightly jobs) stays in [TELEMETRY.md](TELEMETRY.md). Mobile is not covered (§6).
**Phase 7 validation** ([CURSOR_PRIMARY_TELEMETRY_VALIDATION_REPORT.md](#merged-record-cursor-primary-telemetry--validation-report-phase-7)) found and fixed four accuracy defects in this implementation and recorded the open ones; its verdict is **NO-GO** until real Windows/macOS/Firefox/Safari runs exist. Read it before relying on any claim below.
**Last verified:** 2026-11-05 against the working tree, on a scratch Postgres 17 and Node/jsdom. **Not deployed. Not run on Windows, macOS or a real Linux desktop session.** Nothing here has touched production.

> Written to the path the task named. The repo's [documentation standards](README.md#documentation-standards) would place a long-lived subsystem description under `docs/architecture/`; move it there if that is preferred, and keep the link in `TELEMETRY.md` §10 pointing at it.

---

### 1. Current implementation

Status words follow the documentation standards. "Verified" names the evidence.

| Part | Status | Evidence |
|---|---|---|
| Engine (`packages/shared/src/activity/`) | **Implemented / verified** | 47 unit tests incl. a seeded fuzz (no overlap, never backwards, whatever order signals arrive); `tsc` clean |
| Server reconciler (`app/reconcile.py`) | **Implemented / verified** | 30 pure tests incl. the five precedence examples in the brief, cross-device union, DST, order-independence fuzz |
| Ingest, storage, settings, rollup, prune, purge | **Implemented / verified** | 21 integration tests on real Postgres (forced RLS, idempotency, refusals, skew, quota, derivation, rollup, summary, export, roster, prune guard); migration applied twice cleanly |
| Web client (window events) | **Implemented / verified** in jsdom | 15 controller tests + 9 bridge tests; **not run in a real browser** |
| Desktop Windows/macOS (OS idle counter) | **Implemented / unverified on the OS** | Sampler unit-tested (8); the controller's OS mode is tested against a fake counter. The real `powerMonitor.getSystemIdleTime()` was never read here |
| Desktop Linux | **Implemented as a different, weaker measurement** | Falls back to window events by design (§6). Unverified on a real Linux session |
| Dashboard (basis card, source breakdown, org setting, tracking status) | **Implemented / verified** in jsdom | 13 component tests; `check-locales` passes; **not seen in a browser** |
| Deployed | **No** | Nothing was committed, deployed, or published |

### 2. Architecture

```
 keyboard / pointer ──► window events (web, Linux desktop) ─┐
 OS idle counter + lock/suspend (Windows, macOS) ───────────┤
                                                            ▼
                                       ActivityEngine  (packages/shared, pure, clock-free)
                                                            │ intervals
                                                            ▼
                         IntervalOutbox (localStorage, per user, ack-based deletion)
                                                            │ IntervalUploader (batch ≤100, backoff)
                                                            ▼
        POST /telemetry/intervals ─► validate + skew-correct ─► activity_intervals (source=cursor_primary)
 legacy beacon ─► telemetry-svc derives intervals from what it CREDITED ─► activity_intervals (source=legacy_*)
                                                            │
                          reconcile.py  (the only place precedence is decided)
                                                            │
                activity_daily.rec_* (derived, recomputable)  +  live "today" for one member
                                                            ▼
                        summary / export / roster  ──►  dashboard
```

Extending `telemetry-svc` only; no new service. The legacy beacon, sessions, sweeper, Kafka consumer and legacy rollups are unchanged apart from the two items in §4.5.

#### 2.1 The engine

One state machine, three runtimes (browser tab, Electron renderer, tests). It never reads a clock: every call carries its own time.

- **ACTIVE** while the gap between meaningful inputs stays under the idle threshold. When the threshold passes, ACTIVE is **closed at the last input**, not when idleness was noticed: the minutes spent waiting to be sure are not credited. A lone input is therefore a zero-length span and is dropped.
- **IDLE** from the last input onward. An input already older than the threshold *when observed* (an OS counter reading "61 minutes ago" after a sleep) is a statement of idleness, not evidence of activity.
- **AWAY** with a reason (`lock`, `suspend`, `break`, `quit`); a declared break stays distinguishable from idleness. Input does not wake a paused engine.
- **MEETING** replaces would-be IDLE; an ACTIVE interval during a meeting stays ACTIVE and gains the `meeting` evidence token.
- **FOCUS** is ACTIVE on a declared task (an id, never a title).
- **When observation ends** (stop, lock/suspend, the tab hiding, a frozen process) an open ACTIVE interval is closed at the **last input**, and the quiet time since is recorded as IDLE (MEETING in a meeting) — exactly what happens when the engine keeps running. Closing it at the end time instead credited up to a whole idle threshold of silence as active (found in Phase 7).
- A tick more than 3 minutes after the last (a frozen tab, a suspended VM) is **not claimed as any state**. An honest hole, not invented minutes.
- Long states are cut at 5 minutes (rest states 15) so a crash loses a bounded amount; ACTIVE is never cut past its last input.
- Pointer movement goes through `PointerFilter`: it measures the **extent** of relative movement inside a 1 s window, not path length, so a sensor jittering ±1 px at 1000 Hz never passes (measured: 0 of 5,000,000 jitter events accepted).

#### 2.2 Two sources, deliberately different

| | Window events | OS counter |
|---|---|---|
| Where | web; desktop Linux | desktop Windows, macOS |
| Sees | input landing in this window | input anywhere on the machine |
| When it cannot see | **says nothing** (observing=false while hidden or unfocused) | says nothing if the counter cannot be read twice in a row |
| IDLE means | "no input in BlissWork" | "no input on this computer" |
| Listeners | pointer, click, key, wheel, scroll, touch | none; polls every 10 s |

An engine that cannot observe does not report IDLE. Silence leaves a gap that the reconciler fills from other devices or labels UNKNOWN. In OS mode the engine starts unobserved and only begins after the first successful read.

#### 2.3 Source precedence and legacy fallback (`reconcile.py`)

1. **Per device**, the most authoritative source that observed an instant wins that instant: `cursor_primary > legacy_os > legacy_renderer > server_derived`. A lesser source is consulted only for instants the better one did not observe. The choice is made instant by instant, so there is no "mode": legacy is the fallback whenever the cursor engine is silent, and the cursor engine resumes authority the moment it is back.
2. A better source reporting IDLE beats a lesser one reporting ACTIVE. This is deliberate: the legacy renderer cannot see input that goes to other windows.
3. **Across devices** states are unioned by strength: `ACTIVE/FOCUS > MEETING > AWAY(break) > IDLE > AWAY(other) > DISCONNECTED > UNKNOWN`. A person interacting on any device is active.
4. `server_derived` is the server's own inference (a connected session with nothing behind it). It fills only instants **no** device observed, and only as UNKNOWN.
5. **Durations are never added.** The output is a partition of the window; totals cannot exceed it. (Fuzzed.)
6. Meeting time is an overlay, not a state.

#### 2.4 Cross-device methodology

Per device first, then across devices, as a sweep line over interval endpoints. For each instant, the winning interval per device is chosen by tier then confidence; the winners across devices are then combined by state strength. Two devices both ACTIVE for the same hour yield one hour. Laptop ACTIVE 09:00–10:00 and phone ACTIVE 09:30–10:30 yield 90 minutes. Devices are identified by a random per-install UUID (`activityDevice.ts`); it is not derived from hardware, account or network. Clients that send no device id are resolved per session so they cannot collapse into each other.

### 3. Wire contract and storage

`POST /telemetry/intervals` (60/min per verified user). Body: `{deviceId, batchId, clientNow, platform, intervals[1..200]}`; each interval `{id, state, source:"cursor_primary", startedAt, endedAt, confidence, evidence[], taskId?, reason?}`. Every model is `extra="forbid"`: there is nowhere to put a coordinate, a title or a key, so a client cannot smuggle one in (tested). Identity comes from the token, never the body.

The reply says what happened to every interval: stored, already stored (idempotent: ids are deterministic per user/device/source/id), or **permanently refused** with a reason (`ends_in_future`, `too_old`, `duration_too_long`, `tracking_disabled`, `clock_unusable`, `daily_quota`). The client deletes all three; only a non-2xx means "send again". Intervals are validated against the server clock after **skew correction**: an offset larger than 2 minutes between `clientNow` and the server is corrected and recorded on the row (`clock_offset_ms`); ordinary latency is left alone.

#### 3.1 Migration `0013_activity_intervals.sql`

Additive and idempotent (applied twice on a scratch database: only "already exists, skipping" notices; not flagged by `check-migration-backcompat`).

- `activity_intervals` — forced RLS via `apply_org_isolation`; `CHECK ended_at > started_at`; `CHECK (state='AWAY') = (reason IS NOT NULL)`; indexes `(org_id,user_id,started_at)`, `(org_id,started_at)`, `(received_at)`.
- `org_tracking_settings (org_id, enabled, idle_threshold_seconds, updated_at, updated_by)`.
- `user_sessions.device_id` (nullable).
- `activity_daily.rec_*` columns (active, idle, away, meeting, task_active, unknown, online, by_source, by_hour, by_task) and `reconciled_at`, all nullable.

**What is stored per interval:** ids, state, source, start/end, a 0–100 confidence, evidence *tokens* (`pointer`, `click`, `scroll`, `key`, `os_idle`, `meeting`, `lock`, `suspend`, `break`, `quit`), an away reason, an optional task id, a platform label. **Never stored:** cursor coordinates or paths, screenshots, recordings, keystroke contents, clipboard contents, window titles, URLs or page content. There is no column that could hold them (`\d activity_intervals`), and a source scan of the new files for coordinate/key/title/URL/clipboard reads found only unrelated identifiers named `key`.

### 4. Legacy migration strategy

1. **Nothing historical is rewritten.** Reconciled figures are written to *new* `rec_*` columns. A day with `reconciled_at IS NULL` keeps reading its legacy columns exactly as recorded and is labelled `legacy_unreconciled` in the source breakdown.
2. **Legacy keeps flowing and is restated, not trusted blindly.** On each beacon the server writes `legacy_renderer`/`legacy_os` intervals derived from what it **credited** (the server's clamped counters and the events that actually landed), never from the client's raw claim. Retries derive nothing twice.
3. **Mixed ranges are labelled.** A summary spanning both kinds reports `measurement: "mixed"`; the dashboard says the two parts are not directly comparable. A day summed across members is "reconciled" only if every member's was.
4. **Backfill is optional and recomputable.** `rec_*` can be rebuilt from stored intervals at any time (`rollup_day`). Intervals are pruned only after their day is reconciled, or after twice the retention window.
5. **Two changes to legacy behaviour** (both in `sessions.py`, both closing an inflation hole where one request with a fresh session id could book 24 h of active time): a *new* session's first beat is credited at most `FIRST_BEAT_MAX_CREDIT_MS` (default 120 s), and a user opening more than `MAX_NEW_SESSIONS_PER_MINUTE` (10) new sessions a minute gets no first-beat credit. Longer genuinely observed time arrives as validated intervals. This changes legacy totals for exceptional clients only.

### 5. Org setting and dashboard

- `GET /telemetry/settings` (any member — the rules are visible to the people they apply to) and `PUT` (org admin). `enabled` and `idleThresholdSeconds` (60–3600). Off: no intervals are accepted or derived for anyone in the org; already-recorded data is untouched. Clients pick changes up within about 15 minutes.
- Org Activity (admins): a settings card. My activity: a status line stating whether measurement is on, whether it sees this computer or only this window, and what is never recorded; plus a new disclosure bullet. Member Analytics: a "How this was measured" card (basis, active/idle/away/meetings/not observed, the per-source split, and the task split only when task time exists).
- Wording is deliberate: input activity "shows when someone was at their keyboard or mouse. It does not measure productivity or the quality of work", and "active, not tied to a task" is never framed as a shortfall.
- New namespace `activityMeasurement` in all nine locales. The eight non-English catalogs were written without native-speaker review, the same status as the existing catalogs (all non-English locales are `ready:false`).
- All new DTO fields are optional or defaulted: an older server's responses parse, and hand-built `DayBucket`s stay valid.

### 6. Platform capability

| Platform | Source | Lock | Suspend | Meeting | Verified here |
|---|---|---|---|---|---|
| Web | window events (visible **and** focused) | no | gap, not AWAY | in-app room only | jsdom only |
| Windows desktop | OS idle counter | yes | yes | in-app room **and** meeting window | unit only |
| macOS desktop | OS idle counter | yes | yes | same | unit only |
| Linux desktop | window events | **no event exists** | gap, not AWAY | same | unit only |
| Mobile | **none** | – | – | – | not implemented |

**No parity is claimed.** The OS counter is excluded on Linux because Electron reads it through the X11 screensaver extension, which under Wayland is absent or stuck at 0 — a counter stuck at 0 reads as "always active", the worst failure this feature could have. Web and Linux IDLE therefore mean only "no input in BlissWork".

### 7. Performance (measured 2026-11-05, this host, scratch Postgres 17, single process)

| Measurement | Result |
|---|---|
| Engine, an 8 h working day (27,840 calls) | 9.5 ms total, 0.34 µs/call |
| Engine flood, 2,000,000 `input()` | 55 ns/call (18 M/s) |
| Pointer filter, jitter | 8 ns/event |
| Engine memory | ~1.5 KB each |
| Reconcile one person-day, 240 / 480 / 1,322 / 2,264 intervals | 2.7 / 6.5 / 19.8 / 31.6 ms |
| Ingest, batch of 1 / 20 / 100 / 200 | 13 / 13 / 25 / 40 ms p50 |
| Ingest throughput, one in-process client | 1,365 intervals/s |
| Resend of 100 (all duplicates) | 23 ms |
| Live reconcile of one member's "today", 1,000-person org (480,000 intervals) | 16 ms p50 |
| Whole-day rollup, 1,000 people × 480 intervals | ~23 s, in a worker thread |
| Event-loop stall while that rollup ran | max 119 ms, p99 11 ms |

Three defects were found by these measurements and fixed before the numbers above were taken:

1. **Live reconcile scanned the whole org.** A `jsonb_array_elements` pair join hid the row count from the planner, which walked every interval of the day: 268 ms for *one* member, growing with org size. Now `org_id = … AND user_id = ANY(…)` on `idx_intervals_user_time` (268 → 16 ms).
2. **The rollup blocked the event loop for 1.46 s** (200 people's reconcile in pure Python on the loop). Now computed in a worker thread in chunks of 25 (max stall 1,459 → 119 ms; the roll takes ~30% longer, 18 → 23 s, a fair price for a background job every 15 minutes).
3. **Ingest inserted row by row** (one round trip each). Now one set-based `INSERT … ON CONFLICT DO NOTHING` (200-interval batch 182 → 40 ms).

On the client the DOM source accepts at most one input per kind per second, so a 1000 Hz mouse costs one comparison per event and one engine call per second.

### 8. Security and privacy assessment

| Concern | Control | Evidence |
|---|---|---|
| Cross-tenant read | Forced RLS on both new tables | integration test with two orgs |
| Identity spoofing | user/org from the verified token; body carries neither | contract has no such field; `extra="forbid"` |
| Smuggling content | closed schema, closed evidence vocabulary | tests post coordinates, titles, keys → 422 |
| Claiming a legacy/server source | `source` is a literal `cursor_primary` for clients | test |
| Time fabrication | future/age/duration limits, skew correction, union bounded by wall-clock | tests; fuzz |
| Storage flooding | 60 req/min per user, 200/batch, **10,000 stored intervals per user per 24 h** (`MAX_INTERVALS_PER_USER_DAY`) | quota test |
| Session-id farming for first-beat credit | clamp + flood rule | tests |
| Settings tampering | `PUT` requires org admin | test (403 for a member) |
| One user's backlog sent as another | outbox is owner-scoped and deleted on sign-out | tests |
| 500 instead of 422 on bad input | `PydanticCustomError` (a `ValueError` in a validator is un-serialisable by the 422 handler) | test; fixed for `deviceId` |
| Desktop IPC | `activity:os-input` rejects non-main windows; returns a number, a boolean and four signal names | code |

**Residual risks, stated plainly:**

- **Self-reported intervals can still be fabricated within the wall clock.** A modified client can claim ACTIVE for every minute it was connected. The record cannot prove a human was present; `source` labelling and the wall-clock bound limit the damage, not eliminate it. Do not use these figures as the sole basis for a decision about a person.
- A `taskId` is not verified to belong to the user.
- Org-setting changes are logged by the service but **not audit-logged to auth-svc**.
- The desktop-only legacy Windows tracker (`activity-tracker.ts`) still runs unconditionally. It is demoted by precedence, not removed.
- Notice-only basis for monitoring (no per-machine consent) is a legal/product decision this document cannot make — see `TELEMETRY.md` §7.

### 9. Known limitations

- **Table volume.** `activity_intervals` is not partitioned and holds roughly 500–2,000 rows per person per day (the seeded benchmark used 480). At 1,000 people and 90 days that is ~10⁸ rows; the nightly `DELETE` prune and index upkeep will become the cost. Tune `INTERVAL_RETENTION_DAYS` down, or partition by day like `activity_events`, before a large org. *Estimated, not observed.*
- `DISCONNECTED` is reserved and never produced.
- No client surface declares "working on task X", so `taskActiveMs` is 0 until one is wired. The engine, wire, storage and display support it (`CursorActivity.setTask`).
- Two tabs of one browser share an outbox without a lock; a cross-tab race can lose one interval, or send one twice (the server dedupes).
- Hidden-window timers are throttled by Chromium to ~1/min; the engine tolerates gaps up to 3 minutes and treats longer as unobserved.
- `pagehide` delivery is best-effort; what it cannot send stays in the outbox until the next load (up to 7 days / 2,000 intervals).
- A changed idle threshold restarts the engine, closing the open interval at that moment.
- No global kill switch beyond the per-org setting.
- Firefox/Safari: untested.
- The shared client uses `localStorage`; where it is unavailable the outbox is memory-only.

### 10. Operational instructions

Rollout order matters; **do not deploy individual pieces in isolation.**

1. `telemetry-svc` first. Migration `0013` runs at boot and is additive; old clients are unaffected. **[WRITE]**
2. Then web, then the desktop release (manual runbook: [DESKTOP_RELEASE.md](DESKTOP_RELEASE.md)).
3. A client that reaches a server without the route gets 404; the uploader treats 404/405 as "not yet" and keeps the data (bounded), so a skewed rollout loses nothing.

Rollback: set the org setting off (no new measurement; nothing recorded is touched). Rolling the service image back leaves the new columns and tables in place and harmless.

Settings (environment, no prefix): `FIRST_BEAT_MAX_CREDIT_MS` (120000), `MAX_NEW_SESSIONS_PER_MINUTE` (10), `MAX_INTERVALS_PER_USER_DAY` (10000), `INTERVAL_RETENTION_DAYS` (90). Re-reconcile a day: `ROLLUP_DAY=YYYY-MM-DD bash scripts/telemetry-rollup.sh` **[WRITE]**.

Tests (telemetry-svc needs `PYTHONPATH=../shared/kafka_stuck_metrics:../shared/db_pool_metrics` here; run each integration file in its own process):

```bash
cd packages/shared && npx vitest run src/activity src/types
cd packages/app    && npx vitest run src/lib/cursorActivity.test.ts src/lib/CursorActivityBridge.test.tsx src/lib/interval src/features
cd apps/desktop    && npx vitest run src/main/os-input.test.ts src/shared/os-activity.test.ts
cd services/telemetry-svc && .venv/bin/python -m pytest tests/test_reconcile.py
TELEMETRY_DATABASE_URL=… .venv/bin/python -m pytest tests/integration/test_cursor_primary_intervals.py
```

### 11. Regression status — what fails and why it is not this change

| Suite | Result | Notes |
|---|---|---|
| shared | 290 passed | |
| telemetry unit | 170 passed, 2 skipped | |
| telemetry integration, new file | 21 passed | |
| telemetry integration, 10 existing files | all pass | |
| `test_api_roundtrip` (18 fail / 12 pass), `test_activity_sessions_api`, `test_otlp_bridge`, `test_sessionizer` | fail | The agent-token endpoint they call was removed in `10d1735`. For `test_api_roundtrip` the failing set was run against an extract of HEAD on a fresh database: **identical** |
| app (whole) | 2,433 passed, 28 failed in 6 files | `CallRoom*`, `CallSpeakerFilmstrip`, `CallTile`, `useWhatsAppMediaForward`, `telemetryQueue` (backoff jitter test, deterministic failure, file unchanged) — none touch this change |
| desktop | 485 passed; 3 files fail to load | `notifier`, `notification-open`, `notification-read-state`: Electron is not installed in this checkout |
| `tsc` shared / app | clean | desktop: only `main-window-lifecycle.test.ts` (unchanged) |
| `check-locales` | OK, 21 namespaces | |
| `check-migrations` | fails on messaging 0034 and task-svc 014 duplicates | not this change; `0013` is not flagged |

### 12. Production-readiness checklist

- [x] Engine, reconciler, ingest, storage covered by tests that exercised them
- [x] Privacy: no field exists for forbidden data; closed schemas; scan of new code
- [x] RLS forced and tested across orgs
- [x] Idempotent migration, additive, backward-compatible
- [x] Legacy history untouched; mixed ranges labelled
- [x] Bounded: batch, rate, per-user daily quota, outbox, age
- [x] Performance measured; three defects found and fixed
- [ ] **Run on a real Windows desktop** (OS counter, lock/unlock, suspend, meeting window)
- [ ] **Run on a real macOS desktop**
- [ ] **Run in real Chrome, Firefox, Safari** (focus/blur semantics, hidden-tab throttling, pagehide delivery)
- [ ] Human review of the eight non-English catalogs before any locale is flipped to `ready:true`
- [ ] Legal/product sign-off on the notice-only monitoring basis
- [ ] Audit-log org-setting changes to auth-svc
- [ ] Decide whether to wire a task-focus surface, and whether mobile should report
- [ ] Load test at the real org size with real Kafka/Redis, beyond the 1,000-user single-process figure above
- [ ] Deploy in the order in §10, and verify on a live system

### 13. Related documentation

[TELEMETRY.md](TELEMETRY.md) (the record as a whole), [SECURITY.md](SECURITY.md), [SECURITY.md §10 (threat model)](SECURITY.md#10-threat-model), [I18N.md](I18N.md), [DESKTOP_RELEASE.md](DESKTOP_RELEASE.md).

**Last verified:** 2026-11-05 against the working tree; not against a live system.


---

### Merged record: Cursor-primary telemetry — Phase 8 implementation report

> **Former file:** `docs/CURSOR_PRIMARY_TELEMETRY_PHASE_8_REPORT.md` (last modified 2026-11-12, SHA-256 `b620978b0b2d0145…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

**Date:** 2026-11-05

**Scope:** Objective 6 database scalability and retention optimization, plus configuration, regression validation, and documentation. No production service was changed, migrated, or deployed.

#### Outcome

The retention policy now distinguishes cursor-primary intervals from legacy/server-derived interval inputs. Reconciled derived inputs expire sooner, unreconciled rows are protected until a bounded safety valve, and late rollups stop before their source inputs may have expired. The existing PostgreSQL schema and table layout remain unchanged.

The implementation and available validation are complete, but Phase 8 does not establish production-scale storage savings or prune/query performance. Some regression files still fail for already-known baseline or unavailable-service reasons, and Windows/macOS/other platform validation remains outstanding from Phase 7. **Phase 8 verdict: CONDITIONAL GO for the implementation and documentation deliverable; this is not a production-readiness or deployment approval.**

#### 1. Objective 6 implementation

- `INTERVAL_RETENTION_DAYS` remains the cursor-primary interval retention setting, default **90 days**.
- `DERIVED_INTERVAL_RETENTION_DAYS` controls `legacy_os`, `legacy_renderer`, and `server_derived` rows, default **30 days**. The effective value is capped at the cursor window.
- A row older than its source-specific window is deleted only if its `(org_id, user_id, day)` has a reconciled `activity_daily` record. An unreconciled row is retained until twice its effective source-specific retention, then removed by the safety valve.
- Daily rollups are not deleted by this policy.
- Partitioning was not added. The existing `activity_intervals` table remains unpartitioned.

#### 2. Partitioning evaluation and deferral

An external synthetic comparison harness exists at `/home/ubuntu/scratch-p7/scale/`; it describes flat-table and partitioned-table workloads. No persisted Phase 8 result output was available. The comparison was not rerun, as instructed, and this report therefore makes no claim that partitioning won or lost a benchmark.

Partitioning was deliberately deferred: the available workload and storage evidence is synthetic, and there is no durable Phase 8 result set or production-shaped growth, vacuum, or retention measurement to justify a schema migration and its added operational complexity. Retention is improved without changing table layout. Revisit partitioning if measured production growth or prune/vacuum cost warrants it.

#### 3. Measured row volumes

The evidence below predates the Phase 8 retention change and is synthetic; it is context for the policy, not production traffic:

| Workload | Measured volume | Evidence and limitation |
|---|---:|---|
| Seeded eight-hour device-day | 960–1,920 derived rows vs. 57–105 cursor-primary rows | Synthetic test workload; indicates derived rows can dominate interval storage. |
| Phase 7 1,000-user, 90-second load | 17,822 interval rows added | Scratch Postgres/Redis and one telemetry worker on a shared host; not a production growth rate. |
| Phase 8 partition/scale comparison | No result available | Harness source exists, but no output was persisted. Not rerun. |

No live production row count or growth rate was collected.

#### 4. Index-to-table storage ratio

The prior Phase 7 synthetic 1,000-user load measured **7,094,272 bytes** of interval table growth and **3,211,264 bytes** of index growth, an index-to-table ratio of approximately **45.3%**. The same report estimated roughly 400 bytes of table and 180 bytes of index storage per row for that deliberately dense test shape. These are Phase 7 scratch measurements, not Phase 8 or production measurements. No Phase 8 storage-ratio output is available.

#### 5. Query and retention performance

There are no persisted Phase 8 query or prune-duration measurements, and no Phase 8 performance benchmark was rerun.

For comparison only, the Phase 7 synthetic 1,000-user run measured:

- `POST /intervals`: p50/p95/p99 of **230/701/1,150 ms**.
- Daily rollup of 480 intervals per user: **24.2 seconds** at 1,000 users.
- Org-wide analytics summary: **1.58 seconds** for 30 days and **4.3 seconds** for 90 days.

These are not retention-job timings and must not be interpreted as production SLO evidence. The shorter derived-retention window should reduce retained derived rows and associated index/vacuum pressure, but the savings and the cost of the `DELETE` operations have not been measured.

#### 6. Retention policy and safety valve

| Interval class | Default normal retention | Unreconciled safety valve |
|---|---:|---:|
| `cursor_primary` | 90 days | 180 days |
| `legacy_os`, `legacy_renderer`, `server_derived` | 30 days | 60 days |

The environment settings must be positive integers, and derived retention must not exceed cursor retention. There is no configured upper bound. Reconciled daily summaries remain available after their interval inputs are deleted. The safety valve prevents a broken or indefinitely delayed reconciler from retaining personal interval data forever.

#### 7. Late-delivery protection

`rollup_late()` does not re-reconcile days whose source interval inputs may have been pruned. Its eligibility cutoff is `min(DERIVED_INTERVAL_RETENTION_DAYS, INTERVAL_RETENTION_DAYS) - 1`; with the defaults this is **29 days**. This prevents a late-arriving interval from causing a recomputation using incomplete input and overwriting a previously complete daily result with a smaller one.

#### 8. Mutation validation

The unreconciled-day test exercises `prune.run()` against an isolated scratch database using a non-superuser test role with forced RLS. It checks that both fixture rows are visible before pruning, verifies that an unreconciled row inside the normal retention window remains, and verifies that a row beyond twice the retention window is deleted. This ensures RLS cannot make the mutation appear to pass merely by hiding both rows.

The mutation removed the reconciled-day `EXISTS` guard from derived-row pruning. The test then failed at the expected retained-row assertion because the unreconciled row was deleted (expected mutant result, exit 1). After restoring the guard, the source SHA-256 matched the original value (`398340b353d1e0e6d70b8d4564cd274ba612483d0541e7d1c0ca148b6ce67372`) and the focused test passed (exit 0). No mutation remains in the working tree.

#### 9. Regression results

Test files were run sequentially, one test file per process. Results recorded in the Phase 8 work summary:

| Area | Result | Exit/result classification |
|---|---:|---|
| `tests/integration/test_cursor_primary_intervals.py` | 24 passed | Pass (exit 0) on a clean isolated database. |
| `tests/test_config_env_names.py` | 9 passed | Pass (exit 0). |
| Shared/app/desktop activity tests | 13 files, 226 passed | Pass. |
| Telemetry unit tests | 17 files passed; 1 file failed; 2 skipped | Failure is `test_authz_guard.py`: Redis at `localhost:55445` was unavailable. The two skipped files import app modules not present in the test environment. |
| Telemetry integration tests | 15 files passed; 4 failed; 2 skipped | The four failures are the existing token/route failures documented in the Phase 7 report (`test_api_roundtrip`, `test_activity_sessions_api`, `test_otlp_bridge`, and `test_sessionizer`). Two tests were skipped without cross-service test configuration. |
| `tests/integration/test_validation_e2e.py` | 14 passed | Pass after correcting the test-runner path. |

The four token/route failures were already classified as pre-existing in Phase 7; the Redis and missing-module/cross-service results are environment limitations. They are not reported as passing. The Phase 8 implementation introduced no known new regression. This is not a claim that every repository test passed.

A first run of the cursor-primary file against a database reused from other runs had one late-rollup assertion affected by the function's global row count and stale data. It was rerun on a clean isolated database; all 24 tests passed there. The contaminated-database result is not treated as a code failure or as a passing clean-database run.

Pure configuration-test command:

```text
cd /home/ubuntu/BlissWork/Bliss-Work/services/telemetry-svc
/home/ubuntu/BlissWork/.venv/bin/python -m pytest tests/test_config_env_names.py -q
```

Result: **9 passed, exit 0**.

Focused safety-valve pytest invocation after restoring the implementation (run with the isolated scratch database URL and shared-service `PYTHONPATH` configured; secret-bearing environment values are intentionally not recorded):

```text
cd services/telemetry-svc
python -m pytest tests/integration/test_cursor_primary_intervals.py -k derived_rows_of_an_unreconciled_day_are_kept_until_the_valve -q
```

Result: **1 passed, exit 0**. The full cursor-primary file result was **24 passed, exit 0**. The prior per-file regression runner's full shell command and every individual invocation were not retained in the resumed work record; the outcome table reports the recorded results without inventing those command strings.

#### 10. Configuration and Compose

- `Settings` reads the unprefixed names `INTERVAL_RETENTION_DAYS` and `DERIVED_INTERVAL_RETENTION_DAYS`; defaults are 90 and 30.
- Validation rejects values below one and derived retention greater than cursor retention.
- `.env.example` and `.env.prod.example` provide both names and defaults. The live `.env.prod` was not changed.
- Development Compose inherits `.env` through the shared service defaults. Production Compose inherits `.env.prod` through its shared service defaults. `telemetry-svc` therefore receives the settings without a separate service-level mapping.
- `scripts/telemetry-prune.sh` runs `python -m app.jobs.prune` inside `telemetry-svc` using Compose exec. The scheduled job consequently uses the same service environment; no separate prune worker environment was required.
- Both Compose configurations were parsed with `docker compose ... config --quiet`; the development check used harmless placeholders for unrelated required interpolation variables. No services were started.

#### 11. Database compatibility

No migration or schema change was introduced. The pruning logic uses existing `activity_intervals` and `activity_daily` columns and indexes and was exercised against the isolated PostgreSQL 17 scratch database. Production migrations were not run.

#### 12. Resource impact

No runtime service, container, or production resource was added or changed. The configuration is read by the existing telemetry service and its existing scheduled prune invocation. The shorter retention should lower the long-term footprint of derived intervals, but reclaimed disk bytes and vacuum/WAL impact are unmeasured. Because the table remains unpartitioned, ordinary `DELETE` behavior and autovacuum continue to apply.

Before cleanup, the shared filesystem had **81 GB available (59% used)**. The `bw-p8-pg` scratch container's sole anonymous volume was approximately **1.071 GB**. After validation, stopping the explicitly identified scratch container left both it and that volume absent; the subsequent remove/inspect attempts confirmed they no longer existed. The volume contained the scratch databases used for testing, which were therefore removed with it; no production database was touched. The two Phase 8-only scale harness scripts and their now-empty directory were removed from `/home/ubuntu/scratch-p7/scale/`, while the shared `/home/ubuntu/scratch-p7/` parent and its other contents were preserved. After cleanup, the filesystem had **82 GB available (58% used)**. Other sessions' containers and volumes, including production resources, were left untouched and verified still present/running.

#### 13. Known limitations and remaining risks

- Phase 8 benchmark result files are unavailable; no new query, prune, storage-growth, or partitioning comparison metrics can be asserted.
- Production traffic shape, storage growth, WAL, vacuum behavior, pooler behavior, and multi-replica performance were not tested.
- The interval table remains unpartitioned; large deployments may eventually need partitioning or a further retention adjustment based on measured data.
- The settings have a positive lower bound and a cross-setting upper relationship, but no absolute maximum day count.
- Existing regression failures and environment skips listed above remain unresolved; they were not suppressed or rewritten.
- Phase 7 limitations remain, including required Windows/macOS and Firefox/Safari validation and the open functional findings recorded in that report.

#### 14. Production-readiness assessment

The Phase 8 code, environment templates, documentation, mutation check, and available regression validation are complete. The evidence supports the bounded retention policy, not a production capacity claim. This report does not authorize deployment or migration. The Phase 7 **NO-GO** for overall production readiness remains in effect until its outstanding requirements and the Phase 8 measurement gaps are addressed.


---

### Merged record: Cursor-primary telemetry — validation report (Phase 7)

> **Former file:** `docs/CURSOR_PRIMARY_TELEMETRY_VALIDATION_REPORT.md` (last modified 2026-11-12, SHA-256 `1a43d2540b098a6e…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

**Purpose.** Independent validation of the cursor-primary activity measurement described in [CURSOR_PRIMARY_TELEMETRY_IMPLEMENTATION.md](#merged-record-cursor-primary-activity-measurement): what was verified with real evidence, what was not testable here, what defects were found, and whether it is ready for production.
**Scope.** Engine, reconciler, ingest, rollup, dashboard API, web client, desktop sampler. Nothing was deployed, committed, published or migrated in production.
**Last verified:** 2026-11-05, working tree, on one shared Linux host (details in §1).

> **Verdict vocabulary.** **PASS** verified with actual evidence · **PARTIAL** some requirements verified · **FAIL** defect or incorrect behaviour confirmed · **NOT TESTED** required environment unavailable. A simulation is never reported as a real-device result.

#### Final decision: **NO-GO**

Not because the software failed its tests — most of what could be tested here now passes — but because **the core claim ("native desktop tracking works") has not been observed on a single Windows or macOS machine, and the browsers that most users use besides Chromium were not run.** Those are required evidence, not nice-to-haves, and no amount of jsdom or Linux testing substitutes for them. One confirmed functional gap also remains (§10, D1: no server authority for meetings). The conditions to move to **CONDITIONAL GO** are listed in §12. Do not deploy until they are met and explicitly authorised.

---

#### 1. Environment matrix

| Environment | Used | Notes |
|---|---|---|
| Host | Linux 6.14 (Ubuntu 25.04), 8 cores, 23 GB RAM, **swap exhausted (8190/8191 MB)** | **Shared with production containers** (`task-board-prod-*`) and other sessions. Only isolated scratch services of mine ran (own Postgres 17, Redis 7, server on loopback, ≤1 core). Absolute latencies are therefore pessimistic and noisy; relative comparisons against HEAD on the same host are sound. |
| Postgres | `postgres:17-alpine`, scratch container, non-superuser owning role, forced RLS | Not prod config (no pooler, default tuning). |
| Redis | `redis:7-alpine` scratch, `redis==5.2.1` client (production pin) | Used as the rate-limiter store. |
| Server | real `telemetry-svc` app under uvicorn, **1 worker** | Production runs 2 replicas. Only token verification was replaced in the load harness; middleware order, per-user limiter, dependencies and routes were real. |
| Real browser | **Chromium 130.0.6723.31**, headful, under Xvfb + xfwm4 | Input via CDP `Input.dispatch*` (trusted browser events). Virtual display. |
| Real Electron | **Electron 42.5.2 / Chromium 148**, Linux, under Xvfb | Main-process sampler only; the full app was not run (needs an auth backend). Input via `xdotool` (X11 XTest). |
| Windows | **not available** | NOT TESTED |
| macOS | **not available** | NOT TESTED |
| Wayland | **not available** (no compositor) | NOT TESTED |
| Firefox, Safari | **not installed** | NOT TESTED |
| Kafka consumer path | no broker | NOT TESTED (the cursor path does not use Kafka) |

The host being shared is disclosed because the brief forbids load-testing production. No production service was addressed; the risk was resource contention, kept to roughly one core.

#### 2. Real-device results (Windows / macOS / Linux)

| Requirement | Windows | macOS | Linux X11 | Linux Wayland |
|---|---|---|---|---|
| Mouse / keyboard / scroll → OS idle counter resets | NOT TESTED | NOT TESTED | **PASS** (virtual X, synthetic input — see below) | NOT TESTED |
| Foreground/background, minimise, tray | NOT TESTED | NOT TESTED | NOT TESTED | NOT TESTED |
| Lock / unlock | NOT TESTED | NOT TESTED | NOT TESTED (no logind) | NOT TESTED |
| Sleep / wake | NOT TESTED | NOT TESTED | NOT TESTED | NOT TESTED |
| App crash and restart | NOT TESTED | NOT TESTED | NOT TESTED | NOT TESTED |
| Network drop | NOT TESTED | NOT TESTED | see §3 (browser) | NOT TESTED |
| Multiple desktop sessions | NOT TESTED | NOT TESTED | NOT TESTED | NOT TESTED |
| Permissions | NOT TESTED | NOT TESTED | n/a | NOT TESTED |

**What was actually observed (Linux X11, real Electron, real `powerMonitor`, my real sampler module, real X input from `xdotool`)** — a virtual display, not a physical device:

| Step | `idleSeconds` | `locked` | signals |
|---|---|---|---|
| first sample after `ready` (listeners attach lazily; no throw) | 2 | false | none |
| immediately after a real X mouse move | **0** | false | none |
| after 6 s of no input | **6** | false | none |
| immediately after a real X key press | **0** | false | none |
| after 11 s of no input | **11** | false | none |
| after a **1 px** jiggle and back | **0** | false | none |

Findings: the OS idle counter works on X11 and the sampler runs cleanly in real Electron (**PASS** for those items). **The OS counter has no jitter filter** — any motion, including a 1 px jiggle, resets it. In OS mode (Windows/macOS) a mouse jiggler or a vibrating desk therefore counts as ACTIVE; the `PointerFilter` that protects the browser path does not apply (**limitation L1**). Lock/suspend signals could not be generated here.

The claim that Linux's counter is unreliable under **Wayland** is *unverified*: the X11 counter works, Wayland was not available. The design excludes Linux from OS mode on that belief; evidence for it is documented-only.

**Differences between environments (documented, not observed):** Windows/macOS use the OS counter and lock/suspend signals; Linux and web use window events and cannot see lock; web cannot see suspend (a gap, not AWAY).

#### 3. Browser results

**Chromium 130 (real, headful, real timers, real visibility and focus).** Idle threshold set to the 60 s minimum so phases stay short. Run 1: a continuous script. Run 2: single-input-kind bursts separated by 70 s quiet gaps so each kind is attributable (Run 1 phases fell inside the idle threshold of each other, so ACTIVE legitimately continued across them and cannot attribute kinds — see note).

| Check | Result | Verdict |
|---|---|---|
| Pointer events (real CDP mouse moves) | 14.1 s ACTIVE of 15 s, evidence `["pointer"]` only | **PASS** |
| Keyboard | 8.0 s of 10 s, evidence `["key"]` only | **PASS** |
| Scroll (wheel) | 9.0 s of 10 s, evidence `["scroll"]` only | **PASS** |
| Click | 9.0 s of 10 s, evidence `["click"]` only | **PASS** |
| **Pointer jitter ±1 px @ 100 Hz for 20 s** | **0.0 s ACTIVE, no ACTIVE interval at all** | **PASS** |
| 90 s of inactivity | 90.1 s IDLE, 0 ACTIVE | **PASS** |
| **Hidden tab** (tab B brought to front; A `visibilityState=hidden`, `focus=false` — observed, not assumed) with 40 s of CDP-delivered key events **and** page-script `dispatchEvent` aimed at A | **0.0 s ACTIVE, 0 intervals** | **PASS** — hidden tabs cannot generate active time |
| Refresh mid-activity (`pagehide`) | 3 intervals produced → 5 stored after reload (adds the in-progress), **0 lost**; ACTIVE 18.3 s / 18.2 s of two 20 s typing phases (≈3.5 s = reload downtime) | **PASS** |
| Network interruption (CDP `emulateNetworkConditions` offline — emulated network on a real browser) | 14 intervals held while offline (uploader failed), **all delivered after reconnect**, outbox 0 | **PASS** (emulated) |
| No overlap within one device | 0 overlapping intervals among 23 stored | **PASS** |
| Multiple tabs, alternating foreground (60 s window) | ACTIVE 48.8 s + IDLE 12.2 s of 66 s; only the foreground tab emitted; no double time | **PASS** for time accuracy |
| Multiple tabs — **persisted outbox** | of 14 intervals produced across two tabs, **5 were missing from `localStorage`** (last-writer-wins on the shared key); both tabs still held theirs in memory and delivered at the end | **PARTIAL / FAIL for crash-durability** (D2) |
| Browser minimisation, laptop sleep, window blur | not exercised (hidden tab and tab switching exercise the same `setObserving(false)` path) | NOT TESTED |
| Multiple browsers | one browser engine only | NOT TESTED |
| **Firefox** | not installed | **NOT TESTED** |
| **Safari** | not available | **NOT TESTED** |

Note on method (a mistake of mine, corrected): the first run's "jitter" phase showed 30 s ACTIVE. That is the designed gap tolerance — the next real input arrived inside the 60 s threshold — not a jitter failure. The isolated run is the valid evidence.

#### 4. Source precedence verification

I read `reconcile.py` and the engine independently, wrote scenario tests from the brief's list (`tests/test_validation_precedence.py`, 14 tests, written without reusing earlier ones), and ran each scenario again through the **real database and HTTP API** (`test_validation_e2e.py`).

| # | Scenario | Result | Verdict |
|---|---|---|---|
| 1 | Cursor ACTIVE vs legacy IDLE | cursor wins; active 10 min, idle 0 | **PASS** |
| 2 | Cursor IDLE vs legacy ACTIVE | cursor wins (legacy cannot see other windows) | **PASS** |
| 3 | Cursor unavailable, legacy ACTIVE | legacy fills | **PASS** |
| 4 | Cursor unavailable, legacy IDLE | legacy fills | **PASS** |
| 5 | Identical intervals, all sources | counted once | **PASS** |
| 6 | Conflicting timestamps | legacy fills **only the part the cursor did not observe** | **PASS** |
| 7 | Missing cursor events | gap filled by legacy, nothing else | **PASS** |
| 8 | Delayed cursor events | a late cursor interval takes authority from legacy that arrived first; nothing added | **PASS** |
| 9 | Duplicate events | idempotent at ingest and in reconcile (200 shuffles with duplicates) | **PASS** (after fix D3) |
| 10 | Out-of-order events | result independent of order (200 random shuffles) | **PASS** |
| 11 | Devices disagree | union by strength: ACTIVE+IDLE = ACTIVE once; partial overlap 15 min not 20; a lock does not outrank another device's idle; a declared break does | **PASS** |
| – | Through the real DB: cursor IDLE / legacy ACTIVE / no-cursor+legacy ACTIVE / cursor ACTIVE+legacy IDLE / no-cursor+legacy IDLE | dashboard 20 min active, 20 min idle, source split exactly as expected | **PASS** |
| – | **Server-derived meeting events handled by their own authority** | **There is none.** `server_derived` only ever means "connected, nothing observed" (UNKNOWN). `MEETING` exists solely as a client claim; telemetry-svc maps no call/meeting events | **FAIL** (D1) |
| – | Historical records not silently rewritten | a day with legacy counters: all eight legacy columns byte-identical after re-rollup; new figures sit in `rec_*` beside them | **PASS** |
| – | Late arrivals for a past, already-reconciled day | were stored but **never counted** (30 min shown instead of 60) | **FAIL → fixed (D4)**, now **PASS** |

#### 5. Accuracy measurements

**Method.** Scripted input with known 10-minute durations through the real `CursorActivity` controller, engine, outbox and uploader on a fake clock (`cursorActivity.accuracy.test.ts`) → the recorded intervals posted to the real ingest endpoint → real rollup → real dashboard summary API (`test_validation_e2e.py`). **This is a simulation of input**: it measures the software against a script, not a person at a device. Each interval batch was also **posted twice** to measure replay.

| Scenario (10 min unless noted) | Expected A / I / Away / Meet / Task (s) | Dashboard | Error (s) |
|---|---|---|---|
| Keyboard (key every 2 s) | 600 / 0 / 0 / 0 / 0 | 598 / 2 / 0 / 0 / 0 | −2 / +2 |
| Mouse (40 px every 1 s) | 600 / 0 / 0 / 0 / 0 | 599 / 1 / 0 / 0 / 0 | −1 / +1 |
| Scroll (wheel every 1 s) | 600 / 0 / 0 / 0 / 0 | 599 / 1 / 0 / 0 / 0 | −1 / +1 |
| Inactivity | 0 / 600 / 0 / 0 / 0 | 0 / 600 / 0 / 0 / 0 | 0 |
| Meeting, no interaction | 0 / 0 / 0 / 600 / 0 | 0 / 0 / 0 / 600 / 0 | 0 |
| Explicit task focus | 600 / 0 / 0 / 0 / 600 | 598 / 2 / 0 / 0 / 598 | −2 / +2 / −2 |
| Device sleep, desktop OS mode (30 s work, 600 s suspend, 10 s after) | 30 / 10 / 600 / 0 / 0 | 29 / 11 / 600 / 0 / 0 | −1 / +1 |
| Web tab frozen 10 min (60 s typing first) | 60 / 0 / 0 / 0 / 0 | 58 / 2 / 0 / 0 / 0 (frozen 10 min **unclaimed**) | −2 / +2 |
| Network down 10 min, delivered after reconnect | 600 / 0 / 0 / 0 / 0 | 598 / 2 / 0 / 0 / 0 | −2 / +2 |
| Two devices active at once | 600 / 0 / 0 / 0 / 0 | **598** / 2 / 0 / 0 / 0 (**not 1196**) | −2 / +2 |
| Hidden tab, 5 min of events | 0 | nothing recorded | 0 |

- **False active time:** 0 s in every scenario where nothing was happening. **Missing activity:** ≤ 2 s per 600 s (0.33 %) — the tail after the last input is recorded as IDLE by design (the scripts type every 2 s, so up to 2 s is the cadence, not an error).
- **Duplicate duration:** 0 s — two devices and replayed batches add nothing (replays accepted 0 intervals).
- **Session recovery:** 14 of 14 intervals held offline were delivered; nothing duplicated.
- **Interval reconciliation accuracy:** dashboard figures equal the script within the tail rule for all 12 scenarios; the cursor/legacy mixed day matched to the second.

**A bias found and fixed by this measurement (D3a).** When observation *ended* (tab close, sign-out, lock, tab hiding, a frozen process) the engine closed an ACTIVE interval at the end time instead of at the last input. Measured: **a person who typed for 58 s then went quiet for 4 min and closed the page was recorded as 300 s ACTIVE** (the same quiet time is IDLE if the engine keeps running). The bias was up to one idle threshold of false active time per session end. Fixed in `engine.ts`; the earlier numbers looked "perfect" (exactly 600) precisely because of it.

#### 6. Cross-device reconciliation

PASS (see §4 rows 11 and the two-device row in §5). Added finding fixed during validation (D3b): **two concurrent sessions (two open tabs) made `server_derived` UNKNOWN time count twice** — 120 minutes inside a 60-minute window, inflating "Not observed" and `rec_online_ms`. Fixed by taking the union of server inferences first. Known edge: legacy beacons from a client that sends no `deviceId` resolve as a *separate* device, so a stale cached web tab alongside a new one can contribute a second voice (limitation L4).

#### 7. Security assessment (modified client, real HTTP surface, real Postgres)

`test_validation_manipulation.py` — 20 attack tests; tests named `LIMITATION_*` assert behaviour that succeeds by design so it cannot change silently.

| Attack | Outcome | Verdict |
|---|---|---|
| Fabricate cursor events | **Succeeds within the wall clock**: a client claimed 24 h ACTIVE for a day and the dashboard showed 24 h | **Accepted limitation (L2)** |
| Excessive durations (5 devices × 24 h) | capped at 24 h (union), not 120 h; single interval > 1 h refused | **PASS** |
| Replay a batch 25×; same interval in a new batch | 0 new rows; 1 stored; time unchanged | **PASS** |
| Same interval under 30 different device ids | 30 rows stored (bounded by daily quota) but **time unchanged** (unioned) | **PASS** |
| Forge a device id / reuse another user's interval id | separate rows owned by the caller; victim's data and totals untouched | **PASS** |
| Invalid timestamps (future, 8 days old, zero length, end before start, no offset, `9999-12-31`, non-UUIDs, 201 intervals, bad enums, bad platform) | refused (422 or per-interval reason); never a 500 | **PASS** |
| Bypass org tracking control | disabled org → `tracking_disabled`; member `PUT /settings` → 403; `orgId` in body → 422; org A's switch does not touch org B | **PASS** |
| Access another organisation | an **admin** of the wrong org gets 403/404/empty for summary, timeline, sessions, org summary; with the other org's DB context 0 rows (forced RLS) | **PASS** |
| Member reads a colleague | 403 | **PASS** |
| Modify or delete history | no PUT/PATCH/DELETE route (404/405) | **PASS** |
| Add time to a past day | **allowed for up to 7 days** (offline recovery); never reduces; never beyond wall clock; now takes effect automatically (D4) | **Accepted limitation (L3)** |
| Claim MEETING without a call | accepted at face value, kept out of IDLE | **FAIL** (D1) |
| Attach another org's task id | accepted (not verified) | **Accepted limitation (L5)** |
| Rate limit | 60/min per user, 61st → 429 | **PASS** |
| Storage flooding | 10,000 intervals/user/24 h, rest refused `daily_quota` | **PASS** |
| Oversized body | refused (413/422) | **PASS** |

**Residual limitation, stated plainly:** client-side interaction cannot independently prove a person was present. A modified client can claim any activity within the wall clock, and cursor jigglers defeat the OS counter. The record shows what software *reported*; the `source` and `confidence` fields and the wall-clock bound limit the damage but cannot eliminate it. It must not be the sole basis for a decision about a person.

#### 8. Performance (real server over TCP, 1 worker, shared host, scratch Postgres/Redis)

Steady-state: every device sends a legacy beacon and a 2-interval batch every 30 s, 1.5 devices/user, 5 % of devices also read the dashboard; **90 s per phase; load generator sharded across 4 processes** (a first run with a single-process generator produced a false "collapse" at 1,000 users — the generator, not the service, was the bottleneck; those numbers were discarded).

| | 100 users (150 dev) | 500 users (759 dev) | 1,000 users (1,509 dev) |
|---|---|---|---|
| Requests (90 s) | 923 | 4,648 | 9,150 |
| `POST /intervals` p50 / p95 / p99 (ms) | 16 / 30 / 41 | 23 / 105 / 252 | 230 / 701 / 1,150 |
| `POST /beacon` p50 / p95 / p99 (ms) | 23 / 42 / 87 | 31 / 137 / 340 | 273 / 718 / 1,153 |
| Errors | 0 | 0 | 1 client timeout of 9,150 |
| Server CPU (1 worker, steady window) | 8.7 % of a core | 41.8 % | **79.9 %** |
| Server RSS peak (idle 110 MB) | 113 MB | 117 MB | 130 MB |
| DB commits / tuples inserted | 947 / 2,476 | 4,709 / 12,123 | 9,615 / 23,830 |
| WAL written | 2.0 MB | 9.5 MB | 21.8 MB |
| Interval rows added | 1,800 | 9,064 | 17,822 |
| Interval table / index growth | 754 KB / 352 KB | 3.4 MB / 1.6 MB | 7.1 MB / 3.2 MB |
| Redis commands / keys / memory | 3,946 / 127 / +22 KB | 19,878 / 736 / +112 KB | 39,308 / 1,569 / +130 KB |
| Network (client→server / back) | 0.40 / 0.09 MB | 2.03 / 0.47 MB | 3.99 / 0.93 MB |

- **Capacity read:** one worker is near saturation at ~1,000 concurrent users on this host (80 % of a core, p95 ≈ 0.7 s); production runs two replicas but that was not tested. **PARTIAL** — single-process, shared host, no real Kafka.
- **Measured per-row footprint:** ≈ 400 B table + ≈ 180 B index ≈ 0.6 KB/row. This load is a deliberately dense stress shape (≈ 470 interval rows per device-hour); a real engine emits far fewer. **No real-traffic growth rate was measured**, so projected table size is not stated.
- **Backlog burst** (outage recovery: 1,000 clients each flush 100 intervals simultaneously): **100,000 rows in 15.9 s, 6,291 intervals/s, 0 errors**, CPU 73 %, RSS peak 339 MB, request p50 10.9 s (serialised by the 10-connection pool).
- **Daily rollup** (480 intervals/user/day, includes legacy rollups): **2.0 s / 10.8 s / 24.2 s** for 100 / 500 / 1,000 users; event-loop stall during it **max 91 / 157 / 180 ms**. Run in a worker thread; before that fix the stall was 1,459 ms.
- **Historical analytics (1,000 members):** member summary 30/90 d p50 ≈ 19 / 14 ms; roster 66 ms; **org-wide summary 30 d 1.58 s / 3.8 MB, 90 d 4.3 s / 10 MB** vs HEAD on identical data **1.33 s / 3.2 MB and 3.6 s / 8.6 MB** (+19 % / +20 %). Before this phase's fixes it was 2.59 s / 6.8 MB and 7.8 s / 18.9 MB (+94 % / +118 %) — a regression I introduced, partly fixed (D5).
- **Event processing lag:** NOT TESTED (no Kafka broker; not on the cursor path). **Redis:** limiter use only, measured above. **Multi-replica, pgbouncer, realistic disk:** NOT TESTED.

#### 9. Regression and compatibility

| Suite | HEAD (pristine extract) | Working tree | Conclusion |
|---|---|---|---|
| App, whole (`vitest run src`) | 11 failed files, 46 failed tests, 2,215 passed | **6 failed files, 28 failed, 2,446 passed** | **No file fails only in the tree.** The 6 are `CallRoom`, `CallRoom.tileStability`, `CallSpeakerFilmstrip`, `CallTile`, `useWhatsAppMediaForward`, `telemetryQueue` — identical 28 failures at HEAD. Five HEAD failures are fixed by other sessions' uncommitted work |
| Shared | – | 295 passed | |
| Telemetry unit | – | 184 passed, 2 skipped | `test_authz_guard.py` (another session's new file) cannot be collected: venv lacks `redis` — environment |
| Telemetry integration, my 3 files | – | 21 + 14 + 20 passed | |
| Telemetry integration, 10 existing files | – | all pass | |
| `test_api_roundtrip` | 18 failed / 12 passed | identical | pre-existing (removed agent-token endpoint) |
| `test_activity_sessions_api`, `test_otlp_bridge`, `test_sessionizer` | KeyError `'token'` / 404 | same | pre-existing, same cause |
| Desktop | – | 485 passed; 3 files unloadable | Electron not installed in the checkout — environment |
| `tsc` shared / app | – | clean | desktop: only `main-window-lifecycle.test.ts` (unchanged) |

**Classification of every earlier "baseline failure":** *pre-existing in HEAD* — the six app files above, `test_api_roundtrip` and the three agent-token files. *Environment* — desktop notification tests (no Electron binary in the checkout), `test_authz_guard` (no `redis` package). *Introduced by this implementation* — **none found**. *Unresolved* — all of the above remain unresolved; none was skipped or rewritten. Two of my own earlier engine assertions *were* changed in this phase, because they encoded the defect in D3a (they required ACTIVE to extend to the lock instant despite a 30 s silence); the change is documented in the test names.

Authentication, logout (`signOut` ordering), WebSocket presence, meetings, tasks, notifications and activity dashboards were covered by their **existing automated suites only** (no new failures vs HEAD). They were **not exercised against a running full stack** — **PARTIAL**.

#### 10. Defects

| # | Defect | Status |
|---|---|---|
| D1 | **No server authority for meetings.** MEETING is client-claimed only; a member can claim meeting time, and a real meeting with the client closed is not seen. The brief requires server-derived meeting events handled by their own authority | **OPEN — FAIL.** Needs messaging-svc call events (join/leave) consumed by telemetry-svc as a ranked source above client MEETING claims |
| D2 | **Multi-tab outbox is last-writer-wins.** 5 of 14 intervals missing from `localStorage` after alternating two tabs; delivery succeeds while tabs live, but a tab that dies before flushing loses its unsent intervals | **OPEN — PARTIAL.** Fix: merge-on-write by interval id, or a key per tab |
| D3a | False ACTIVE at observation end (up to 300 s per session end) | **FIXED + regression tests** (`engine.ts`) |
| D3b | Overlapping `server_derived` inferences double-counted UNKNOWN/online time (120 min in 60) | **FIXED + regression tests** (`reconcile.py`) |
| D3c | OS counter unreadable: tail claimed as IDLE until the 2nd failure noticed | **FIXED** (`cursorActivity.ts`: observation ends at the last good read) |
| D4 | Intervals delivered after their day was reconciled were stored but never counted | **FIXED** (`rollup_late` in the roller; test) |
| D5 | Org-wide summary 2× slower/larger than HEAD from additive per-member fields; `_merge_days` did 300k pydantic setattrs | **PARTLY FIXED** (now +19–20 % vs HEAD): unused fields excluded for members, accumulators on ints, unused jsonb columns not fetched. Residual +20 % open |
| D6 | The uploader dropped intervals on 404 (client ahead of server) | **FIXED** before this phase (retained and retried) |
| D7 | `activity_intervals` unpartitioned; real growth rate unmeasured | **OPEN — risk.** Tune `INTERVAL_RETENTION_DAYS` or partition before a large org |
| D8 | Org-setting changes not audit-logged to auth-svc | **OPEN** |
| D9 | `taskId` not verified against the user's tasks | **OPEN** (L5) |

#### 11. Platform-specific limitations

- **L1** OS-counter mode (Windows/macOS) has no jitter filtering: a jiggler or vibration counts as activity (measured on X11).
- **L2** Fabrication within the wall clock is possible for any modified client.
- **L3** Past days can gain time for up to 7 days (offline recovery); a policy knob, not a bug.
- **L4** A client sending no `deviceId` is treated as its own device.
- **L5** Task attribution is unverified; and **no UI surface declares a task** (§12).
- Web/Linux IDLE means only "no input in BlissWork"; web cannot see lock or suspend (gap, not AWAY); Linux cannot see lock at all; mobile reports nothing.
- Hidden-window timers are throttled by Chromium; the engine treats gaps > 3 min as unobserved.

##### Task tracking gap — confirmed, and the smallest safe integration (not implemented)

**Confirmed:** `CursorActivity.setTask` and `ActivityEngine.setTask` are defined and tested but have **no non-test caller**; every task-attribution path (wire, storage, `taskActiveMs`, dashboard split) is therefore dormant and shows 0.

**Smallest safe integration:** an explicit, user-started focus session.
1. A tiny client store `useTaskFocus` holding `{ taskId, startedAt } | null` (sessionStorage so a reload resumes it; cleared on sign-out).
2. One **Start focus / Stop focus** toggle on the assignee's task row (`routes/TasksAssignedBucket.tsx`) and optionally the always-visible `StickyWidget`; only one task at a time.
3. `CursorActivityBridge` subscribes to the store and calls `activity.setTask(id | null)` — nothing else in the engine, wire or server changes.
4. Safety rails: stop automatically on completing/withdrawing the task, on sign-out, after a cap (e.g. 8 h), and never start from a background signal. FOCUS only applies to *active* time (the engine tags ACTIVE intervals), so idle time inside a focus session is not credited.
5. Server follow-up (separate, small): verify `taskId` belongs to the user's org/assignments before accepting it (closes L5).

#### 12. Production readiness checklist

- [x] Engine, reconciler, ingest, rollup, dashboard API covered by tests that were run (shared 295, telemetry unit 184, integration 55 new)
- [x] Privacy: closed schemas, no field for forbidden data, hidden-tab and jitter behaviour verified in a real browser
- [x] RLS and cross-org isolation verified with an admin of the wrong org
- [x] Replay, duplicates, forged ids, bad timestamps, quota and rate limit verified
- [x] Accuracy within 2 s per 600 s on controlled scenarios (simulated input)
- [x] Precedence verified in pure code and through the real database
- [x] No regression vs HEAD in the app suite or telemetry suites
- [ ] **Windows desktop** validated on a real machine (OS counter, lock/unlock, sleep/wake, tray, crash/restart)  ← *required*
- [ ] **macOS desktop** validated on a real machine  ← *required*
- [ ] **Firefox and Safari** validated  ← *required*
- [ ] **D1** server authority for meetings, or the requirement formally waived and "In meetings" labelled as self-reported
- [ ] **D2** multi-tab outbox durability fixed
- [ ] Wayland behaviour measured (or Linux OS mode kept off and documented as unverified)
- [ ] Load test on production-shaped infrastructure (2 replicas, real pooler, real Kafka) — the 1,000-user single-worker result is a host-contended lower bound
- [ ] Legal/product sign-off on the notice-only monitoring basis; human review of the eight non-English catalogs
- [ ] Decide D7 (retention/partitioning) and D8 (audit log)

**To reach CONDITIONAL GO:** complete the three "required" real-environment items and either fix D1 or formally waive it. Everything else above is non-critical and may follow in a controlled rollout.

#### 13. Changes made during this phase

Source: `packages/shared/src/activity/engine.ts` (D3a); `packages/app/src/lib/cursorActivity.ts` (D3c); `services/telemetry-svc/app/reconcile.py` (D3b), `reconcile_store.py` and `jobs/rollup.py` (D4), `routes/analytics.py`, `analytics_dto.py`, `analytics_sql.py` (D5). Tests (new): `tests/test_validation_precedence.py`, `tests/integration/test_validation_e2e.py`, `tests/integration/test_validation_manipulation.py`, `packages/app/src/lib/cursorActivity.accuracy.test.ts`; (changed): `engine.test.ts`, `cursorActivity.test.ts`. The load and browser harnesses live in `/home/ubuntu/scratch-p7/` (outside the repo, not durable); promote them if the benchmarks should be repeatable.

**Last verified:** 2026-11-05 against the working tree; not against a live system.

#### 14. Phase 8 addendum — D7 retention and scalability

Phase 8 addresses the retention portion of D7 without changing the historical findings above:

- Cursor-primary intervals retain the separate `INTERVAL_RETENTION_DAYS` window (default 90 days).
- `legacy_os`, `legacy_renderer`, and `server_derived` inputs use `DERIVED_INTERVAL_RETENTION_DAYS` (default 30 days); derived retention cannot exceed cursor retention.
- A row remains protected while its `(org, user, day)` is unreconciled, up to a 2x safety valve (180 days for cursor-primary and 60 days for derived rows at defaults). Reconciled daily summaries remain after interval deletion.
- Late rollups skip days outside the derived retention horizon minus one day, preventing incomplete inputs from shrinking a stored daily result.
- The safety-valve mutation check failed when its reconciled-day guard was removed, then passed after the original SQL was restored. The complete cursor-primary interval file passed 24 tests on an isolated database.
- Regression execution was sequential and included environment/baseline failures and skips; see [the Phase 8 report](#merged-record-cursor-primary-telemetry--phase-8-implementation-report). They are not reclassified as passes.

`activity_intervals` remains unpartitioned. Partitioning was evaluated and deliberately deferred; the Phase 8 synthetic comparison output was not persisted, and this supplement makes no partitioning performance claim. The available row-density and storage-ratio measurements are Phase 7 synthetic results, not production growth data. No production-shaped retention, vacuum, or disk-reclamation measurement was made.

This mitigates the retention exposure in D7, but does not close its scalability risk: table growth and maintenance behavior remain unmeasured. The overall **NO-GO** decision above is unchanged.
