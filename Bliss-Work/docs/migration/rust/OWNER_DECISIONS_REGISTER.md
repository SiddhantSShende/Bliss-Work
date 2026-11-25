# Owner Decisions Register

Status as of the 2026-11-23 implementation phase. **No decision below was made, assumed or silently implemented.** Each row
names what is blocked, what continues without it, the options with their technical consequences, and a recommendation backed by
legacy behaviour. Evidence packets (with `file:line` citations): `decisions/`, `analysis/`, and `owner-decisions.md`; the integrations
records D-I1..D-I10 are in `decisions/D-I-integrations.md`. A decision is closed only by a signed line in the **Owner answer** column.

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
| D-I1..D-I10 | integrations-svc accepted differences (see `decisions/D-I-integrations.md`) | 6 integrations-svc | the Rust default for each listed behaviour (D-I6 KMS KEK is a hard refusal today) | all workflows | _open_ |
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
See `decisions/D-I-integrations.md` (legacy vs Rust behaviour, consequences of accepting versus reproducing legacy, recommendation per item).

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
