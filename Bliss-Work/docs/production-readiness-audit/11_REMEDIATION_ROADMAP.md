# 11 — Remediation Roadmap

_Audit 2026-12-05 → remediation 2026-12-07 · audited commit `56f4525a` · remediation base `aa98ba6f` · static inspection + read-only host inspection; **nothing was compiled, run or deployed**._

Dependency-aware. **Gate** = must be true before the next phase begins. Phase 0 is new: the audited commit is not what runs in production, so first decide how the work reaches the live tree.

## Phase 0 — Establish a safe path (before anything else)

1. Decide where remediation lands: the live checkout is on `Prod-Sid`@`aa98ba6f`; the patch (doc 13) is made against it. Create a branch/PR from the patch rather than editing the production checkout.
2. **Do not push to `Prod-Sid`** until Phase 1 host steps are done: a push auto-deploys (OPS-03), and `origin/Prod-Sid` is still `56f4525a`, the commit that failed (OBS-01).
3. Provide a **non-production build host** (any VM with Docker, Go, Rust, Node, Python). Everything below that says "build/test" runs there.

Gate: build host exists; branch created from the patch.

## Phase 1 — Critical production blockers (data safety and visibility)

| Step | Findings | Depends on |
|---|---|---|
| 1.1 Confirm hypervisor snapshots exist (decides P0 vs P1) | OPS-01, DB-01 | access |
| 1.2 Run `install-host-timers.sh --dry-run`, review, install; set backup key + offsite target | OPS-01, DB-01, DB-03, DB-04, GO-01, SEC-B-01, ARCH-02 | 1.1 |
| 1.3 Take a backup, **restore it into a scratch DB**, record the evidence | OPS-01, DB-16 | 1.2 |
| 1.4 Enable observability profile, choose receiver, drill an alert | OPS-02, OPS-09 | — |
| 1.5 Decide donation rows (archive/retain), then `donation_archive.py remove --execute` on a prod copy first | PY-01, DB-02 | owner decision |
| 1.6 chmod 600 env files/keys; firewall allowlist for 5432; log-opts; delete the 66 GB build cache | OPS-07, OPS-08, SEC-B-15, DB-17, OPS-09, RS-05 | — |

Gate: restore proven; alert received; no unsafe-by-default host exposure.

## Phase 2 — Security and data integrity (on the build host, then staging)

1. Build and test the patch: `go test`, `pytest` (sandbox runner), `vitest`, `cargo build --locked` + tests, frontend typecheck/lint; fix what the **never-run** edits break (compile-risk list in doc 13: `Cargo.lock` edit, `liveness.rs`, Redis refactor, shutdown `select!`, `store.go` Migrate).
2. Stage the per-service environment change (SEC-A-01): recreate on staging, boot every service, then production in a window with `DEPLOY_RECREATE_STATEFUL=1`.
3. Kafka SASL/ACL overlay on staging, then prod (SEC-A-02, SEC-B-05).
4. Verify client-IP chain with two source IPs (SEC-A-03/B-04); keep CAPTCHA exemption empty (SEC-A-04).
5. Deploy TEN-01 (task-svc + messaging together); keep Rust task-svc/auth-svc off (parity guard).
6. Close owner decisions: call-content scope (TEN-02), billing RLS and GUC hardening (TEN-03/05, DB-11/13), org-delete step-up (SEC-A-05), KEK provider (SEC-B-06).
7. Enable WS tickets: Caddy `/ws-ticket` route, enable, then `WS_ALLOW_QUERY_TOKEN=false` (SEC-A-09 family).

Gate: full suites green on the build host; staging rehearsal incl. donation rows and drifted ledgers.

## Phase 3 — Reliability and performance

1. First real deploy through the new path (needs the pre-migration backup); then Rust image rebuild from the tested tree (RS-01).
2. Decide ARCH-03 (sentinel TTL) with security sign-off; confirm JWKS stale-if-error behaviour by stopping auth-svc on staging.
3. Run k6/load tests; set coverage floors from measured values (TEST-08, TEST-13); WS caps: change the explicit `WS_MAX_*=0` in `.env.prod` after sizing (GO-03).
4. Singleton ws-gateway: decide scaling approach (ARCH-13); Redis memory policy with the owner (ARCH-14).
5. Billing: owner decisions on credit wiring and refunds before enabling Razorpay (PY-02, PY-04, PY-25).

## Phase 4 — Architecture and code quality

Event-contract single source + codegen (proposal in docs/architecture/EVENT_CONTRACT_PROPOSAL.md, ARCH-15); API versioning/client negotiation (ARCH-16); Rust parity for task/auth/billing before any Rust-first promotion; test-hygiene plan (docs/operations/TEST_HYGIENE_PLAN.md: TEST-17/18/22); frontend virtualization and ESLint tightening (FE-09/10); desktop signing + mirror (APP-01/02); mobile pipeline if mobile ships.

## Phase 5 — Final regression and release verification

1. Re-run this audit's checks against the deployed commit (checklist doc 10): every row PASS with evidence.
2. Re-run `check-migration-backcompat` with a real base; re-run all gates; restore drill repeated; alert drill repeated.
3. Verify blocked checks that became possible (snapshots, scanners, live Kafka/Redis, Caddy IP placeholder).
4. Only then reconsider the recommendation.
