# UI geometry refinement — completion report (2026-12-22)

Status: **implemented and verified on rendered pages for the web/desktop shared UI; not committed, not deployed.**
Scope: geometry/component styling only. No colour-theme, API, backend, routing, permission or schema change.

## What the app actually contains

The brief lists GRC modules (Assets, Risk, Control, Audit, Evidence, Policy, Incident, Change, Third-Party,
Entity Hierarchy, Data Catalog, Process…). **None of these exist in this codebase** — the app is Tasks / Chats /
Channels / Mail / Meetings / Members / Org / Analytics / Settings / Profile / Admin / auth screens. Only existing
pages were touched; nothing was invented.

Architecture: React 19 + Tailwind v4 monorepo. One shared token file, `packages/ui/src/theme.css`, is imported by
both the web shell and the Electron renderer, so a token change reaches both. The React Native app
(`apps/mobile`) has its own styling system and was **not** changed.

## Design tokens (packages/ui/src/theme.css, `@theme`)

Tailwind v4 builds `rounded-*` from `--radius-*`, so the scale was redefined once instead of editing ~500 call sites.

| Token | Value | Used by |
|---|---|---|
| `--radius-xs/sm/md` | 2px | tooltips, kbd, small chrome |
| `--radius-lg/xl/2xl/3xl` | 4px | buttons, inputs, selects, menus, cards, panels, modals, sheets |
| `--radius-pill` (new, `rounded-pill`) | 2px | chips, tags, count badges, tabs, segmented controls |
| `--radius-bar` (new, `rounded-bar`) | 0 | progress/meter/chart bars, heatmap cells |
| `--shadow-soft` | none | cards (flat, border-separated) |
| `--shadow-card` | light 2-layer | only overlapping surfaces: menus, popovers, dialogs |
| `--shadow-widget` | reduced | floating widgets |
| `.glass` | border, no shadow/inset highlight | all shell panels (rail, header, content) |

`rounded-full` was deliberately **kept** for avatars, status/unread dots, spinners, calendar day markers, clock dial
and the round call buttons. Pill-shaped labels/controls moved to `rounded-pill`.

## Changes

- Shared components: `Button` (rounded-lg, no glow, no hover lift, no press-scale), `Card`, `GlassCard`, `Input`/`Textarea`,
  `Badge`, `Avatar` (glow removed), charts `BarChart`/`Heatmap`/`RankedBars`/`StatTile`.
- Call sites (≈64 non-test source files): 43 pill chips/tabs → `rounded-pill`; 15 progress bars → `rounded-bar`;
  17 circular icon buttons/toggles → `rounded-lg`; popovers that relied on `shadow-soft` → `shadow-card`;
  decorative glows removed (active-nav drop-shadow filter, primary-button glow, bubble shadows, avatar glow,
  admin-login glow). The existing purple active indicator (gradient / `ring-accent`) is untouched.
- Charts: line caps/joins square (`butt`/`miter`) in Activity Pulse, member trend, sparkline, donut arcs, scatter;
  square data-point markers on Activity Pulse for ranges ≤ 31 days; bar caps squared. Datasets, colours, legends,
  tooltips, filters unchanged.
- Responsive: Workspace Overview card grid `lg:grid-cols-3` → `lg:grid-cols-2 xl:grid-cols-3`. At 1024px three
  280px-wide cards were too narrow for a 5-column table and the scatter chart (before: Ignored / In progress / Progress
  sat behind a horizontal scroll; after: all five columns visible). Validated at 390/768/1024/1280/1440/1920: kept.
  (A first attempt with `md:grid-cols-2` overflowed at 768px and was replaced.) Identical to before at ≥1280px.

## Person Workload

`packages/app/src/features/WorkspaceWorkloadTable.tsx` (the only implementation; used by `WorkspaceOverview`).

- Columns are now exactly: **Person, Assigned, Completed, Ignored, In progress.** Progress header, values, bar and its
  tooltip removed; In progress kept.
- Width: auto layout; Person column is `w-[30%] max-w-0 truncate` (long names truncate with a `title` tooltip), the four
  numeric columns are right-aligned and `whitespace-nowrap`, shrinking to wrapped small headers below a 22rem container.
  Validation found two defects in the first version (overflow at 768px; 41-char names / 5-digit counts forcing a scroll at
  1440px); both fixed. No horizontal scroll, header clipping or misalignment at 390/768/1024/1280/1440/1920, normal and
  stress data.
- Untouched: `completionRate` / `resolutionRate` on the DTO, backend, API, calculations (the scatter still plots
  `completionRate`). There is no export path for this table. Loading/empty states are the parent's spinner and the
  existing empty-hint paragraph — unaffected.
- i18n: removed now-unused `workloadTable.progress` and `progressTitle` from the 9 `tasks.json` locales (file formatting
  round-trips byte-identically).

## Verification

Status: **PARTIALLY VALIDATED** (gaps listed under "Not done / limitations").

