# Refresh-token transaction safety

**Audience.** Auth-svc and client engineers, and anyone judging whether a retry of `/auth/refresh` is safe. **Purpose.** The ordering, failure-point guarantees and client mapping that make "503 never signs you out" true.
**Path is an interface:** `packages/app/src/lib/refresh.ts`, `services/auth-svc/app/routes/auth.py` and `services/auth-svc/tests/integration/test_auth_http_lifecycle.py` cite this file by path.
**Status (dated 2026-12-08): fixed in the working tree, uncommitted at the time, not deployed; verified against a throwaway Postgres only.** Deployment state on 2026-12-30 was **not re-checked (Unverified)**. **Last verified 2026-12-30:** referenced files and identifiers exist (`REFRESH_REPLAY_GRACE` in `services/auth-svc/app/service.py`, the `refresh_outcome_unknown` 500 in `routes/auth.py` and `rust-services/auth-svc/src/routes/auth.rs`, `db_error` in `rust-services/auth-svc/src/error.rs`); no test was re-run.

Scope: `POST /auth/refresh` (public URL `/api/auth/auth/refresh`) in the Python auth-svc and its Rust twin.
Evidence labels used below: **[PG]** = executed against a real Postgres through the real router
(`services/auth-svc/tests/integration/test_auth_http_lifecycle.py`); **[unit]** = executed without a database;
**[source]** = read in source, not executed.

## 1. Ordering inside the request

```
read cookie/body token ── none ──► 401 {"code":"missing"}, NO database access, NO Set-Cookie   [unit, PG]
BEGIN                                       (one transaction, one connection)
  SET app.bypass_rls
  SELECT … FROM refresh_tokens WHERE token_hash = $1 FOR UPDATE      ← row lock: serialises concurrent presenters
  classify: unknown | expired | reused | deactivated | ok
    ok        → INSERT successor row, UPDATE old row (revoked, rotated_to), build session
    reused    → revoke the whole family  (unless the one-time grace below applies)
    other     → write nothing
  (rejections are carried OUT of the transaction as a value, not raised, so the
   family revocation is committed rather than rolled back)
  ── last statement of the body: body_done = true ──
COMMIT
respond: 200 + Set-Cookie (new token)   |   401 + Set-Cookie (cleared) for terminal codes
```

The new refresh token reaches the browser **only** in the response to this request. There is no other copy.

## 2. Exact guarantees, by failure point

| # | Situation | What the server answers | State in Postgres | Safe to retry with the SAME cookie? | Evidence |
|---|-----------|------------------------|-------------------|-------------------------------------|----------|
| 1 | Normal | 200, rotated cookie | old row revoked+`rotated_to`, one live successor | n/a | [PG] |
| 2 | No cookie | 401 `missing`, no Set-Cookie | untouched | n/a (nothing to retry) | [unit, PG] |
| 3 | Token expired / unknown / revoked / deactivated | 401 + terminal code, cookie cleared | revocation committed where applicable | **No** — terminal | [PG] |
| 4 | Two concurrent presenters of one token | row lock serialises; ≤ 2 successes (original + the one grace replay), further ones 401 `reused`; family revoked | never two live descendants | n/a | [PG] |
| 5 | DB unreachable / pool exhausted **before** commit (connect, any statement, lock wait) | **503** + `Retry-After: 2`, no Set-Cookie | rolled back — **identical to before the request** | **Yes. Provably safe**: nothing was rotated | [PG] DB severed; [PG] pool of 1 held |
| 6 | **COMMIT itself fails/ack lost** (server may or may not have applied it) | **500** `refresh_outcome_unknown`, no Set-Cookie, no Retry-After | **may be rotated** (test forces "applied, ack lost": rotation durable) | **Not unconditionally.** See §3 | [PG] real COMMIT executed, ack discarded |
| 7 | Client times out (30 s) after the server committed | the response is lost in transit | rotated | Only inside the 30 s grace window (§3) | [PG] |
| 8 | Retry after a 503 from row 5 | 200 | one rotation total | yes (row 5) | [PG] DB restored; same cookie rotates once |

