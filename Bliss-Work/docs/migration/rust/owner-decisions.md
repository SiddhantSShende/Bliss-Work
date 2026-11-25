# Owner decisions the migration needs

Last updated 2026-11-19. These are decisions only a human owner can make (security posture, commercial behaviour, data model). Nothing below was decided by the migration work, and no production security contract was introduced in code to paper over a missing answer. Evidence-backed recommendations are now available in [D-01](decisions/D-01-billing-tenant-isolation.md), [D-02](decisions/D-02-email-notification-tenant-isolation.md), [BW2-03](decisions/BW2-03-messaging-auth-and-crypto.md), and [region-bridge disposition](decisions/region-bridge-disposition.md); these do not close any decision without owner approval.

Source analyses (facts with `file:line` cites, no recommendations): [`analysis/d01-d02-security-model.md`](analysis/d01-d02-security-model.md) and [`analysis/redis-usage.md`](analysis/redis-usage.md). I spot-checked the load-bearing claims of the first against the repository (zero RLS policies in all three services' migrations; the quoted "no RLS in phase 1" statements; no limiter in billing-svc; the notification cross-org test exists; the staging stack uses the Postgres bootstrap user).

## D-01 (billing-svc) and D-02 (email-worker, notification-svc): tenant isolation

**Fact.** All three services have **zero** RLS policies and no `app.org_id` / `app.bypass_rls` anywhere in code or DDL. Each service role owns its schema (so it would bypass RLS unless `FORCE ROW LEVEL SECURITY` is set). billing-svc has no rate limiter. The design documents deliberately do not choose between A (keep and verify application-level filtering), B (add RLS) and C (accept the risk, signed).

**Questions that must be answered (one answer each, recorded once):**

| # | Question | Needed for |
|---|---|---|
| 1 | billing: was the absence of DB-level tenant isolation intentional (yes/no)? | decides whether option 2 happens before the port |
| 2 | billingdb: **A**, **B** or **C**? | everything below |
| 3 | If A/C: is "org predicate on entry queries, by-id queries afterwards" (about 30 by-id statements run after an org-scoped check) the accepted model, or must the Rust port add `org_id` to those statements too? | billing data-access layer |
| 4 | If B: (a) RLS only on the 9 `org_id` tables, or also add `org_id` to `credit_purchase_attempts` and `outbox`? (b) enabled only at Rust cutover (the Python service cannot run against it)? (c) which cross-org paths (Razorpay webhook order resolution, reconciliation, renewal scan, outbox poller) may use the system scope, and which must iterate per org? (d) must the Rust role be non-superuser, non-`BYPASSRLS` (the current `bliss-db` default)? The staging compose connects as the Postgres bootstrap superuser and cannot exercise RLS as written | policy migration, roles, staging harness |
| 5 | billing rate limiting: add it (yes/no)? Per route class, key (IP/user/org), store (Redis fail-open like peers, or fail-closed), numbers; is any upstream limiter relied upon (the diff mentions an external nginx-proxy whose config is not in the repo)? | billing middleware |
| 6 | Gate semantics: may Rust implementation start before the decision with sign-off only at cutover, or must the decision precede any code? (two documents disagree) | scheduling |
| 7 | Is a single per-callee `X-Internal-Token` with `org_id` taken from the URL an accepted trust boundary for `/internal/v1/billing/*`? | billing internal routes |
| 8 | email-worker and notification-svc: one decision or two? | D-02 |
| 9 | emaildb: A, B or C? If B: is a schema change adding an org column to `email_consumed` / `mail_transport` approved (historical rows have nothing to backfill)? | email-worker data access |
| 10 | notificationdb: must "a recipient sees notifications from every org after an org switch" remain? A test asserts it, so an `org_id`-keyed policy would contradict it. If yes: recipient-keyed policy, no RLS, or other? | notification-svc data access |
| 11 | `device_tokens` upsert that rewrites another row's `org_id`/`user_id` on a global token key: preserve (yes/no)? | notification-svc |
| 12 | Should billingdb and emaildb get an org-deletion data policy (none exists today)? | adjacent to D-01/D-02 |

**What is blocked, what is not** (details in the analysis, section 5):
* Not blocked: shared crates, Razorpay/HMAC/FX/state machines/DTOs/auth/outbox work in billing; SMTP/templates/Kafka in email-worker; notification-svc HTTP contracts and FCM.
* **Blocked** until answered: billing's data-access layer, role policy and rate limiting; email-worker and notification-svc data access under option B. email-worker and notification-svc cutovers need D-02 or an explicit sign-off.

**What I did meanwhile:** continued independent work only (shared crates, sticky-relay, the sticky-svc dependencies). Nothing in `bliss-db` or any crate assumes an answer; `bliss-db` keeps its fail-closed defaults (no superuser, no `BYPASSRLS` role, tenant context mandatory).

## Other decisions surfaced by the port (smaller, but real)

| ID | Decision | Current behaviour in code | Who/what it affects |
|---|---|---|---|
| D-05 | **Authz fail-fast window.** After a Redis failure the guard answers "degraded" for 1 s. Python re-arms the window on every rejected call (under steady traffic Redis is never probed again, so strict callers keep getting 503 after Redis recovered); the Go twin does not. | `bliss-authz` defaults to Go's behaviour (`ProbeAfterWindow`); Python's is selectable (`RearmOnReject`) and tested. The default never admits a request Python would refuse. | every Python service that adopts the Rust guard; confirm the default |
| D-06 | **Rate-limit bucket compatibility.** slowapi's key text and algorithm are library internals not present in the repo; a Rust limiter will not share buckets with still-running Python replicas, so the effective limit doubles during a mixed rollout. Per-route vs global scope of the 600/min default is also not readable from the repo. | no limiter has been written yet | sticky-svc and every slowapi service; pin the intended budget by decision |
| D-07 | **`av` as an integral float** (`2.0`): Python rejects, Go accepts. | follows Python (the service being replaced) | auth-svc JWT contract |
| D-08 | **`chrono` was identified as unmaintained** (RUSTSEC-2026-0543, informational, no vulnerability) when `rskafka` was in the build graph. It is no longer a dependency of the `rust-rdkafka` implementation; re-run the supply-chain gate before final policy status. | scoped `cargo deny` policy entry should be re-verified and removed if obsolete | supply-chain policy |
| D-09 | **Boost Software License (BSL-1.0)** added to the licence allow-list for `xxhash-rust` (a `redis` dependency). Permissive, OSI-approved, no copyleft. | allowed with a comment | licence policy |
| D-10 | **Resolved:** ADR-06 is implemented in `bliss-kafka` using `rust-rdkafka` as the unified producer/consumer client. | Existing sticky-relay real-broker evidence must be rerun because the producer implementation changed. Consumer rebalance, manual-commit and real-TLS integration remain to be proved. | every Kafka consumer (sticky-svc first); sticky-relay producer parity |
| D-03 | Production KEK backend | open (config question, not code) | deployment config only |
| D-04 | `provision-audit-roles.sql` (audit-role provisioning) | open (read-only check needed) | nothing in code |
| — | JWT `aud` validation | open | `bliss-auth` final field validation |
| — | region-bridge: migrate or retire | open | region-bridge only |

## integrations-svc: accepted differences and open questions (2026-11-20)

Found by the live legacy-vs-Rust differential (`rust-services/integrations-svc/tests/differential`). Each is a deliberate Rust behaviour; please confirm or ask for legacy-exact behaviour.

| ID | Difference | Legacy | Rust | Why |
|---|---|---|---|---|
| D-I1 | Non-UUID connection id on `DELETE /api/v1/integrations/{id}` (also `DELETE .../app-credentials`) | unhandled 500 (bad bind parameter; also skips the security-header middleware) | 404 `connection not found` | a 500 for garbage input is a legacy defect and pollutes alerts |
| D-I2 | `Retry-After` on 2xx | slowapi stamps it on success responses | only on 429 | no client reads it on success; bucket compatibility is D-06 |
| D-I3 | Concurrent refresh completion order | asyncio.gather of 5 | JoinSet of 5 | arrival order is not a contract (same set of calls; normalised in the diff) |
| D-I4 | `/healthz` and `/readyz` while Redis is down | **500** (slowapi storage error not swallowed) | 200, fail-open like peers | liveness/readiness should not depend on the rate-limit store |
| D-I5 | Invalid `Content-Length` | uvicorn text/plain "Invalid HTTP request received." | hyper empty 400 | HTTP-server-layer detail, status identical |
| D-I6 | `DATA_KEK_PROVIDER=kms` | supported | **refused at startup** | only the dev KEK provider is wired in Rust (D-03). A deployment using KMS must stay on Python |
| D-I7 | Invalid UUID claims (`org_id`/`sub`) | DB error -> 500 | 401 `missing claims` | same choice as the other Rust services |
| D-I8 | Kafka headers / tracing | `traceparent` only when OTel is on (it is off) | none; OTel not yet ported | tracing is deferred workspace-wide |
| D-I9 | `auth.events` offset reset | `latest` | the shared consumer uses `earliest` | only matters for a brand-new group (the production group has committed offsets); the purge is idempotent |
| D-I10 | Webhook receiver | none exists (removed in `7add122b`) | none built | nothing to port; building one would be a new contract. Tell me if inbound Slack/Gmail/Graph webhooks are wanted as new work |

| D-T1 | **Time-zone/DST library for task-svc** (`resolve_deadline`, recurrence, schedule creation) | not decided; a new dependency needs approval | task-svc schedules; see [packet](decisions/D-T1-timezone-library.md) |
| D-C1 | **`chrono` against the supply-chain gate** | `audit.sh` expects only `rskafka` as a dependent; actual dependents are telemetry-svc and integrations-svc | none until decided; see [packet](decisions/D-C1-chrono-policy.md) |