Environment note: the repo's own `node_modules` is a stale, root-owned install from 2026-12-02 (176 lockfile packages
missing, 37 at the wrong version, incl. `react-router-dom`; no sudo here), so tests/rendering were run in a scratch copy
(`…/scratchpad/tree`) with a lockfile-faithful install (0 version differences vs `package-lock.json`), synced from the
working tree. Fix for the repo: `npm ci` as the owner. Production containers were not touched.

### Static / unit (final code, after the last Workload + grid edits)
- `tsc --noEmit` (app, ui): clean. ESLint on the 73 changed TS/TSX files in app/ui/web: clean.
- Vitest in the lockfile-faithful copy: app 3084/3084 pass (4 files read `apps/desktop` / `services/*` fixtures absent from
  the copy; they pass in the real tree), ui 122/122.
- Vitest in the **real** repo tree: shared 321/321, ui 122/122; app 130 files / 1834 tests pass, **138 files cannot load**
  (`react-router-dom` unresolved) and 3 tests fail: `CallRoomChunk.test.tsx` ×2 (same missing module) and
  `noOfficeReaders.test.ts` "real repository is clean" (the check flags another session's
  `docs/security/npm-remediation/final/probes/exceljs-zip.cjs`; unrelated to this work, not modified).
- `check-locales`: 72 → 64 problems; the 64 are pre-existing (e.g. `workloadTable.ignored` missing in 8 locales).

### Rendered (headless Chromium, API replaced by schema-generated fixtures; no production data)
- Populated views rendered and inspected: Analytics, Tasks (all statuses, long titles), Chats (long/short messages, system
  pills, task card), Channels, Mail list, Members, Meetings (week + month with generated events), Settings, Profile, New
  task dialog, profile/org/language/notification menus, Admin overview/users/workspaces/alerts/audit/integrations/
  settings/monitoring (hand-written fixtures typed from `features/admin/types.ts`). No horizontal overflow and no page
  errors on any route at 390–1920px.
- Dark themes: all six dark families × 7 screens audited before vs after. Text-contrast failure counts are identical
  (44/49 rows; the other 5 are load-timing noise) — the failing items are pre-existing (gradient logo text, 9px badge
  counts, initials on gradient). Visual inspection (blue, rose, lime, teal, bluePurple dark) shows legible, structured
  panels/dialogs. Note: dark glass borders measure only 1.08–1.22:1 against the panel (unchanged from before, below
  WCAG 1.4.11's 3:1 for UI boundaries) — a pre-existing weakness, not changed because the brief forbids new colours.
  The super-admin console has its own light theme and does not follow the user theme.
- Keyboard (real key events + CDP accessibility tree, light and teal-dark): Tab / Shift+Tab walks on analytics, tasks,
  chats and login all showed a visible focus change on every stop; 0 unnamed interactive controls on 13 pages including
  open menus; New task dialog is `role=dialog aria-modal`, traps focus through 30 Tabs, Escape closes and returns focus;
  profile/language/notifications/org menus open on Enter and close on Escape with focus restored; Space/Enter activate
  range tabs. Pre-existing gaps (not caused by this change, not fixed): profile/language `role=menu` popups do not move
  focus onto items with ArrowDown; org switcher lacks `aria-haspopup`; the notification bell is named only by `title`
  and its unread count is not in the name. No real screen reader was run.
- Tests changed: 3 that pinned the old `rounded-full` class on the system pill now assert `rounded-pill`; the Person
  Workload test asserts exactly five headers/cells and no progress bar/tooltip.
- Colour: the diff contains no colour-token edits. One deliberate exception: the *light-theme* `--glass-border` changed from
  a 70% white hairline (invisible on a white panel) to `var(--color-border)` so panels have a real 1px edge. Dark families
  keep their own tinted hairlines.

Screenshots: `~/ui-geometry-refinement-2026-12-22/validation/{before,after}/` (analytics, tasks, chats, mail, meetings,
settings × light/dark; admin light), `validation/admin-after/`, `validation/analytics-breakpoints/{before,after}/`
(390–1920px), `validation/harness/` (scripts + scenarios). Earlier set: `…/{before,after}/`. Before = same tree with the
touched files at `HEAD`.

## Not done / limitations

- Fixture limits: emoji render as tofu in headless Chromium; generated chat message kinds are random; Mail pages log React
  duplicate-key warnings caused by generated ids; the Meetings "Upcoming" list is empty because generated events fall
  outside the window; Admin fixtures are hand-written, not real backend output. The call room (`/call/:id`) and the
  remaining small modals (New chat, New mail compose) were rendered only in empty/default state, not with participants
  or media.
- Electron desktop shell and React Native app were not run (desktop inherits `theme.css`; mobile untouched).
- No real screen-reader testing; keyboard testing covered the main routes and the menus/dialog listed above, not every modal.
- The real-repo app suite cannot be run in full until `node_modules` is reinstalled by its owner.
- Left as circles on purpose: avatars, dots, calendar day/clock markers, call buttons.
- Cannot confirm this matches the "approved screenshot" pixel-for-pixel — it was not available to me; geometry follows the
  written spec.
- Work is uncommitted alongside the other session's pre-existing changes (subscription/billing files), which were not touched.