**Retry after a 503 is therefore safe — but only for a 503 produced by an outage before COMMIT.** That is
the only place a 503 is produced on this route: the database-unavailable handler wraps exceptions that propagate
out of the transaction *body*; an exception raised after `body_done` is converted to the distinct
500 `refresh_outcome_unknown` (row 6) precisely so that it cannot be mistaken for a retry-safe 503.
(The earlier claim in this work that "a 503 always precedes the commit" was wrong for exactly this case and was
fixed in Python and Rust.)

## 3. Replay-grace semantics (what makes row 6/7 recoverable, and its limits)

`REFRESH_REPLAY_GRACE` = 30 s. When a token that has already been rotated is presented again:

* if the presented token's successor is the **latest** in its family, the family has not yet used its one
  forgiveness (`replay_granted_at IS NULL`) and the rotation happened ≤ 30 s ago → the server re-issues from the
  successor (one new token), records `replay_granted_at`, **200**;
* otherwise → **401 `reused`**, the whole family is revoked (theft-shaped).

Consequences, all [PG]:

* Ack-lost COMMIT (row 6): the browser still holds the old cookie. **One** immediate retry succeeds (200); a second
  presentation of the old value (e.g. a second tab that also held it) → 401 `reused` and the family is revoked.
* Client timeout then retry **after** 30 s (row 7): 401 `reused`, family revoked → the user must sign in again.
  This is a deliberate security trade-off (it cannot be distinguished from a stolen-token replay), not a bug.

## 4. What the client does with each answer (`packages/app/src/lib/refresh.ts`)

| Answer | Outcome | Behaviour |
|--------|---------|-----------|
| 200 | `ok` | install session |
| 401 + terminal code | `terminal` | sign out (the only path to the login screen) |
| 401 `missing` | `rejected` | no sign-out when a live session exists |
| **503** | `unavailable` | **never sign out, never redirect**; retried with bounded backoff (3→6→12→…≤30 s; boot screen: 3 retries 3.5/7/14 s then "Try again") — safe per row 5 |
| **500 `refresh_outcome_unknown`** | `ambiguous` | **no automatic replay**; surfaced as "Sign in again" (one user-initiated action); verified by `authFlow.routes.test.tsx` (exactly one request) |
| network error / timeout | `offline` | not terminal; the next attempt is the single grace-window retry |

## 5. Rust twin

`rust-services/auth-svc/src/routes/auth.rs::refresh` opens one transaction, rotates, commits on both the accepted
and the rejected path, and (new) maps a failing `tx.commit()` to `ApiErr::domain(500, "refresh_outcome_unknown")`.
DB-unavailable errors map to 503 + `Retry-After: 2` (`error.rs::db_error`). Evidence recorded on 2026-12-08: `tools/dev/cargo.sh test -p auth-svc` 174 passed / 0 failed / 1 ignored, and the Postgres run `auth::` 19/19
(see `COOKIE_AND_SESSION_AUDIT.md` §9). The compile/run record that was kept in `FINAL_RELEASE_READINESS.md` is not in the tree (never committed); not re-run on 2026-12-30.

## 6. Residual risks (not removed by this work)

1. Row 6/7 users whose retry lands after 30 s are signed out. Extending the window or returning the successor
   idempotently would be a product/security decision, not made here.
2. A 503 emitted by **Caddy** with no upstream (bare body, no `X-Request-Id`) carries no information about whether
   a request reached auth-svc. For `/auth/refresh` that is also safe to retry (the upstream either never saw it or
   rolled back), **unless** the upstream committed and the proxy lost the response — the same ambiguity as row 7,
   handled by the grace window.
3. Production behaviour of the edge was not observed (no production access).

## Related documentation

[`COOKIE_AND_SESSION_AUDIT.md`](COOKIE_AND_SESSION_AUDIT.md) (cookie contract, regression evidence, staging plan) ·
[`../architecture/AUTHENTICATION_AND_SESSION_MANAGEMENT.md`](../architecture/AUTHENTICATION_AND_SESSION_MANAGEMENT.md) §1.3–§1.4 (rotation, replay grace, client outcomes) ·
[`../architecture/FRONTEND_LOADING_AND_NAVIGATION.md`](../architecture/FRONTEND_LOADING_AND_NAVIGATION.md) §8.
