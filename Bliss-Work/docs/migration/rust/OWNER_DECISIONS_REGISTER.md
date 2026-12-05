# Owner Decisions Register

> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `docs/migration/rust/decisions/D-06-task-svc-rate-limits.md` | [D-06 — Rate-limit budgets and bucket compatibility (task-svc first)](#merged-record-d-06--rate-limit-budgets-and-bucket-compatibility-task-svc-first) | `8fd1f15190a48fc1` |
> | `docs/migration/rust/decisions/D-I-integrations.md` | [D-I1 .. D-I10: integrations-svc accepted differences (decision records)](#merged-record-d-i1--d-i10-integrations-svc-accepted-differences-decision-records) | `d13c4cff79766539` |


> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `docs/migration/rust/owner-decisions.md` | [Owner decisions the migration needs](#merged-record-owner-decisions-the-migration-needs) | `bbe1710ec82a1db0` |
> | `docs/migration/rust/decisions/BW2-03-messaging-auth-and-crypto.md` | [BW2-03 — Messaging 401 investigation and crypto compatibility](#merged-record-bw2-03--messaging-401-investigation-and-crypto-compatibility) | `4b62af687de24dcd` |
> | `docs/migration/rust/decisions/D-01-billing-tenant-isolation.md` | [D-01 — Billing tenant isolation and database roles](#merged-record-d-01--billing-tenant-isolation-and-database-roles) | `d3c2b85cfc7d0ba1` |
> | `docs/migration/rust/decisions/D-02-email-notification-tenant-isolation.md` | [D-02 — Email and notification data isolation](#merged-record-d-02--email-and-notification-data-isolation) | `ceb7c86a76101105` |
> | `docs/migration/rust/decisions/D-C1-chrono-policy.md` | [D-C1 — `chrono` in the workspace (supply-chain policy versus actual use)](#merged-record-d-c1--chrono-in-the-workspace-supply-chain-policy-versus-actual-use) | `88a8b44de20bff89` |
> | `docs/migration/rust/decisions/D-T1-timezone-library.md` | [D-T1 — Time-zone / DST library for task-svc deadline and recurrence rules](#merged-record-d-t1--time-zone--dst-library-for-task-svc-deadline-and-recurrence-rules) | `5b1d0a0c5654dee1` |


Status as of the 2026-11-23 implementation phase. **No decision below was made, assumed or silently implemented.** Each row
names what is blocked, what continues without it, the options with their technical consequences, and a recommendation backed by
legacy behaviour. Evidence packets (with `file:line` citations): `decisions/`, `analysis/`, and `OWNER_DECISIONS_REGISTER.md` (section below); the integrations
records D-I1..D-I10 are in `OWNER_DECISIONS_REGISTER.md` (section below). A decision is closed only by a signed line in the **Owner answer** column.

Rule applied by every implementer: where a decision is open, the service reproduces the LEGACY behaviour behind a named boundary (that
is the conservative default, not a choice among the options), adds nothing the legacy service lacks (no new limiter, no RLS migration,
no new auth scheme, no date-time crate), and records the blocked functionality.

| ID | Question | Affected entries | Blocked functionality (exactly) | Continues without it | Owner answer |
|---|---|---|---|---|---|
| D-01 | Billing tenant isolation: application predicates (A), RLS + predicates (B) or signed risk acceptance (C) | 2 billing-svc | the production data-access layer policy: role grants, RLS policies, `org_id` on `credit_purchase_attempts`/`outbox`, billing rate limiting, system-scope use for webhook resolution/renewal/reconciliation/outbox | Razorpay/HMAC/FX, decimal and state machines, DTOs, auth, events, workers, all routes at legacy semantics | _open_ |
| D-02a | email-worker: are `email_consumed` / `mail_transport` global operational records or tenant-scoped | 4 email-worker | any RLS/org column/grant redesign; org-deletion and retention policy | SMTP, templates, Kafka consumption, dedup/claim/reaper at legacy semantics | _open_ |
| D-02b | notification-svc: recipient-owned cross-org visibility kept? `device_tokens` global reassignment kept? | 8 notification-svc | any RLS policy, change to cross-org visibility or token reassignment | HTTP contracts, FCM, events, outbox, purge at legacy semantics | _open_ |
| BW2-03 | Messaging authentication/crypto: the 401 root cause is unproven; is Go crypto verified against `bliss-crypto` both directions | 7 messaging-svc (and desktop refresh path) | any change to the token/refresh/crypto contract; sign-off of messaging cutover | port of the legacy verifier and ciphertext envelope AS IS via `bliss-auth` / `bliss-crypto` | _open_ |
| D-06 | Rate-limit bucket compatibility with slowapi (A: accept doubled limits during a mixed rollout, B: share buckets exactly, C: per-route budgets) | 11 sticky-svc, 12 task-svc, 13 telemetry-svc, 6 integrations-svc, 1 auth-svc, 8 notification-svc | exact bucket sharing with running Python replicas; whether `X-RateLimit-*` headers and fail-closed export are required | limiters at legacy numbers/scopes, Redis fail-open as legacy | _open_ |
| D-T1 | Time-zone/DST library for task-svc (A `jiff`, B `chrono-tz`, C PostgreSQL `AT TIME ZONE` + correction) and the `fold=0` contract | 12 task-svc, 13 telemetry-svc | `resolve_deadline`, DAILY/WEEKLY/MONTHLY `next_run`, scheduled/recurring creation, the schedule worker; a non-UTC `ROLLUP_TIMEZONE` in telemetry-svc | sweeper, list/cancel/reschedule, reassign, comments, reviews; everything behind the `TimeZoneResolver`/`ZoneRules` boundary | _open_ |
| D-C1 | `chrono` against the supply-chain gate (accept, or require removal) | 13 telemetry-svc, 6 integrations-svc, 12 task-svc | the `audit.sh`/`deny.toml` wording; any Rust-side calendar maths beyond PostgreSQL casts | everything that formats/parses time in PostgreSQL | _open_ |
| D-I1..D-I10 | integrations-svc accepted differences (see `OWNER_DECISIONS_REGISTER.md` (section below)) | 6 integrations-svc | the Rust default for each listed behaviour (D-I6 KMS KEK is a hard refusal today) | all workflows | _open_ |
| Region-bridge | migrate or retire | 9 region-bridge | the whole entry: nothing may be ported or retired until active use is verified read-only | none (Go path stays as the rollback and the reference) | _open_ |
| D-05 | Authz fail-fast window default | all services using `bliss-authz` | none (default is Go's `ProbeAfterWindow`; Python's `RearmOnReject` is selectable and is what Python-replacing services use) | | confirm default |
| D-07 | `av` as an integral float (`2.0`) | 1 auth-svc, `bliss-authz` | none (follows Python: rejected) | | confirm |
| D-08 / D-09 | chrono advisory status after the rdkafka switch; BSL-1.0 licence allow-list | supply-chain gate | the final `deny.toml`/`audit.sh` policy | | re-run gate on a dev host |
| D-03 / D-04 | Production KEK backend; `provision-audit-roles.sql` | deployment config | KMS KEK provider (D-I6) | | open (config question) |
| JWT `aud` | Whether `aud` is validated | `bliss-auth`, every verifier | final claim validation | | open: needs the legacy verifier check |

---

## Decision records

### D-01 billing tenant isolation
* **Legacy:** ten migrations, zero RLS policies, no `app.org_id` setting; org predicates on entry queries and ~30 by-id statements run after an org check; `/internal/v1/billing/*` authenticated by one per-callee `X-Internal-Token` with `org_id` from the URL; no limiter.
* **Options:** A keeps the Python model (fastest, weakest barrier); B adds `FORCE ROW LEVEL SECURITY` on the nine `org_id` tables with a fail-closed transaction-local context, org predicates retained, `org_id` added to `credit_purchase_attempts`, outbox classified, a narrowly scoped system path for the webhook/renewal/outbox jobs (the Python service cannot run against it, so enable only at Rust cutover); C records the risk signed.
* **Recommendation:** **B** (RLS plus mandatory application predicates), `bliss-db`'s fail-closed defaults, no superuser/`BYPASSRLS` role, and keep the internal token contract only if the owner accepts the trust boundary, otherwise move to a signed audience-scoped contract before cutover. Do not add a billing limiter without an explicit number and store.
* **Code that changes after the answer:** the repository layer's scope per operation (tenant vs system), one policy migration, role provisioning.

### D-02 email / notification (two decisions)
* **Email:** `email_consumed(event_id, recipient_id)` and `mail_transport(mail_id)` have no org attribution. **Recommend:** classify as worker-only operational state, keep global dedup, restrict grants, add retention; an RLS barrier needs a redesigned schema with trusted attribution for new rows and a bounded policy for legacy rows (no invented backfill).
* **Notification:** recipients see notifications from every org after an org switch (a test asserts it). **Recommend:** preserve recipient-owned cross-org access; if RLS is wanted, key it on the verified user identity with explicit system operations for the outbox publisher, purge and invalid-token cleanup; decide separately whether a global device token may move to another authenticated user.

### BW2-03 messaging authentication and cryptography
* **Evidence:** the verifier path is per-IP limiter, `Bearer`, JWKS/issuer/expiry/claims, then the Redis authz guard; the intermittent 401 is not shown to be crypto; the desktop single-flights refresh.
* **Recommendation:** port the verifier and the ciphertext envelope/AAD/key-version/DEK-rotation behaviour unchanged through `bliss-auth` and `bliss-crypto`; correlate captured 401s (client `authDiag`, messaging `authdiag`, auth-svc refresh outcomes, request id) before any change; never weaken refresh reuse detection or extend token validity without the security owner.

### D-06 rate-limit compatibility
* **Options:** A accept doubled effective limits during a mixed rollout (no shared buckets); B reproduce slowapi key text and algorithm exactly (needs a disposable Redis with the legacy image to read its keys, then a test pinning them: do not guess); C per-route budgets with A elsewhere.
* **Recommendation:** **C for the three task-svc per-route budgets (export 15/min, hide/unhide 60/min), A elsewhere**; fail-open on Redis outage as legacy unless export must fail closed; per verified user else hop-skipped IP with `TRUSTED_PROXY_HOPS=1`.

### D-T1 time zones and recurrence
* **Options:** A `jiff` (bundled tz database, configurable disambiguation), B `chrono-tz` (couples to D-C1), C PostgreSQL `AT TIME ZONE` (resolves an ambiguous local time to the SECOND occurrence, Python resolves to the first: needs a correction layer).
* **Recommendation:** **A**, with a differential suite against real `zoneinfo` for every IANA zone across all transitions (spring-forward gap resolves forward, fall-back ambiguity resolves to the first occurrence = Python `fold=0`). A new crate cannot be added by hand-editing `Cargo.lock`; it needs the dev host.

### D-C1 chrono
* **Recommendation:** **A now** (accept; the advisory is informational and no untrusted input reaches chrono's parsing; the stale gate is the real defect), **B together with D-T1 A** (moving both services to `jiff` removes chrono in one change).

### Region-bridge
* **Recommendation:** do not retire and do not start a Rust port until active use is verified read-only (regions, peer/gateway configuration, bridge task counts, consumer-group offsets, `routing.events.v1` throughput). Active mesh and traffic required: migrate (needs a Rust NATS JetStream client: not in the lock; real two-region Kafka+NATS validation). No bridge/peers/traffic and no planned use: retire through an approved change removing the profile/overlay, NATS gateway exposure, credentials/ACLs, monitoring and topic ownership. Incomplete evidence: keep Go and keep the gate open. Never widen the bridge beyond routing-directory data.

### D-I1..D-I10
See `OWNER_DECISIONS_REGISTER.md` (section below) (legacy vs Rust behaviour, consequences of accepting versus reproducing legacy, recommendation per item).

---

## Additional owner questions raised by the implementation phase (2026-11-23; none decided)

| ID | Question | Affects | What continues without it |
|---|---|---|---|
| Q-PART | Confirm the Kafka partitioner per producer (murmur2 for Python-replacing services, FNV for Go-replacing) and approve a real-broker check; confirm idempotent-producer ACL (`IDEMPOTENT_WRITE`) | all Rust producers | everything (the source reproduces each legacy producer's mapping) |
| Q-DBPOOL | May services keep service-local `sqlx::PgPool`s for the audit archive and the read-only telemetrydb/billingdb admin engines, or should `bliss-db` provide an unscoped/read-only multi-database pool? | auth-svc | all other routes |
| Q-RLS-WIDEN | Allow `bliss-db::Tx` a mid-transaction scope widening (Go's `app.bypass_rls` inside one transaction), or accept the two-transaction deviation? | messaging-svc (rosters, end call, clear lobby, series), auth-svc (create-org, invite accept) | working second-transaction implementation |
| Q-LETTRE | Approve the `lettre` crate (and its transitive set) for SMTP; the lock must be regenerated on a dev host | email-worker | **ANSWERED 2026-11-25 (owner instruction): approved.** `lettre` 0.11.24 + 5 packages added, `smtp-lettre` is a default feature and passed by the Dockerfile; compiled, clippy-clean, loopback-tested. Real TLS handshakes still unexercised. Credentials force STARTTLS (security deviation SEC-2) |
| Q-CAPTCHA | Approve a raster/font crate (or an alternative renderer) for `GET /auth/captcha`; and `deunicode` for slugs | auth-svc | **PARTLY ANSWERED 2026-11-25 (owner instruction to restore the route): `ab_glyph` 0.2 (+3 packages) approved and used; route + renderer ported, unit-tested.** `deunicode` for slugs is STILL OPEN (ASCII-only slugs). Rendering legibility needs a human/OCR review; Redis-backed store unexercised |
| Q-OTEL | Approve the OpenTelemetry crate set workspace-wide (D-I8 equivalent) | all services | `traceparent` only with `OTEL_EXPORTER_OTLP_ENDPOINT` |
| Q-S3 | Approve S3 and LiveKit-egress clients (recordings, S3 media) | messaging-svc | filesystem media, calls without recording |
| Q-TELEM | Telemetry desktop sampler / extension ingest-token / OTLP-logs modules do not exist in the legacy tree; is the production image built from another source? | telemetry-svc | all 12 existing routes |
| Q-STICKY-AUTH | Which legacy sticky-svc `auth.py` must Rust match for invalid UUID claims (working copy lacks the validation the production checkout's uncommitted change adds)? | sticky-svc | Rust answers 401 `missing claims` |
| Q-BILLING-ROLE | Billing staging connects as the bootstrap superuser; `bliss-db` refuses privileged roles outside development: use a non-superuser staging role or a named override? Same check for email-worker, notification-svc, messaging-svc production roles | billing, email, notification, messaging | everything in development |
| Q-LEGACY-FLAWS | Keep or fix the legacy flaws preserved as-is: email DLQ deny-list leaks invitee email; non-UUID email `eventId` wedges a partition; swallowed email DLQ failure advances the offset; telemetry org purge omits `meeting_stints`, `activity_devices`, `activity_ingest_counters`; auth `list_users` decrypt misuse | email-worker, telemetry-svc, auth-svc | **PARTLY ANSWERED 2026-11-25:** the email DLQ leak is FIXED by owner instruction (security deviation SEC-1: no addresses in new DLQ records, `schema: 2`, legacy records unchanged). The other four flaws (non-UUID `eventId` wedge, swallowed DLQ failure, telemetry purge omissions, auth `list_users` decrypt) remain reproduced as legacy |
| Q-BACKFILL | Retire the one-shot `backfill-threads` tool (the Go tool predates column encryption)? | messaging-svc | encryption-aware port exists |
| Q-GRAPHGW | Provide the signed approval for retaining graph-gw as Node/TS (none located) | graph-gw | retained as-is |
| Q-OPENAPI | Are `/docs`, `/redoc`, `/openapi.json` required outside production for services other than sticky-svc? | integrations, telemetry, others | 404 today |


---

## Merged record: Owner decisions the migration needs

> **Former file:** `docs/migration/rust/owner-decisions.md` (last modified 2026-11-20, SHA-256 `bbe1710ec82a1db0…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Last updated 2026-11-19. These are decisions only a human owner can make (security posture, commercial behaviour, data model). Nothing below was decided by the migration work, and no production security contract was introduced in code to paper over a missing answer. Evidence-backed recommendations are now available in [D-01](#merged-record-d-01--billing-tenant-isolation-and-database-roles), [D-02](#merged-record-d-02--email-and-notification-data-isolation), [BW2-03](#merged-record-bw2-03--messaging-401-investigation-and-crypto-compatibility), and [region-bridge disposition](SERVICE_MIGRATIONS.md#region-bridge); these do not close any decision without owner approval.

Source analyses (facts with `file:line` cites, no recommendations): the D-01/D-02 security-model fact sheet (retired in the 2026-12-04 consolidation; recoverable from git history at `docs/migration/rust/analysis/MASTER_MIGRATION_AUDIT.md`) and the condensed [Redis usage inventory](MIGRATION_STATUS.md#redis-usage-inventory-spec-input-for-bliss-redis-source-level-2026-11-17-legacy-code). I spot-checked the load-bearing claims of the first against the repository (zero RLS policies in all three services' migrations; the quoted "no RLS in phase 1" statements; no limiter in billing-svc; the notification cross-org test exists; the staging stack uses the Postgres bootstrap user).

### D-01 (billing-svc) and D-02 (email-worker, notification-svc): tenant isolation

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

### Other decisions surfaced by the port (smaller, but real)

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

### integrations-svc: accepted differences and open questions (2026-11-20)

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

| D-T1 | **Time-zone/DST library for task-svc** (`resolve_deadline`, recurrence, schedule creation) | not decided; a new dependency needs approval | task-svc schedules; see [packet](#merged-record-d-t1--time-zone--dst-library-for-task-svc-deadline-and-recurrence-rules) |
| D-C1 | **`chrono` against the supply-chain gate** | `audit.sh` expects only `rskafka` as a dependent; actual dependents are telemetry-svc and integrations-svc | none until decided; see [packet](#merged-record-d-c1--chrono-in-the-workspace-supply-chain-policy-versus-actual-use) |


---

## Merged record: BW2-03 — Messaging 401 investigation and crypto compatibility

> **Former file:** `docs/migration/rust/decisions/BW2-03-messaging-auth-and-crypto.md` (last modified 2026-11-20, SHA-256 `4b62af687de24dcd…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

**Status:** evidence assembled; 401 root cause is not established; no ciphertext change recommended
**Scope:** `messaging-svc` and the desktop token-refresh path. No auth, crypto, or production behavior changed.

### Exact unresolved question

Can the intermittent messaging `401` be reproduced and attributed to a missing
Bearer header, an invalid/expired JWT or JWKS/issuer failure, an authorization
version/guard rejection, or an upstream refresh-token race? The reported issue is
not yet shown to be a cryptographic failure. Separately, has the Go messaging crypto
implementation been dynamically verified against `bliss-crypto` in both directions?

### Verified implementation evidence

- `/api/v1` messaging routes run the per-IP limiter and then
  `jwtauth.Verifier.Middleware` before handlers
  ([api.go](../../../services/messaging-svc/internal/api/api.go)).
- The verifier requires a `Bearer ` header, validates signature/JWKS, issuer,
  expiration and required claims, then runs the Redis-backed authz-version guard.
  Its diagnostic distinguishes missing Bearer, parse failure, guard rejection, and
  successful authentication without logging the token
  ([jwtauth.go](../../../services/shared/jwtauth/jwtauth.go)).
- `api_helpers.go` separately logs a temporary diagnostic for `403` authorization
  refusals ([api_helpers.go](../../../services/messaging-svc/internal/api/api_helpers.go)).
  It explicitly says that path is downstream of successful JWT authentication; it
  is not evidence that the intermittent `401` was rooted in authorization or crypto.
- In the desktop, the utility process requests a token over IPC. The renderer
  routes the request through shared `refreshSession` single-flight logic and
  forwards the result ([main.tsx](../../../apps/desktop/src/renderer/main.tsx),
  [token-bridge.ts](../../../apps/desktop/src/main/token-bridge.ts), and
  [ws-process.ts](../../../apps/desktop/src/main/ws-process.ts)). This is a
  mitigation against concurrent token rotation, not proof that this was the
  BW2-03 cause or that every client path uses the same coordinator.
- `session-token.ts` documents a separate packaged-`file://` SameSite=Lax cookie
  persistence failure and its mirror-from-response-header fix. That historical
  failure can present a spent refresh token and trigger family revocation, but the
  repository does not establish that it caused the messaging 401.
- Messaging crypto is AES-256-GCM with organization-ID AAD and a versioned
  ciphertext envelope, using per-org DEKs and Vault Transit in production.
  `bliss-crypto` documents the same legacy format
  ([crypto.go](../../../services/messaging-svc/internal/crypto/crypto.go),
  [bliss-crypto](../../../rust-services/README.md#bliss-crypto--at-rest-column-encryption-byte-compatible-with-python-and-go)).
- The current migration status records dynamic Rust↔real-Python `Cryptor`
  compatibility with zero mismatches. It does **not** establish that the Go
  messaging interop test has run; that test source was marked unexecuted when
  written ([crypto_interop_vectors_test.go](../../../services/messaging-svc/internal/crypto/crypto_interop_vectors_test.go)).
- JWT middleware rejects before messaging handlers execute. The repository
  evidence therefore provides no causal path from ciphertext serialization or
  AES-GCM decryption to this middleware's 401 response.

### Root-cause conclusion and recommended remediation

**Root cause remains unproven.** The desktop contains mitigations for two plausible
refresh-token failure modes, but source inspection cannot establish which deployed
request failed or whether the mitigations resolved it. Do not relabel the issue as
a crypto bug, and do not change token rotation or ciphertext behavior based on a
hypothesis.

1. Correlate client `[authDiag:response]`, messaging `authdiag`, auth-svc refresh
   outcomes, and request IDs for a captured 401. Classify it as missing Bearer,
   JWT/JWKS/issuer/expiry parse failure, or authz guard rejection. Never log tokens;
   if refresh-family correlation is needed, use a non-reversible, short-lived
   fingerprint that security approves.
2. Reproduce concurrent expiry/refresh from the renderer, utility-process WebSocket,
   and API request with a deterministic test barrier. Verify that only one rotating
   refresh token is consumed, the new access token reaches both clients, and an
   unavailable renderer settles the utility request without hanging.
3. If missing Bearer is observed, inspect each request construction/retry path and
   token update ordering. If refresh reuse is observed, fix/coalesce at the
   authenticated refresh coordinator; do not weaken reuse detection or extend
   token validity without security-owner approval.
4. Keep the existing ciphertext envelope, AAD, key-version, DEK rotation, and
   historical decryption behavior unchanged. Reuse `bliss-crypto`; do not rewrite
   encrypted data or introduce a new envelope.

#### Crypto interoperability proof still required

- Run the existing Go fixed-vector/interoperability tests in the legacy Go
  environment and record the result.
- Add a three-way dynamic corpus: Go writes/Rust reads, Rust writes/Go reads, and
  Python verifies both. Cover envelope bytes, key versions, UTF-8 org IDs, wrong-org
  AAD, tampering, wrapped DEKs, blind indexes, and legacy rows.
- Against disposable PostgreSQL and a test Vault-compatible endpoint, verify
  `org_keys` lookup, first-key creation/rotation transaction behavior, concurrent
  first-key creation, rollback, cache invalidation, and old-key decryption.
- Differentially verify messaging API/storage behavior with existing ciphertexts;
  no production data should be migrated for the test.

### Alternatives, security implications, and owner approval

| Alternative | Consequence |
|---|---|
| Treat 401 as a JWT/client-path investigation; keep crypto format (**recommended**) | Preserves current auth and stored ciphertext while producing an attributable failure. |
| Change refresh rotation or grace semantics before reproduction | Could weaken replay/reuse detection and broaden session theft impact. Requires explicit auth/security approval and adversarial tests. |
| Change ciphertext/envelope or re-encrypt stored data | Risks unreadable historical messages and mixed-version incompatibility. No evidence currently justifies this. |
| Port messaging with `bliss-crypto` after Go/Rust proof | Reuses the established format; the direct Go proof remains an implementation acceptance gate. |

**Owner approval required:** accept the root-cause evidence and any change to
refresh/reuse behavior; confirm the fixed ciphertext format remains the contract.
Do not silently treat existing desktop mitigations as proof of closure.

**Service unblocked by the auth decision:** messaging-svc authentication work only
after a reproducible failure is classified or the owner explicitly accepts the
remaining risk. Crypto porting can proceed against the existing format once the
Go/Rust differential tests are available; it does not require a format decision.

### Rust implementation implications (messaging-svc is NOT_STARTED)

- The crypto envelope is fixed: Rust reuses `bliss-crypto` (Rust-versus-real-Python `Cryptor` interop is already evidenced with 0
  mismatches). What is **not** evidenced is Go-versus-Rust; messaging-svc is Go, so a Rust port cannot be accepted until the three-way
  corpus above exists. That test work does not depend on any owner answer.
- Authentication: `bliss-auth` already reproduces the shared JWT verifier behaviour; the open item is classifying the intermittent
  401, which is a deployed-environment investigation, not a code change, and must not alter refresh-token rotation or reuse detection.

### Decision form (owner to complete)

| # | Decision | Options | Recommended | Owner answer |
|---|---|---|---|---|
| 1 | Treat the 401 as a JWT/client-path investigation (no crypto change) | accept / reject | **accept** | |
| 2 | Any change to refresh rotation, grace or reuse detection before a reproduction | forbid / allow with security approval and adversarial tests | **forbid until reproduced** | |
| 3 | Ciphertext envelope, AAD and key-version format remains the contract | confirm / change | **confirm** | |
| 4 | Accept the residual risk of porting messaging authentication before a captured 401 is classified | accept / hold auth port until classified | hold the auth part, proceed with crypto/storage | |
| 5 | Approve capture of a request-ID-correlated 401 across desktop, messaging and auth-svc logs | yes / no | **yes** (no tokens logged) | |

Unblocked by answers 1 to 3: crypto and storage porting against the fixed format. Answer 4 gates messaging authentication only.


---

## Merged record: D-01 — Billing tenant isolation and database roles

> **Former file:** `docs/migration/rust/decisions/D-01-billing-tenant-isolation.md` (last modified 2026-11-20, SHA-256 `d3c2b85cfc7d0ba1…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

**Status:** recommendation prepared; owner decision remains open
**Scope:** `billing-svc` only. No production policy, role, database, or traffic was changed.

### Exact unresolved question

Was the lack of database-enforced tenant isolation in billing intentional, and which
model is approved for the Rust service: application predicates only, PostgreSQL RLS,
or a documented risk acceptance? If RLS is selected, which tables and cross-tenant
jobs may use a system scope, and what rate-limit and rollback behavior is required?
The complete owner questions remain in [owner-decisions.md](#merged-record-owner-decisions-the-migration-needs).

### Repository evidence

- Billing's ten migrations define no RLS policies and the service does not establish
  an `app.org_id` transaction setting. The initial schema declares `org_id` as plain
  UUID columns, not cross-database foreign keys
  ([0001_billing_schema.sql](../../../services/billing-svc/migrations/0001_billing_schema.sql)).
- Nine business tables are directly organization-keyed:
  `billing_accounts`, `credit_ledger`, `credit_purchases`,
  `org_billing_state`, `org_membership_billing`, `billing_renewal_runs`,
  `membership_renewal_runs`, `org_low_balance_alert_state`, and
  `support_donations`.
- `credit_purchase_attempts` has no `org_id`; it resolves through
  `purchase_id -> credit_purchases.id`. `outbox` has no `org_id`. Global/system
  tables include `credit_packages`, `billing_pricing`, `platform_operators`,
  `fx_rate_cache`, and migration bookkeeping.
- The existing data-access path includes org-scoped requests, follow-up lookups by
  row ID, payment-provider webhook resolution, renewal/reconciliation scans, and
  outbox publication. Those system paths cannot be treated as ordinary tenant
  requests. The verified source analysis is
  the D-01/D-02 security-model fact sheet (retired in the 2026-12-04 consolidation; recoverable from git history at `docs/migration/rust/analysis/MASTER_MIGRATION_AUDIT.md`).
- `/internal/v1/billing/*` is not end-user JWT-authenticated. Its handlers accept a
  service-specific `X-Internal-Token` from auth-svc and take `org_id` from the URL
  ([internal.py](../../../services/billing-svc/app/routes/internal.py)). This is
  an explicit privileged service boundary; the URL parameter is not itself proof
  that the caller may act for that organization.
- The billing database role owns its schema. RLS without `FORCE ROW LEVEL SECURITY`
  would therefore not constrain that role. The current staging Compose harness uses
  the PostgreSQL bootstrap account and cannot prove runtime-role RLS behavior.
- No billing rate limiter is present in the service. An upstream limiter is not
  established by repository evidence.

### Recommended architecture

Recommend **RLS plus mandatory application-level organization predicates** (owner
option B), with a separate non-login system-scope path:

1. Enable and `FORCE ROW LEVEL SECURITY` on the nine organization-keyed tables.
   Policies should compare `org_id` with a transaction-local, fail-closed tenant
   context. Set that context from verified claims inside each transaction; never
   accept an organization setting supplied only by a request header or URL.
2. Keep explicit `org_id = $n` predicates on every tenant read, update, and delete,
   including follow-up-by-ID queries. RLS is a second barrier, not a replacement
   for auditable application scoping.
3. Add `org_id` to `credit_purchase_attempts`, backfill it only through its parent
   purchase, and enforce consistency with a composite foreign key or equivalent
   database constraint. Do not infer the organization from the gateway order ID.
4. Classify `outbox` rows before adding tenant policies. Tenant events should carry
   and validate an `org_id`; known global events should remain explicitly global.
   A narrowly privileged publisher should claim/publish rows without granting the
   normal API role cross-tenant table access. Do not assume every existing payload
   is tenant-owned until each event type is checked.
5. Keep pricing/catalog tables without tenant RLS, but grant only the required
   read/write operations. Restrict platform-operator writes to the existing
   platform-operator authorization path. Keep FX cache and migration metadata
   system-only.
6. Use a non-superuser runtime role that is neither table owner nor `BYPASSRLS`.
   Use a separate migration owner. Do not implement a caller-settable
   `app.bypass_rls` escape hatch. Prefer one transaction per business operation;
   apply tenant context with transaction-local scope before any tenant query.
7. For webhook resolution and scheduled scans, first authenticate/validate the
   external event or select a bounded candidate, then enter a per-organization
   transaction for tenant writes. Use a narrowly granted database function or
   separate system worker for cross-org candidate discovery and outbox publication;
   do not give the HTTP runtime role a general cross-tenant bypass.
8. Add rate limiting before cutover. The owner must select route classes, keys
   (IP/user/org), budgets, storage, and Redis-outage behavior; the recommendation
   is to require a limit for purchase/donation creation and other costly public
   operations, but not to invent numeric limits or fail-open/fail-closed behavior.

#### Internal auth-svc route decision

The current internal token authenticates the calling service, not an end user or
individual organization. The owner must decide whether that trust boundary is
accepted:

| Option | Consequence | Security implication |
|---|---|---|
| Keep the dedicated service token and org-in-path contract (**recommended only with explicit acceptance**) | Preserves current auth-svc integration and idempotent membership updates. | Any holder of the token can request actions for any path org; require authenticated service identity, network restriction, strict route allowlist, UUID validation, and audit by caller/org/operation. Do not treat URL org as independent authorization. |
| Replace/augment it with a signed, audience-scoped assertion carrying org and operation | Stronger caller/tenant binding; requires a coordinated auth-svc contract change. | Enforce `aud=billing-svc`, expiry, issuer, and allowed operation; reject URL/claim mismatches. Key rotation and claim compatibility become deployment dependencies. |
| Keep the token but execute through a narrowly scoped database operation | Limits the DB role's reachable writes while preserving the HTTP contract. | The database operation must validate allowed state transitions; do not make the general API role a cross-tenant system role. |

Recommendation: do not silently change the legacy contract during migration. Preserve
it only if the owner accepts the service-token trust boundary and tests that the
token cannot be used by unrelated services; otherwise coordinate a signed,
audience-scoped contract before cutover. The Rust database role must not acquire a
general RLS bypass just to support these routes.

#### Alternatives and consequences

| Option | Consequence | Security implication |
|---|---|---|
| A — application predicates only | Lowest schema/role change; all queries and jobs must be exhaustively audited. | One missed predicate exposes cross-org rows; no database backstop. |
| B — RLS plus app predicates (**recommended**) | Requires transaction context, role separation, schema changes, and a coordinated cutover. | Strongest defense in depth if the app role cannot bypass RLS; unsafe if the runtime owns tables or uses a privileged role. |
| C — explicit risk acceptance | No RLS migration; document residual exposure and compensating controls. | Deliberately accepts application-query mistakes as a tenant-isolation risk; requires named owner and expiry/review. |

### Migration, rollback, and owner approval

RLS cannot be enabled on production tables while the legacy Python process uses a
role that does not set tenant context: its requests/jobs could fail or tempt a
`BYPASSRLS` grant that defeats the control. First prove role behavior in a throwaway
database with production-equivalent grants, exercise the Rust path, and stage the
cutover/rollback sequence. Keep the Go implementation and its original access path
unchanged until an approved cutover. Do not treat a privileged legacy role as an
acceptable permanent rollback strategy.

**Owner approval required:** answers to D-01 questions 1–7 and the billing portion
of question 12, including the treatment of donations, global outbox events, the
auth-svc internal-token trust boundary, rate-limit policy, and any statutory
retention exception.
This document recommends a design; it does not select a business or security
decision on the owner's behalf.

### Required acceptance tests after approval

- Run every billing migration against a disposable PostgreSQL instance; assert the
  expected policies, `FORCE ROW LEVEL SECURITY`, grants, and non-owner /
  non-superuser / non-`BYPASSRLS` runtime role.
- Prove two-tenant read/write isolation, wrong-org row-ID access denial, missing
  context denial, and pool reuse/context reset.
- Exercise purchase-attempt parent/org consistency, webhook order resolution,
  renewal and reconciliation scans, low-balance jobs, donation workflows, and
  outbox publication under their approved scopes.
- Verify rollback in a disposable environment without granting the normal runtime
  role `BYPASSRLS`; test the legacy rollback path only under the explicitly approved
  temporary role/configuration.
- Differentially test API, payment, ledger, idempotency, retry, and event behavior
  against the Go/Python legacy contracts; test the approved limiter budgets and
  outage behavior.

**Service unblocked by approval:** billing-svc data-access and deployment design.
**Not unblocked by this decision:** other services or production cutover.

### Rust implementation implications (billing-svc is NOT_STARTED)

- Nothing is written, deliberately: the data-access layer differs by option. Under **B** the service uses `bliss-db` tenant scopes
  (transaction-local `app.org_id`, fail-closed) and system scopes for webhook/renewal/outbox work, and the startup check
  `require_forced_rls` for the nine tables; under **A** it would use the same API with no policies behind it; under **C** the same
  code plus the documented acceptance.
- Billing migrations are shared with the running Go/Python service through the migration ledger. A new RLS migration applied for Rust
  would also apply to the legacy process, which sets no tenant context, so it must not be applied to any shared database before cutover.
- No rate limiter exists in legacy billing; the Rust service must not invent one (see [D-06](#merged-record-d-06--rate-limit-budgets-and-bucket-compatibility-task-svc-first)).

### Decision form (owner to complete)

| # | Decision | Options | Recommended | Owner answer |
|---|---|---|---|---|
| 1 | Tenant-isolation model for billing | A application predicates only / B RLS + predicates / C documented risk acceptance (named owner, expiry) | **B** | |
| 2 | Auth-svc internal token trust boundary (`X-Internal-Token`, org in URL) | keep service token with allow-list and audit / signed audience-scoped assertion / token plus narrow DB operation | keep token **only with explicit acceptance**, else signed assertion | |
| 3 | Treatment of `support_donations` and global outbox events | tenant-owned / explicitly global | classify each event type before any policy | |
| 4 | Rate limiting on purchase/donation/costly routes | route classes, keys, budgets, storage, Redis-outage behaviour | require a limit; owner supplies numbers and outage behaviour | |
| 5 | Retention exception for ledger/purchase data | statutory period, deletion on org delete | owner / legal to state | |
| 6 | Runtime DB role | non-owner, non-superuser, non-BYPASSRLS with separate migration owner | **yes** | |
| 7 | Rollback posture | disposable-environment proof first; no permanent privileged legacy role | **yes** | |

Unblocked by an answer: billing-svc data-access design only. Not unblocked: any deployment or traffic change.


---

## Merged record: D-02 — Email and notification data isolation

> **Former file:** `docs/migration/rust/decisions/D-02-email-notification-tenant-isolation.md` (last modified 2026-11-20, SHA-256 `ceb7c86a76101105…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

**Status:** separate recommendations prepared; both owner decisions remain open
**Scope:** `email-worker` and `notification-svc`. No production schema or policy changed.

### Exact unresolved questions

1. **Email:** Are `email_consumed` and `mail_transport` global operational
   coordination records or must they be tenant-scoped? If tenant-scoped, is a schema
   change approved despite the lack of reliable organization attribution for
   historical rows? Which access and retention rules apply?
2. **Notifications:** Must a user continue to access their recipient-owned
   notifications after switching organizations? Should `device_tokens` remain
   globally keyed by token with cross-user reassignment on registration?
3. **Both:** What organization-deletion and retention behavior is required?

The full question numbers are in
[owner-decisions.md](#merged-record-owner-decisions-the-migration-needs).
Recommend recording email and notification as **two separate decisions**: their
ownership models and consequences differ.

### Evidence and table-by-table recommendations

#### email-worker

The five email-worker migrations define no RLS policy. The worker's key tables do
not carry an organization identifier:

| Table | Current evidence | RLS recommendation | Required application/system scope |
|---|---|---|---|
| `email_consumed` | Primary/dedup key is `(event_id, recipient_id)`; `recipient_id` is overloaded across user, invitation, and event identifiers. Claim and reaper queries operate globally by those keys/state. | **Not appropriate as-is.** There is no reliable row organization to predicate on or backfill. | Grant only to the worker. Preserve global dedup semantics. Validate the event's organization against the identity returned by auth-svc before sending. Where claim ordering requires claiming first, keep the claim explicitly global and test release/retry behavior; do not assign it an org from the overloaded ID. Reaper and retention remain explicit system operations. |
| `mail_transport` | Keyed by `mail_id`; `covered_envelopes` can contain recipient email addresses. Reads/writes are by mail ID and first-decision-wins. No org column or proven organization lookup exists for old rows. | **Not appropriate as-is.** Adding RLS without trustworthy attribution would invent ownership and could break redelivery. | Restrict to the worker and minimize retention/access to email-address data. For new rows, an approved redesign may add validated `org_id` from the outbound event; historical rows must stay in a documented system scope or be expired, not guessed from email addresses. |

The source confirms the concrete claim and send order in
[relay_consumer.py](../../../services/email-worker/app/relay_consumer.py):
the relay claims the `(event_id, recipient_id)` pair before `_send_for_event`
checks `event.orgId == recipient.orgId`; that current claim is a global dedup
record, not an org-attributed row. Send-time checks also reject unverified,
invalid, or inactive recipients. `mail_transport` queries are by `mail_id`.
Historical rows in neither table can be safely assigned an org from their current
schema. Do not add a synthetic org based on a UUID, recipient address, or guessed
event relationship.

Concrete current query shapes are:

```sql
INSERT INTO email_consumed (event_id, recipient_id, state, owner)
VALUES ($1, $2, 'pending', 'relay')
ON CONFLICT (event_id, recipient_id) DO NOTHING;

SELECT event_id, recipient_id FROM email_consumed
WHERE state = 'pending' AND owner = 'relay' AND consumed_at < $1;

SELECT transport, covered_envelopes FROM mail_transport WHERE mail_id = $1;

INSERT INTO mail_transport (mail_id, transport, covered_envelopes)
VALUES ($1, $2, $3) ON CONFLICT (mail_id) DO NOTHING;
```

These are global coordination-key queries, not organization-filtered queries.
The first two use the `email_consumed` primary key and relay owner/state; the
last two use `mail_transport.mail_id`. Neither key proves organization ownership.

**Email recommendation:** classify these two tables as worker-only operational
state, not tenant-owned records, for the current schema. Retain the send-time
identity/organization checks, restrict database grants, add explicit retention,
and validate events before creating state where doing so preserves retry semantics.
If the owner requires an RLS barrier, choose a redesigned schema with trusted
organization attribution for new records and a separate, bounded policy for legacy
rows; do not pretend a simple `org_id` backfill is possible.

#### notification-svc

Seven notification migrations define no RLS policy. The existing behavior is
recipient-keyed, not strictly organization-keyed:

| Table | Current evidence | RLS recommendation | Required application/system scope |
|---|---|---|---|
| `notifications` | Has both `org_id` and `recipient_id`; API reads/marks by recipient. A database test explicitly verifies that the recipient can mark a notification read after switching organizations. | If RLS is approved, key the user-facing policy to verified `recipient_id`/user identity, **not** active `org_id`. An org-only policy breaks tested behavior. | Keep recipient predicates on user operations. Keep `org_id` for organization filters, purge, and audit. |
| `device_tokens` | Has org/user/device fields, but `token` is globally unique. `Register` upserts on token conflict and rewrites `org_id` and `user_id`; invalid-token deletion is by token; org purge is by org. | A user-keyed policy can protect normal reads/writes. It cannot safely express the current global token-conflict reassignment or service-wide invalid-token cleanup without a separate system operation. | Keep writes bound to verified user/org claims. Owner must decide whether cross-user reassignment remains; if retained, encapsulate it in a narrowly authorized operation. Keep FCM invalid-token cleanup and org purge system-scoped. |
| `outbox` | Migration `003_outbox_org_purge.sql` adds/backfills `org_id` from event payloads so org purge can remove unpublished events. | Tenant RLS on rows with validated `org_id` is appropriate for any tenant-facing access; not for the publisher. | Publisher and org-deletion purge use a narrow system worker/function. Validate payload-to-column org consistency. |
| `consumed_events` | Global event idempotency key; no org column. | No tenant RLS without a separately designed ownership model. | Consumer-only system scope. |

Evidence includes
[read_notification_db_test.go](../../../services/notification-svc/internal/httpapi/read_notification_db_test.go),
[store.go](../../../services/notification-svc/internal/push/store.go), and
[003_outbox_org_purge.sql](../../../services/notification-svc/internal/db/migrations/003_outbox_org_purge.sql).

**Notification recommendation:** preserve recipient-owned cross-org access unless
the product owner explicitly approves a behavior change. If adding RLS, use a
verified user identity policy and explicit system operations for outbox publishing,
purge, and FCM invalid-token cleanup. Separately decide whether globally keyed
device tokens may transfer to a different authenticated user.

### Alternatives and security implications

| Alternative | Consequence |
|---|---|
| Keep worker operational tables global, narrowly granted (**recommended for current email schema**) | Avoids false ownership/backfill; application checks and worker isolation remain critical. Email addresses in `mail_transport` need strict access and retention. |
| Add tenant columns and RLS after trusted attribution | Stronger database defense for future rows; requires schema/worker redesign and a policy for historical rows that cannot be attributed. |
| Accept current application-only isolation without hardening | Least migration effort, but keeps broad query/role mistakes as the only barrier. Not recommended without a named, time-bounded owner acceptance. |
| Make notifications org-keyed | Changes established cross-org recipient behavior; can hide existing notifications after an org switch. Requires product approval and a deliberate data migration. |

### Migration impact, approval, and required tests

**Owner approval required:** D-02 questions 8–12. Record separate answers for
email and notification; specifically decide whether recipient-visible notifications
survive org switching, whether device-token reassignment remains, and how email
historical rows and org deletion are handled. No ownership may be inferred for
legacy rows from fields that do not encode it.

After approval, test:

- Real PostgreSQL roles/RLS with missing, wrong, and valid user/org contexts.
- Email duplicate claims, rebalance/reaper races, validation-before-claim behavior,
  retry/DLQ transitions, outbound transport decisions, and suppression of cross-org,
  inactive, or unverified recipients.
- Notification cross-org recipient behavior, forged recipient IDs, device-token
  reassignment policy, invalid FCM token cleanup, outbox publishing, and org purge.
- Retention and deletion with old/unattributable email rows; prove no false org
  backfill.
- Differential behavior against legacy Go/Python paths, plus Kafka and FCM
  integration where applicable.

**Services unblocked by approval:** email-worker data-access model and
notification-svc data-access model independently. Neither approval implies
deployment readiness.

### Rust implementation implications (email-worker and notification-svc are NOT_STARTED)

- **email-worker:** the claim (`email_consumed`) happens before the org check and uses a global key; a Rust port must preserve claim,
  reaper, release and retry semantics and so needs `bliss-db` system scope for those tables. Adding tenant scope would change
  behaviour and cannot be backfilled for historical rows.
- **notification-svc:** user-facing reads are recipient-keyed and must keep working after an organization switch. A recipient-keyed
  policy needs a user-scoped context; `bliss-db` documents the `app.user_id` GUC convention, but whether its `Tenant` API binds it must
  be verified before a policy depends on it. Device-token reassignment and invalid-token cleanup must stay explicit system operations.
- The Kafka consumers use `consumed_events`-style global idempotency keys that no tenant policy can express (see tables above).

### Decision form (owner to complete)

Record **two separate decisions**.

| # | Service | Decision | Options | Recommended | Owner answer |
|---|---|---|---|---|---|
| 1 | email-worker | Classification of `email_consumed`, `mail_transport` | worker-only operational state (global, narrow grants) / redesign with trusted org attribution for new rows | worker-only operational state | |
| 2 | email-worker | Retention for `mail_transport` (contains recipient addresses) | owner states period | a defined, short retention | |
| 3 | email-worker | Historical rows | keep in system scope or expire; never guess an org | keep or expire, no backfill | |
| 4 | notification-svc | Cross-org recipient access | preserve recipient-owned access after org switch / make notifications org-keyed | **preserve** (current, tested behaviour) | |
| 5 | notification-svc | `device_tokens` globally keyed token with cross-user reassignment | keep / forbid reassignment | owner decides; if kept, a narrow authorised operation | |
| 6 | both | Organization deletion behaviour and retention | purge scope per table | owner decides | |

Unblocked by an answer: email-worker and notification-svc data-access models, independently. Neither implies deployment readiness.


---

## Merged record: D-C1 — `chrono` in the workspace (supply-chain policy versus actual use)

> **Former file:** `docs/migration/rust/decisions/D-C1-chrono-policy.md` (last modified 2026-11-20, SHA-256 `88a8b44de20bff89…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

**Status:** investigated; needs an owner policy decision; nothing removed or added
**Scope:** `telemetry-svc`, `integrations-svc`, `deny.toml`, `tools/dev/audit.sh`, and the follow-on choice in [D-T1](#merged-record-d-t1--time-zone--dst-library-for-task-svc-deadline-and-recurrence-rules).

### Evidence (from `Cargo.lock`, `tools/dev/audit.sh`, `deny.toml`, source)

- `chrono` 0.4.45 is in the lock file. Its **direct dependents are `telemetry-svc` and `integrations-svc`**. `rskafka` is no longer in the lock
  (the Kafka client is `rdkafka` 0.38.0, per D-10).
- `deny.toml` ignores RUSTSEC-2026-0543 (chrono unmaintained, informational, no vulnerability) with the stated condition "in the build graph only
  through rskafka". `tools/dev/audit.sh` enforces it: it **fails unless chrono's only direct dependent is `rskafka`**. As the tree stands that check
  fails (dependents are `integrations-svc telemetry-svc`), so the supply-chain gate is red or silently stale, independent of any new work.
- Actual requirement:
  - telemetry-svc (`src/intervals.rs`, `src/api.rs`, its tests): `DateTime<Utc>`, `Duration`, `SecondsFormat` for interval validation against the
    server clock, ISO-8601 output and the per-minute rate-limit window.
  - integrations-svc (`src/events.rs`, `src/finish.rs`): UTC `now()` and millisecond ISO formatting for event timestamps and cookie expiry.
  - Both need only UTC instants, arithmetic and RFC 3339 formatting; neither needs a time-zone database.
- `time`, `jiff` and `chrono-tz` are **not** in the lock file, so replacing chrono is itself a new-dependency decision (it cannot be done offline).

### Options

| Option | Consequence | Risk |
|---|---|---|
| A — Keep chrono; amend policy | Update the `deny.toml` reason and the `audit.sh` expected dependents to `telemetry-svc integrations-svc`; keep the informational ignore. | Accepts an unmaintained (informational) crate in two services; no code change. |
| B — Replace with `time` (or `jiff`) in both services | Removes the advisory; one maintained crate. Also a natural home for D-T1 if `jiff` is chosen. | New dependency (licence/advisory review), code change in two services, and a differential re-run for timestamp formatting. |
| C — Hand-roll UTC formatting with `std::time` | No dependency. | Reinvents date arithmetic (the schedules parser already hand-rolls a small part); more code to verify. |

**Recommendation: A now, B together with the D-T1 decision.** The advisory is informational, no untrusted input reaches chrono's parsing, and the
real defect is the stale gate. If `jiff` is approved for time zones (D-T1 option A), moving both services to it removes chrono in the same change.

### Decisions required from the owner

1. Accept chrono for telemetry-svc and integrations-svc (A), or require its removal (B or C).
2. If A: approve amending the `audit.sh` expectation and the `deny.toml` reason text.
3. If B: approve the replacement crate (ties to D-T1) and the dependency review.

### Not done

No change to `Cargo.toml`, `Cargo.lock`, `deny.toml` or `audit.sh`; the gate has not been run (it needs `cargo`, which is not run on this host).


---

## Merged record: D-T1 — Time-zone / DST library for task-svc deadline and recurrence rules

> **Former file:** `docs/migration/rust/decisions/D-T1-timezone-library.md` (last modified 2026-11-20, SHA-256 `5b1d0a0c5654dee1…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

**Status:** needs owner approval of a new dependency; nothing implemented that depends on it
**Scope:** `task-svc`: `resolve_deadline` (legacy `deadlines.py`), the schedule worker's recurrence maths (`schedule_worker.py`),
and schedule creation inside task creation (`tasks_write.py`). Also relevant to any other service that computes local times.

### Exact legacy behaviour

- `resolve_deadline(rule, occurrence_at)`: RELATIVE MINUTES/HOURS add elapsed time; RELATIVE DAYS add calendar days on the wall clock of
  the rule's IANA zone ("a day is a day across DST"); FIXED_TIME is a time of day on the occurrence's own date in that zone.
- DST edge cases are Python `zoneinfo` `fold=0`: a time that does not exist (spring forward, 02:30) resolves FORWARD by the gap
  (03:30); a time that happens twice (clocks go back) resolves to its FIRST occurrence. The legacy code says it relies on this "on purpose and
  covered by tests".
- Rules carry an IANA name (`America/New_York` etc.), up to 64 characters, supplied by the client.

### What the Rust workspace has

- **No time-zone crate** (`chrono-tz`, `jiff`, `time-tz`) is in `Cargo.toml` or `Cargo.lock`. `chrono` 0.4.45 IS in the lock file and is a direct
  dependency of telemetry-svc (`telemetry-svc/Cargo.toml`), although `deny.toml` (D-08, RUSTSEC-2026-0543, informational) says it should only
  reach the graph through `rskafka` and that `tools/dev/audit.sh` fails if anything else depends on it; with rskafka replaced by rdkafka (D-10)
  that supply-chain note and the audit script need re-checking regardless of this decision. A new crate cannot be added by hand-editing `Cargo.lock` (it needs checksums and a download), and `deny.toml` licence
  and advisory policy must be re-run for it.
- Fixed-offset ISO-8601 parsing needs none and is already hand-written (`schedules.rs`).

### Options

| Option | Consequence | Risk |
|---|---|---|
| A — Add `jiff` (bundled tz database, `fold`-style disambiguation is configurable) | Clean DST semantics in Rust; one new dependency with its own transitive set. | Supply-chain review (D-08/D-09 gate); the disambiguation must be pinned to Python's fold=0 by a differential test over all zones and DST transitions. |
| B — Add `chrono-tz` | Widely used; `chrono` is already in the workspace (telemetry-svc), so only `chrono-tz` and its tz data are new. | Depends on the unresolved D-08 status of `chrono`; same differential requirement. |
| C — Do the arithmetic in PostgreSQL (`AT TIME ZONE`) | No new crate. | PostgreSQL resolves an ambiguous local time to the SECOND occurrence by default, unlike Python's first; a correction layer is required and the host tz database version may differ from Python's. Harder to unit test. |

**Recommendation: A**, with a differential suite that compares Rust against real `zoneinfo` for every IANA zone across a span of years
including each transition (and an explicit test of the spring-forward and fall-back cases above). C is acceptable only if the owner
refuses a new dependency, and then needs the same suite against PostgreSQL.

### Decisions required from the owner

1. Approve option A, B or C.
2. If A or B: approve the dependency and its licence/advisory entries in `deny.toml`, and the tz-database source (bundled versus system).
3. Confirm the legacy `fold=0` behaviour is the contract to preserve (gap resolves forward; ambiguity resolves to the first occurrence).

### Blocked until answered

`resolve_deadline`, the schedule worker's `next_run` computation for DAILY/WEEKLY/MONTHLY series, and creation of scheduled or recurring
tasks. Everything that does not depend on zone arithmetic (sweeper, list/cancel/reschedule, reassign, comments, reviews) is written.

### Update: telemetry-svc analytics (2026-11-20)

The telemetry reconciliation (`reconcile.rs`: hour heatmap and day windows) and analytics (`today`, day bounds) also need local-time arithmetic. They are written behind a `ZoneRules` trait with UTC and fixed-offset implementations only, and `ROLLUP_TIMEZONE` other than UTC is now rejected at startup. **If production sets a non-UTC `ROLLUP_TIMEZONE`, the Rust telemetry-svc cannot start until this decision is made.** Please state the production value (or confirm UTC) with the decision above. A time-zone crate (option A or B) would implement `ZoneRules` for both services.


---

## Merged record: D-06 — Rate-limit budgets and bucket compatibility (task-svc first)

> **Former file:** `docs/migration/rust/decisions/D-06-task-svc-rate-limits.md` (last modified 2026-11-20, SHA-256 `8fd1f15190a48fc1…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

**Status:** specified for owner decision; nothing implemented, no bucket design chosen
**Scope:** `task-svc` (the first Rust service that needs it after sticky-svc); the same answer applies to every slowapi service.

### Exact legacy behaviour (services/task-svc/app/rate_limit.py, main.py, routes/)

- Library: `slowapi` `Limiter`, installed with `SlowAPIMiddleware`; the `RateLimitExceeded` handler returns **429** with
  `{"error": {"code": "rate_limited", "message": "too many requests", "requestId": <x-request-id header or "">}}`, header
  `Retry-After: 60` and `X-Request-Id`.
- **Default limit:** `600/minute` per key, applied by the middleware to every route (`default_limits`).
- **Per-route limits (exhaustive grep of `@limiter.limit`):** `GET /tasks/export` **15/minute** ("each call decrypts up to 5000 rows");
  `POST /tasks/availability/hidden` **60/minute**; `DELETE /tasks/availability/hidden/{user_id}` **60/minute**.
  No other task-svc route has its own budget.
- **Key:** `user:<user_id>` when a verified principal is on `request.state`, else `ip:<client ip>`, where the client IP skips
  `TRUSTED_PROXY_HOPS` (default 1) entries from the RIGHT of `X-Forwarded-For` (`services/shared/client_ip/client_ip.py`; identical
  to the Go services' rule).
- **Headers:** `headers_enabled=True`, so slowapi adds `X-RateLimit-*` (and, as observed on integrations-svc, `Retry-After`) to
  responses, including successful ones.
- **Storage:** `SLOWAPI_STORAGE_URI`, else `REDIS_URL`, else `memory://` (per replica). Production runs two replicas behind Caddy.
- **Failure mode:** `swallow_errors=True`: a Redis failure FAILS OPEN (requests are served unlimited).

### What the Rust workspace has today

- sticky-svc and integrations-svc each carry a copy of a **fixed-window Redis `INCR` limiter** (`<svc>:ratelimit:<key>:<window>`,
  600/minute, local in-process fallback when Redis is absent, fail-open on Redis errors). It reproduces the key rule (user, else
  hop-skipped IP), the 429 body and `Retry-After: 60`, but **not** slowapi's Redis key text or window algorithm.
- **task-svc has no limiter at all.** The 600/minute default and the three per-route limits above are therefore NOT enforced in Rust.

### Why this needs an owner decision

slowapi delegates storage to the `limits` library; its exact key text and window strategy are library internals that are not in this
repository, so bucket sharing with still-running Python replicas cannot be asserted from source. During any mixed rollout a Rust
replica and a Python replica count the same caller separately, so the effective ceiling is the sum of both (up to 2x with one of each).

### Options

| Option | Consequence | Security / abuse implication |
|---|---|---|
| A — Same algorithm as the existing Rust services (fixed-window INCR), no bucket sharing with Python | Smallest change, already written and consistent across Rust services. Limit is up to doubled during a mixed Python/Rust rollout. | Brief weaker ceiling per caller during rollout only; export (15/min, decrypts 5000 rows) is the route where doubling matters most. |
| B — Reproduce slowapi/`limits` bucket keys exactly | Shared buckets, no doubling. Requires capturing the real keys and strategy from the legacy image on a disposable Redis and pinning them with a differential test; couples Rust to a library's internals. | Strongest rollout behaviour; fragile if the library version changes. |
| C — A: plus a temporary stricter Rust budget during rollout (for example half of each limit on routes that run on both) | Keeps total near the intended ceiling without library coupling. Needs the owner to approve temporary numbers. | Safe in both directions; slightly lower allowance for users hitting a Rust replica. |

**Recommendation: C for the three per-route budgets and A elsewhere**, because export is the only route whose cost (a 5000-row
decrypt) justifies protecting during rollout, and B couples the migration to undocumented library behaviour. If the owner prefers
exact sharing, do B first on a disposable Redis (run the legacy image, read its keys, then pin them with a test) before any limiter is
written; do not guess the key text.

### Decisions required from the owner

1. Choose A, B or C for task-svc (and state whether the answer applies to all slowapi-backed services).
2. Confirm the budgets to enforce in Rust: default 600/minute; export 15/minute; hide/unhide 60/minute (or supply new numbers).
3. Confirm fail-open on Redis outage (legacy behaviour) or require fail-closed for the export route.
4. Confirm whether `X-RateLimit-*` response headers must be reproduced (no client reads them on success per D-I2).
5. Confirm key scope: per verified user, else hop-skipped IP, with `TRUSTED_PROXY_HOPS` = 1 in production.

Until answered: no limiter is added to task-svc; route handlers document the missing budget (see `availability.rs`).


---

## Merged record: D-I1 .. D-I10: integrations-svc accepted differences (decision records)

> **Former file:** `docs/migration/rust/decisions/D-I-integrations.md` (last modified 2026-11-25, SHA-256 `d13c4cff79766539…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

**Status:** specified for owner decision. **Nothing here is decided.** No Rust default was changed to resolve any item. Where reproducing the legacy exactly is cheap and safe, the legacy behaviour exists as a compile-time constant (all `false`) in `rust-services/integrations-svc/src/legacy_exact.rs` (and, for D-I9, `src/workers.rs`), so deciding "reproduce legacy" is a one-line edit plus a rebuild. There is deliberately no environment variable or flag.

STATUS of the code mentioned below: written without a compiler; never compiled or executed. Legacy citations are `services/integrations-svc/app/...:line` in the working copy (image `63ecf26b`). Rust citations are files/symbols under `rust-services/integrations-svc/src/`. The live differential (`docs/migration/rust/evidence/integrations-svc/differential/`) found items 1 to 5; they are mock-provider evidence only.

Summary:

| ID | Rust default today | Switch for exact legacy | Recommendation |
|---|---|---|---|
| D-I1 | 404 `connection not found` | `legacy_exact::D_I1_NON_UUID_CONNECTION_ID_IS_500` (status/body only) | accept Rust |
| D-I2 | `Retry-After` only on 429 | `legacy_exact::D_I2_RETRY_AFTER_ON_SUCCESS` (header present, value approximate) | accept Rust |
| D-I3 | JoinSet completion order | none needed | accept Rust |
| D-I4 | health 200 with Redis down | none (reproducing is harmful) | accept Rust |
| D-I5 | hyper empty 400 | none (not reachable from a middleware) | accept Rust |
| D-I6 | refuses `DATA_KEK_PROVIDER=kms` | none (needs shared `bliss-crypto` work) | owner must answer D-03 first |
| D-I7 | 401 `missing claims` | `legacy_exact::D_I7_INVALID_CLAIM_UUID_IS_500` | accept Rust |
| D-I8 | no header unless `OTEL_EXPORTER_OTLP_ENDPOINT` set (as legacy) | already legacy-shaped | accept; OTel export is a workspace decision |
| D-I9 | `earliest` | `workers::ORG_CONSUMER_LEGACY_OFFSET_RESET` | reproduce legacy (`latest`) only if the owner wants no backfill; otherwise accept |
| D-I10 | no webhook receiver | n/a | accept (nothing to port) |

---

### D-I1: non-UUID id on `DELETE /api/v1/integrations/{id}` (and the literal `DELETE .../app-credentials`)

* **Legacy.** `routes/integrations_disconnect.py:49-50` declares `conn_id: str`; it is bound straight into `WHERE id = :id` (`:72`, `:103`) on a uuid column. PostgreSQL/asyncpg rejects the value, which surfaces as an unhandled exception: HTTP 500 with the generic `internal_error` envelope from `errors.py:_unhandled_exception_handler`. Being raised past the user middleware, that 500 also carries no security headers and no CORS headers. `DELETE /integrations/app-credentials` (no vendor) has no route of its own, so it is this same handler with `conn_id="app-credentials"` (registration order, `routes/__init__.py`), hence also a 500.
* **Rust.** `app.rs::disconnect_connection` parses the id as a UUID and answers 404 `connection not found` (same body a nonexistent id gets). Differential step: accepted difference.
* **Accept the Rust difference.** Cost: a client, script or alert that keys on 500 for bad input sees 404; cross-implementation response comparisons differ on this input class. Benefit: garbage input no longer produces a 5xx (it pollutes the `http_requests_total{status=~"5.."}` alerts and error budgets).
* **Reproduce legacy.** Cost: re-introduces a 5xx reachable by any authenticated caller with a junk path; `ApiError::internal()` gives the legacy status and body but the security-header and CORS omission of the legacy 500 is not reproduced (the Rust layers always add them), so it would still not be byte-identical.
* **Recommendation.** Accept the Rust 404.
* **Code that changes if reproducing:** set `D_I1_NON_UUID_CONNECTION_ID_IS_500 = true` in `legacy_exact.rs` (used in `app.rs::disconnect_connection`). The differential's expected-difference list for the step must be removed.

### D-I2: `Retry-After` on success responses

* **Legacy.** `rate_limit.py:30` `headers_enabled=True`. slowapi then writes `X-RateLimit-*` and `Retry-After` on every response it decorates, including 2xx (observed on the live image). The 429 handler `rate_limit.py:49-58` sets `Retry-After: 60`.
* **Rust.** `middleware.rs::rate_limit_middleware` writes `X-RateLimit-Limit/Remaining/Reset` on success and `Retry-After: 60` only on 429.
* **Accept.** Cost: a client that read `Retry-After` from a 200 (none known) would see it missing. Benefit: none beyond simplicity. `Retry-After` is documented for 429/503/3xx; sending it on 200 is noise.
* **Reproduce.** Cost: the exact slowapi number depends on the `limits` library's window start (first hit of that caller); Rust's windows are clock-aligned, so only the header's presence can match, not its value. The bucket compatibility question is D-06.
* **Recommendation.** Accept. If a consumer is ever found, flip the switch.
* **Code:** `D_I2_RETRY_AFTER_ON_SUCCESS = true` adds `retry-after: <seconds to the end of Rust's current window>` to non-429 responses (`middleware.rs`, inside `rate_limit_middleware`).

### D-I3: completion order of concurrent refreshes

* **Legacy.** `refresh_worker.py:118` `asyncio.gather(*(refresh_one(row) ...))` under a 5-wide semaphore (`:109`).
* **Rust.** `refresh.rs::refresh_due` `JoinSet` under `Semaphore(5)`.
* **Consequence.** The same set of provider calls and database writes happens; only arrival order differs and nothing orders across connections (each row is claimed and written independently).
* **Accept vs reproduce.** Reproducing is not meaningful (task scheduling differs); the cost of accepting is zero. **Recommendation:** accept. No code change.

### D-I4: `/healthz` and `/readyz` while Redis is down

* **Legacy.** The slowapi middleware wraps every route including health. With the limiter's Redis storage down the observed result is HTTP 500 on `/healthz` and `/readyz` (the swallow_errors flag, `rate_limit.py:43`, does not cover that path), while authenticated routes keep working (the authz guard fails open outside production). The image HEALTHCHECK (`Dockerfile:73-74`) calls `/readyz`, so with Redis down the legacy container reports unhealthy.
* **Rust.** The rate limiter treats a Redis error as "no count" (fail-open); health answers 200 (`middleware.rs::RateLimiter::increment` returns `None`).
* **Accept.** Cost: none identified; liveness/readiness no longer depend on the rate-limit store.
* **Reproduce.** Cost: a Redis blip turns a healthy service unhealthy and (with an orchestrator acting on health) restarts or removes replicas, the opposite of the intent of `swallow_errors`. It also cannot be a configuration-free switch without special-casing two routes.
* **Recommendation.** Accept. No code.

### D-I5: invalid `Content-Length`

* **Legacy.** The app-level check (`middleware.py:55-61`) would answer `400 invalid content-length`, but uvicorn's HTTP parser rejects a malformed header first and answers `text/plain` "Invalid HTTP request received." (observed), then closes the connection.
* **Rust.** hyper rejects the request before any middleware runs and answers an empty 400. `middleware.rs::body_size_middleware` keeps its own 400 branch for the legacy app-level text, but it is unreachable for non-numeric values.
* **Accept.** Cost: the 400 body text differs (no client reads it). Status is identical.
* **Reproduce.** Cost: high for no value. A hyper parse failure never reaches a tower layer; matching the body needs a custom connection acceptor or an httparse pre-filter in front of hyper (a new component on the request path).
* **Recommendation.** Accept. No code (no cheap safe path exists; hence no switch).

### D-I6: `DATA_KEK_PROVIDER=kms`

* **Legacy.** `config.py:89,129-148` accepts `dev` or `kms`. With `kms`, `crypto.build_cryptor` builds `KMSKEKProvider` (Vault Transit wrap/unwrap); production validation requires `DATA_KMS_KEY_ID`, VAULT_ADDR/VAULT_TOKEN and an https Vault URL.
* **Rust.** `config.rs::Config::from_env` refuses any provider except `dev` with `not implemented ... (owner decision D-03)`; only `DevKekProvider` exists in `bliss-crypto`. In non-production a bogus provider string is refused too, where the legacy silently fell back to the dev provider (any value other than `kms` builds the dev provider).
* **Consequence of accepting.** A deployment that uses KMS cannot run the Rust service: it must stay on Python. Org DEKs wrapped by Vault could not be unwrapped by the Rust service. The refusal is deliberate and loud (startup failure), never a silent wrong-key decrypt.
* **Consequence of reproducing.** Needs a `KmsKekProvider` in the shared `bliss-crypto` (not editable by this assignment; see `REQUESTS.md`): Vault Transit HTTP client (token auth, TLS verify), `wrap`/`unwrap` with the same key-version semantics, tests against a Vault dev server. Interop with real production wrapped DEKs cannot be verified without access to the production Vault.
* **Recommendation.** The owner first answers D-03 (which KEK provider production actually runs; the working copy has no `docker-compose.prod.yml` and no committed value, so this must be read from the production environment by the owner; unset means `dev`). If production is `dev`, accept and close. If `kms`, schedule the `bliss-crypto` provider before any integrations-svc cutover.
* **Code:** none in this service. (`DATA_KEK_VERSION` and `DATA_DEK_CACHE_TTL_SECONDS`, previously ignored, are now read; see the service report.)

### D-I7: invalid UUID in the `org_id` or `sub` claim

* **Legacy.** `auth.py:128-145` only checks truthiness and `str()` of the claims; the values reach PostgreSQL as uuid parameters (`set_config`/`WHERE org_id = :org`) and fail there: HTTP 500.
* **Rust.** `app.rs::parse_org` / `parse_user` answer 401 `missing claims`.
* **Accept.** Cost: none expected: tokens are minted by auth-svc with UUID claims, so this is reachable only with a forged or foreign-issuer token that passed signature verification. The same choice was made in the other Rust services.
* **Reproduce.** Cost: a verified-but-odd token produces a 5xx and an error log instead of a clean 401.
* **Recommendation.** Accept.
* **Code:** `D_I7_INVALID_CLAIM_UUID_IS_500 = true` makes `claim_uuid_error()` return `ApiError::internal()`.

### D-I8: Kafka headers and tracing

* **Legacy.** `tracing.py:setup_tracing` does nothing unless `OTEL_EXPORTER_OTLP_ENDPOINT` is set (it is not set in the deployment). `outbox_drain.py:114-123` wraps each send in a PRODUCER span and passes `inject_headers()` (`shared/tracing/tracing.py`) as Kafka headers: with tracing off the record has no headers; with it on, a `traceparent` (never `tracestate`) of a fresh root span. The consumer (`org_consumer.py`) never extracts a context.
* **Rust (before).** No header, OTel not ported. **Rust (now).** `src/trace.rs` reads the same variable; unset or empty (the legacy default and the deployment) => no headers, identical to before; set => a fresh valid `traceparent` (`00-<32 hex>-<16 hex>-01`) per record via `workers::KafkaPublisher::with_trace_headers`. Spans are not exported (no OpenTelemetry crate is in the lock).
* **Accept the current state.** Cost: with tracing on, a header refers to a trace that is never exported (orphan ids for a downstream consumer that does extract); no cross-service traces until OTel is ported workspace-wide.
* **Port OpenTelemetry.** Cost: new external crates (`opentelemetry`, `opentelemetry_sdk`, `opentelemetry-otlp`, `tracing-opentelemetry`; listed in `REQUESTS.md` NEW-CRATES-NEEDED), an exporter and collector contract to verify against a real collector, plus HTTP/DB/outbound-HTTP instrumentation parity (`setup_tracing` instruments FastAPI, SQLAlchemy, httpx, asyncpg). A workspace decision (one answer for all services), not an integrations one.
* **Recommendation.** Accept the env-gated header behaviour; decide OTel once for the workspace.
* **Code if OTel is adopted:** replace `trace::new_traceparent` with the active span context; add exporter setup in `main.rs`.

### D-I9: `auth.events` offset reset

* **Legacy.** `org_consumer.py:127` `auto_offset_reset="latest"`: a brand-new `integrations-svc` group starts at the end of `auth.events`, so past `org.deleted` events are never replayed. The production group has committed offsets, so only a new/reset group is affected.
* **Rust.** The shared consumer defaults to `earliest`.
* **Accept (`earliest`).** Cost: a brand-new group replays every historical `org.deleted`; purges are idempotent `DELETE ... WHERE org_id` plus an in-process DEK cache purge, so this is extra work and extra `org_purged` warnings, no wrong data. Benefit: an org deleted while the service was down or the group was recreated is still purged (stronger erasure guarantee than legacy).
* **Reproduce (`latest`).** Cost: an `org.deleted` published before a new group's first assignment is never acted on (crypto-shred already neutralises tokens, but rows persist). Benefit: exact legacy semantics, no startup replay.
* **Recommendation.** Accept `earliest`, because erasure is the purpose of this consumer. If the owner prefers exactness, flip the constant.
* **Code:** `workers::ORG_CONSUMER_LEGACY_OFFSET_RESET = true` makes `spawn_org_consumer` call `Consumer::with_offset_reset(..., "latest")` (already present in `bliss-kafka`).

### D-I10: inbound webhook receiver

* **Legacy.** None. `routes/webhooks.py` was removed (commit `7add122b`); `receives_webhooks` is false for every provider so `webhookUrl` is always null (`routes/integrations.py:28-37`); `main.py` mounts only `router`, `internal_router` and `oauth_router`.
* **Rust.** None; every `/ext/*/webhook*` path answers 404 `{"detail":"Not Found"}` in both (differential).
* **Accept.** Nothing to port. **Build one.** This is a new product surface (signature verification per provider, replay protection, a new table and event contract), not a migration; it needs its own design and owner request.
* **Recommendation.** Accept. No code.
