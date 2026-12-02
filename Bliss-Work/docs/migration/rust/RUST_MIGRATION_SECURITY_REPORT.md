# Rust migration: security report

Status date 2026-11-28. Evidence only: each row says what was executed or read, and where it stops. Nothing here is a penetration test. Tests run on throwaway infrastructure (see
`RUST_MIGRATION_TEST_REPORT.md`); no production data, secret or traffic was used, and no value in `.env.prod` was read except the non-secret selector `DATA_KEK_PROVIDER` (which is unset).

## 1. Controls with executed evidence

| Control | Evidence | Scope and limits |
|---|---|---|
| Tenant isolation in the database (FORCE RLS) | `bliss-db` `tests/rls.rs` 13/13 on Postgres 17: a tenant transaction sees only its own rows; no context returns nothing and refuses writes; cross-tenant UPDATE/DELETE touch nothing; the tenant identity does not survive commit, rollback, drop, error, panic or a cancelled future on a reused connection; concurrent tenants on a tiny pool never see each other; a role that bypasses RLS is refused at startup unless explicitly downgraded | The shared crate every Rust service uses. Per-service query-level isolation (that each handler sets the right org) is only covered where a service's own tests do so; **auth-svc has no behavioural tests yet** |
| Per-org key isolation (`org_keys`) | `bliss-crypto` `pg_dek_store` 8/8: forced RLS on `org_keys`, rolled-back transaction leaves no key row/cache, two replicas racing create one DEK under the same advisory lock Python takes, Python-written rows readable | real Postgres, real Python-compatible table |
| Cryptographic compatibility with the production Python `Cryptor` | `run-interop.sh` against image `task-board/auth-svc:3d28c0ce`: `crypto.py` byte-identical to the repo's; Rust decrypts Python's corpus; Python's production `Cryptor` verified 1,746 Rust-produced items, **0 mismatches**; tampered ciphertext, wrong org, truncation all fail identically; version range enforced before any work | both directions; test key material only |
| Secret hygiene in error/debug output | unit tests: database URL and password never appear in Debug or errors (`bliss-db` config); KEK/DEK/vault errors never contain key material, address or token (`bliss-crypto`) | unit level; log pipelines and process environments not inspected |
| Authn/authz building blocks (JWT verification, JWKS, authz-version guard) | `bliss-auth` and `bliss-authz` `run-live-tests.sh` pass: generated cases replayed against goldens recorded from the real Python `verify_bearer` / authz guard, with a real Redis (python_parity, jwks_parity, org helpers) | the shared crates against Python-recorded goldens; per-service wiring (that each handler applies the guard to the right routes) is not independently tested |
| Kafka transport security | `bliss-kafka` against a real broker incl. SASL SCRAM-SHA-256/512: 9/9 | test credentials only; production broker config not touched |
| SQL injection (static) | Review of all 34 sites where SQL text is built with `format!` in auth, billing, task, messaging, notification: the only interpolations are compile-time constants, table names taken from fixed lists (`PURGE_TABLES`, the three message tables, the notification prune table list) and `$n` placeholder numbers; every user-supplied value (including ILIKE patterns `%{text}%`) is pushed to a bind list and passed through sqlx | read-only review by one reviewer, sampled by pattern (`where_sql`, `ws_clause`, `scope`, `eligible`, `clauses.join`, `table`); not a taint-analysis proof. sqlx statements elsewhere use bind parameters |
| Non-destructive migrations | the ledger test applies all 170 legacy files on Postgres 17 and checks Rust checksums equal Python's; this work added **no** migration | production ledger not touched |
| auth-svc behaviour against a real database | 141 real-Postgres tests, 141 pass, run twice in a row (agent worktree, 2026-11-28; ~175 s each; one throwaway Postgres 17, unprivileged NOBYPASSRLS role): complimentary subscriptions (18), AEIV webhooks/status/hand-over (24), billing sync job (17), donations (20), AEIV feed (8), internal entitlement endpoint and token (8), multi-tenant isolation and rollback (7), migrations/ledger (3), outbox concurrency (9), auth flows incl. refresh rotation/reuse and lockout (19), RBAC (8). Every first-run failure (17 of 59) was a test defect checked against the Python source; no service defect | against the **older** auth-svc sources in that worktree; re-run against the main tree (which another session is editing) is in progress. AEIV and billing-svc are fakes; Kafka is a recording sink; no Redis, so org-suspension gating, authz-version propagation and Redis rate limits are NOT covered. CAPTCHA off. MFA, audit-integrity, org lifecycle/purge, admin panel, most invite and owner-governance Python tests are not ported (list in `auth-svc-integration-tests.md`) |
| Meeting-presence guard (stale/untimed SFU join cannot re-open a closed participant or replace its session) | kept in Rust and covered by `meeting_pg` (33/33); the only divergence from the approved branch (`MarkJoinedFromSFU` passing the current time) was corrected, not weakened | Prod-Sid's Go does not have the guard; Rust is ahead of it (owner decision D1) |

