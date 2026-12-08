# Mobile OTA — test report

Date: 2026-12-07. Host: the production VM, so **no native build, no emulator/simulator, no Expo network access**. One heavy job at a time; sandbox runner for Python (disposable Postgres 17 + Redis 7.4 on an internal network, repo mounted read-only).

> **Not covered by any test below:** `expo-updates` downloading/applying a real update, Gradle/Xcode generating the embedded manifest, Expo refusing a runtime-mismatched update, gesture/screen-reader behaviour on a device, Store behaviour. See §6.

## 1. Commands and results
| # | Area | Command (cwd) | Result |
|---|---|---|---|
| 1 | Backend, mobile unit + integration | `tools/dev/python-svc-sandbox.sh auth-svc tests/test_feature_control_logic.py tests/test_feature_control_mobile_logic.py tests/integration/test_feature_control.py tests/integration/test_feature_control_mobile.py` | **182 passed** (desktop golden unchanged; mobile golden android + ios) |
| 2 | Backend mutation control | same files with `resolve.py` temporarily altered (restored byte-identical, verified) | the mobile tests **failed** as expected; restored ⇒ pass |
| 3 | Backend, whole auth-svc suite | `tools/dev/python-svc-sandbox.sh auth-svc -q -p no:cacheprovider` | **1773 passed, 7 skipped, 1 error, 0 failed** (counted from the progress lines; this `-q -q` run printed no totals line). The single error is `test_admin_success_paths.py::test_platform_breakdown_marks_android_unavailable_never_fabricates_zero`, a testcontainers/docker-socket failure (`FileNotFoundError` on the docker socket inside the sandbox) — the same class of environment error recorded for earlier auth-svc runs; it is not a logic failure but it was **not re-run in a working environment**. |
| 5 | Admin UI + model | `packages/app`: `npx vitest run src/features/admin` | 37 passed (7 new model tests, 7 new section tests) |
| 6 | Whole `packages/app` | `npx vitest run` | **262 files, 2999 passed** |
| 7 | `packages/app` types | `npx tsc --noEmit -p .` | clean |
| 8 | `packages/shared` | `npx vitest run`; `npx tsc --noEmit` | 302 passed; clean |
| 9 | Mobile, whole | `apps/mobile`: `npx jest` | **132 suites, 1969 passed, 1 todo, 0 failed** |
| 10 | Mobile types | `npx tsc --noEmit` | clean |
| 11 | Mobile lint | `npx eslint` on touched dirs | 0 errors, 33 `no-void` warnings (the repo's existing style) |
| 12 | Locale parity | `node scripts/check-locales.mjs` | OK — 8 locales, 24 namespaces |
| 13 | Runtime guard CLI | `node scripts/otaRuntimeGuard.js --check` | OK; with `ios/Podfile.properties.json` touched ⇒ exit 1 naming "native project files changed"; restored ⇒ OK |
| 14 | Desktop regression | `git status apps/desktop` vs pre-task snapshot; golden fixture test (#1) | no desktop file changed by this work (3 files were already modified by other sessions before it started) |

## 2. New mobile tests (all green)
`ota/__tests__/otaConfig.test.js` 19 (config consistency, channel isolation, secrets, guard) · `updates/__tests__/updateManager.test.ts` 13 · `updatesAdapter.test.ts` 6 · `UpdateProvider.test.tsx` 7 · `featureControl/__tests__/provider.test.tsx` 10 · `gates.test.tsx` 20 · `hydratedStore.test.ts` 6 · `segments.test.ts` 5 · `navigationGating.test.ts` 9 (with a negative control: removing one `gated()` fails it).
Existing mobile suites touched: `i18n.test.ts` (was failing at HEAD because three catalogues were unregistered; now passes), `stacks.test.tsx` (regex accepts `gated(...)`).

## 3. What the backend tests cover
Precedence (default → global → global platform → org → org platform → kill switches → parent); platform isolation (android layer never affects ios/desktop); desktop byte stability; notice targeting; version verdicts for native version × runtime allow-list (unknown/absent never restricts); store host allow-lists per platform; validation errors by path; high-impact confirmation for mobile changes; platform in kill-switch diff labels; org RLS/isolation; ETag/304 for mobile; rollback; audit; `runtime` param validation.

## 4. What the client tests cover
Schema per platform incl. cross-platform refusal and desktop-field rejection; cache (hydrate-once, write-through, unreadable storage, corrupt entry discarded, another identity's entry deleted, restart offline uses cache); controller behaviours (unchanged from desktop); provider (request params `{platform, version, runtime, schema, etag}`, org switch, sign-out, other platform's payload refused, unknown version/runtime never restricts, verdict recomputed locally); update manager (single-flight, throttle, back-off, busy refusal, rollback, failure reason sanitised, no-op when unsupported); gates and banner (unavailable state, Back to home, https-only store link, sign-out from the update screen, announcement as plain text, busy explanation); navigation coverage (every module screen gated with the right module, account/security screens never).

## 5. Mutation / negative controls performed
- Backend: altered precedence in `resolve.py` ⇒ failures ⇒ restored.
- Mobile navigation: removed one `gated()` ⇒ `navigationGating` failed ⇒ restored (file identical to backup).
- Runtime guard: real file touched ⇒ guard failed ⇒ restored.

## 6. Not verified (must be done on devices/CI — see `RELEASE_CHECKLIST.md`)
1. `npm ci` + Gradle/Pod resolution of `expo-updates` (root `node_modules` is root-owned; the package is **absent from `node_modules`**, so Metro would fail to resolve `expo-updates` until installed; the adapter's `require` is guarded only at run time).
2. Embedded manifest/fingerprint generation, update download/launch/rollback on Android and iOS.
3. Runtime-mismatch refusal by Expo; channel routing by the EAS build profile.
4. TalkBack/VoiceOver, dynamic type, small screens, tablet layouts for the new screens/banner.
5. Real deep-link behaviour for a disabled module.
6. Whole-fleet behaviour, Store review behaviour.
7. Backend against the real production DB role (`FORCE RLS`) and the `0043` start-up blocker.
