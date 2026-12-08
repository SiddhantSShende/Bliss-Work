# Desktop OTA — implementation

Controlled, server-driven **configuration** for the Windows (Microsoft Store) desktop app. No remote code of any kind.

## 1. Data model (auth-svc migration `0044_desktop_feature_control.sql`)

One table, `feature_config_revisions`: an immutable revision of the whole document for one scope (`global` or
`organization`). Current = highest `version` for the scope. Rollback inserts a copy as a new revision. Enforced in the
database: append-only trigger (UPDATE/DELETE refused), unique `(scope, org, version)`, scope/org check, `reason` 1–500,
RLS enabled **and forced** (`feature_config_visibility`: read = global rows, or own org, or bypass; write = bypass only).
Idempotent. Rollback script (never run at startup): `services/auth-svc/rollback/0044_desktop_feature_control_down.sql`
(drops the history — export first).

## 2. Backend (`services/auth-svc/app/feature_control/`)

| Module | Responsibility |
|---|---|
| `catalogue.py` | The only place feature ids exist: 7 modules + 3 sub-features, 7 dashboard widgets, TTL/stale bounds. `wired_in` marks what the client actually honours |
| `schema.py` | Strict pydantic validation → canonical document; `diff`, `high_impact`; errors carry paths, never values |
| `resolve.py` | Pure precedence/explain/payload/ETag |
| `versions.py` | Version parse/compare |
| `store.py` | Reads; `publish` = per-scope advisory lock → base-version check → no-change check → confirmation check → **audit entry → insert** in one transaction |
| `client_routes.py` | `GET /config/client` (org session) |
| `admin_routes.py` | `/admin/v1/feature-control/*` (permissions `features:view`/`features:manage`) |

## 3. Desktop client (`packages/app/src/lib/featureControl/`, `packages/shared/src/api/featureControlClient.ts`)

* `schema.ts` strict zod re-validation of every response and every cache read. `catalogue.ts` mirrors the server catalogue
  (a vitest drift test parses `catalogue.py` and fails if they differ).
* `controller.ts` (framework-free, fully unit-tested with fake timers): cache-first start, single-flight refresh, ETag
  revalidation (a `304` renews the cache timestamp), exponential backoff 30 s → 15 min honouring `Retry-After`, ±10 % jitter,
  refresh on focus/online/visibility, hard expiry at `maxStaleSeconds`, identity change (user **or org**) drops config and
  cache, sign-out clears the cache.
* `cache.ts`: `localStorage` key `tb.featureControl.v1`; envelope `{v, identity, fetchedAt, raw}`; contains no tokens;
  corrupt/oversized/future-dated/foreign-identity entries are deleted.
* `FeatureControlProvider.tsx`: active **only** for `config.kind === "electron"`. Web/mobile/tests/sticky windows get inert
  all-on defaults — the website is unchanged and independently deployable.
* Gating: `FeatureRoute` wraps every module route in `App.tsx` (direct links, bookmarks, notification links land on a calm
  "not available" screen with a way out); `Rail`/`MoreTab` hide entries; `AppShell` drops the list pane; `/app` index lands on
  the first enabled module; `Tasks` hides Export; `WorkspaceOverview` renders widgets from the served order/visibility.
  The Settings and Organisation navigation entries are deliberately **not** remotely hideable, so a user can always reach sign-out and workspace switching.
* `UpdateRequiredGate` replaces the signed-in UI below the minimum version (Open Store · Check again · Sign out).
  `ConfigBanner` shows the announcement / "update available" strip (text only, session-dismissible by notice id).
* Store link: `window.open` → Electron's existing `setWindowOpenHandler` → `openExternalSafely` (https only) → system browser.

## 4. Admin UI (`features/admin/FeatureControlSection.tsx`, `featureControlModel.ts`)

Admin Panel → Product → **Desktop controls**: scope picker (global / organisation), per-feature inherit/on/off + kill switch,
widget order/visibility, announcement, version policy, refresh, mandatory reason, **Preview** (diff, impact, effective
before/after) before **Publish**, forced confirmation for high-impact changes, optimistic-concurrency conflict messages,
history with per-revision diff and **Roll back**. The effective-for-organisation table explains why each feature has its value.

## 5. Operational switches

No new environment variable, env file, container or service. The feature is live as soon as the migration is applied and
auth-svc is the new build; until an operator publishes something, every client receives all-defaults (behaviour unchanged).