## 2. Security-relevant behavioural differences found by differential runs

| Difference | Legacy | Rust | Classification |
|---|---|---|---|
| Malformed identity claim (non-UUID `org_id`/`sub` string, sticky-svc and integrations-svc) | unhandled 500 (bad bind parameter reaches Postgres) | 401 `missing claims` before any query | LEGACY DEFECT CORRECTED / hardening; owner sign-off open (D-I7). A related integer-claim case was an artifact of an older legacy image |
| Non-UUID connection id on integrations DELETE | unhandled 500, skips the security-header middleware | 404 | LEGACY DEFECT CORRECTED (D-I1) |
| Health/readiness while Redis (rate-limit store) is down | 500 | 200 (fail-open) | INTENTIONAL (D-I4): probes no longer depend on the limiter, but a down rate-limiter now fails **open** for health only |
| Rate-limit buckets | slowapi | different bucket model (D-06) | owner decision open; counters not shared in a mixed fleet |
| graph-gw: upstream error bodies read through a 1 MiB cap | unbounded | capped | INTENTIONAL HARDENING (not visible to the harness); other graph-gw differences are classified in `graph-gw-migration.md`, none owner-approved |

## 3. Not verified (no evidence today)

| Area | Why not |
|---|---|
| auth-svc: MFA, org suspension gate (needs Redis), audit-integrity, org lifecycle/purge, admin panel, super-admin login | not covered by the 141 tests; see `auth-svc-integration-tests.md` |
| Session invalidation and logout semantics | same |
| SSRF protection (external mail `netguard`, OAuth/IMAP/SMTP dialling) | external-mail port in progress; the Rust service still refuses `EXTMAIL_ENABLED=true`, so no Rust SSRF guard is live; integrations-svc providers are fixed hosts (mock-tested only) |
| Webhook signature handling (Razorpay, AEIV) in Rust vs Python | billing differential harness not run |
| Audit logging parity | not compared |
| Idempotency and race conditions beyond what the services' own tests cover | differential/concurrency harnesses not run |
| Rate limiting as an attack control | bucket compatibility is an open owner decision; not load-tested |
| Input validation parity per endpoint | only the services with differential runs; others not compared |
| TLS to Postgres/Kafka/Redis in the deployed configuration | tests used plaintext on an isolated network (TLS parsing is unit-tested only) |
| Secret management in deployment | `.env.prod` deliberately not read; image builds prohibited so no container-level check |
| Dependency advisories | graph-gw agent ran `cargo deny` and `cargo audit` for its crate (one pre-existing `ttf-parser` unmaintained warning); the workspace-wide run was last green on 2026-11-25 and was not re-run today |

## 4. Risks and observations

1. **Availability of production while verifying (operational, high).** The VM was shut down by the hypervisor twice (2026-11-27 11:11 and 2026-11-28 05:10 UTC) after parallel build/test load on a memory-ballooned host with no swap. See `RUST_MIGRATION_BLOCKERS.md` section E. A memory guard was added to the cargo wrapper; verification work should move off this host.
2. **The CI policy proves configuration, not what is deployed.** `RUST_SERVICES=none` and registry/PRELOADED deploys can still run legacy images by design. A fallback to a legacy image is visible in the deploy log but is not itself a CI failure.
3. **Uncommitted security-relevant edits by other sessions** exist in the main tree (`auth-svc/src/{captcha,security,validate}.rs`, `routes/orgs.rs`, web client MFA parsing). They are not part of this migration work and were not reviewed here; they need their own review before any commit.
4. **Refresh-token reuse detection can be bypassed by a tight burst (pre-existing, Python and Rust).** `refresh_tokens.issued_at` defaults to `now()` (the transaction start) in both implementations' SQL, so with N concurrent refreshes of ONE token the "is latest in family" check can pass more than once (observed 3 of 8; the burst still ends with the whole family revoked and no 5xx). A thief holding a stolen refresh token could therefore mint a few token pairs in the burst before the family is revoked. Not introduced by the migration; Rust matches Python. Full analysis, mechanism (`issued_at` is the transaction START time while the row lock orders transactions by lock acquisition), the atomic correction design (record the grace replay on the stale row under the lock it already holds) and the required regression tests are in `R7-refresh-token-reuse-race.md`. **R7 stays OPEN** pending owner approval; the fix must be made in Python and Rust together, never in Rust alone; Python was not executed under a burst in this work. Test: `auth::concurrent_refreshes_with_one_token_never_error_stay_in_one_family_and_the_family_ends_revoked` (asserts the family ends revoked, stays one family and no 5xx; deliberately NOT the success count).
5. **Open owner decisions with security impact:** D-I7 (malformed claims 401 vs 500), D-I4 (health fails open), D-06 (rate-limit model), D1 (meeting guard branch), D-T1 (task recurrence deadline rules return 501 in Rust).
6. Real-provider behaviour (Google/Microsoft OAuth, IMAP/SMTP, Razorpay, AEIV, Slack) was not tested anywhere; all provider evidence uses mocks or fakes.
