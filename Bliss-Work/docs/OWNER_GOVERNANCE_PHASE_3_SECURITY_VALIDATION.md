# Owner Governance — Phase 3 Security Validation

Date: 2026-11-05 · Evidence for `OWNER_GOVERNANCE_PHASE_3_IMPLEMENTATION_REPORT.md`. Every number below comes from a command run in this session against a scratch Postgres (`127.0.0.1:55444`); nothing touched production or the dev stack.

**Independence caveat.** The tests and mutations were written by the same agent that wrote the fixes. This is not the independent final audit the Phase 3 brief asks for; that has **not** been done.

## 1. Test results (executed)

| Suite | Result |
|---|---|
| auth-svc unit (`tests/`, excluding `tests/integration`) | 464 passed |
| auth-svc integration (all of `tests/integration` except `test_admin_success_paths.py`) | 224 passed |
| `packages/app` — member + DeleteOrgSection files | 14 files, 107 passed |
| `packages/shared` vitest | 39 files, 286 passed |
| `tsc --noEmit` — `packages/app`, `packages/shared` | clean |
| `node scripts/check-locales.mjs` | OK (8 locales match English, 2743 keys) |

**Not run / not runnable:**
- `tests/integration/test_admin_success_paths.py` needs testcontainers/Docker and was not run.
- Mobile typecheck: red at baseline in untouched screens (not re-run).
- Full `packages/app` vitest: red at baseline; judged by the targeted files above.
- No cross-service tests: F-06 is not implemented.

## 2. What the integration tests prove

- **DB invariant (24 raw-SQL/two-connection tests):** the Owner's admin role cannot be deleted or changed, the Owner cannot be suspended, removed, moved or deleted, the owner column cannot be cleared or pointed at an ineligible user, `deleted_at` cannot be set early or reversed, audit rows cannot be rewritten while the org is live. Race tests run two real connections in both orders (transfer vs role delete, transfer vs suspend).
- **API (23 tests):** deletion and cancel authorization matrix (Owner / admin / member / former Owner), Owner stays signed in while others are signed out, live-admin matrix (suspended, removed, cross-org, revoked/expired session), billing never called before authorization, a 5xx during transfer is still audited, rate limits exist and throttle end to end.
- **Transfer (37 tests):** success, validation, replay (same actor + payload only), concurrency (different successors, identical requests applied once, transfer racing a role change returns no 5xx), rollback on mid-transaction failure.
- **Migrations (7 tests, throwaway databases):** legacy-data matrix — only a verified founder is assigned (never the most senior admin); the other seven situations come out ownerless and listed in `org_owner_review` with candidates; re-running preserves decisions and does not silently repair an invalid owner; a failing migration leaves nothing behind; the NOTICE report counts correctly.

## 3. Mutation testing

Method: for each mutation, copy `app/`, `tests/`, `migrations/` to a disposable directory, remove one guard, create a fresh database, run the relevant test files. The working tree was never mutated.

**22 of 23 caught.**

| # | Guard removed | Result |
|---|---|---|
| M1–M2 | `user_roles` / `users` triggers | caught |
| M3 | `FOR SHARE` in the owner-eligibility check | caught (race tests) |
| M4–M6 | `deleted_at` guard, audit append-only, orgs INSERT guard | caught |
| M7–M8 | Owner-only deletion / cancel | caught |
| M9–M10 | Owner revoked with everyone; Owner locked out while pending | caught |
| M11–M14 | session-route Owner rule; live-admin session / status checks | caught |
| M15–M16 | replay ordering; replay payload match | caught |
| M17–M18 | billing before authz; 5xx not audited | caught |
| M19 | migration guesses by seniority | caught |
| M20–M22 | transfer-while-deleting guard; unverified-successor; rate limits | caught |
| **M23** | **per-org advisory lock in transfer** | **SURVIVED** |

**M23, assessed honestly.** The transfer takes the per-org advisory lock and then `SELECT … FROM orgs FOR UPDATE`. Removing only the advisory lock changes no observable outcome: the row lock still serializes transfers against each other, and the trigger's `FOR SHARE` on the user and role rows stops a concurrent demotion from committing around the owner move (that is what the M3 race tests prove). I strengthened the race test (`test_transfer_racing_a_role_change_never_leaves_owner_ineligible` now also asserts no 5xx) and re-ran the mutation; it still survives. I treat it as a redundant defense-in-depth layer, not a test gap I could close without removing the other locks as well. The mutation of removing *both* locks was not run.

## 4. Residual risks

| Risk | Severity | Note |
|---|---|---|
| Demoted/suspended/removed admin's access token stays valid in other services up to 300 s (F-06) | High until decided | D1. TTL value comes from the repo's `.env*` files only; the running prod value was not checked. |
| Orgs without a valid Owner after migration | Operational | Listed in `org_owner_review`; needs a human per org. |
| Dead-Owner recovery is an operator runbook only (F-09) | Medium | D2. |
| Owner is not notified of a deletion request (F-01 remainder) | Medium | D3: the `org.delete_requested` event has no consumer. |
| DB superuser / table owner can disable triggers; `TRUNCATE` unguarded | Medium | D4. |
| Admin-vs-admin removal remains possible (F-11) | Per decision | Not implemented by instruction. |
| Old replicas cannot create orgs after 0027 | Operational | Drain order in the checklist. |
| Other writers to authdb outside this repo | Unknown | Could not be checked. |
| Translations of the new strings are unreviewed | Low | |

## 5. Verdict

**NO-GO** for deployment readiness. F-01 (notification), F-06 and F-09 are open, and the independent final audit has not been performed. Even when those are decided, this verdict means at most "ready for deployment review", not permission to deploy.
