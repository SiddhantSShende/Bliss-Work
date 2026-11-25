# Migration completion report — implementation phase (2026-11-23)

**Programme status: BLOCKED. Not complete.** (Open owner decisions remain; nothing written in this phase has been compiled, tested or run.)

Scope of this report: the "complete all 16 inventory entries" directive, executed source-only in the writable working copy `/home/blisswork/work/rust-migration-wc` against the immutable snapshot `/home/blisswork/handoff/blisswork-rust-handoff-20261123T053325Z/`. Production host constraints held throughout: no Cargo, no compilation, no tests, no Docker, no service/DB/Redis/Kafka access, no deploy, no commit/push; the snapshot and the production repo tree were not modified.

## 1. Result in one table

| Class | Entries |
|---|---|
| **Implemented** (source written, UNVALIDATED) | 1 auth-svc, 2 billing-svc, 4 email-worker, 6 integrations-svc, 7 messaging-svc, 8 notification-svc, 11 sticky-svc, 12 task-svc, 13 telemetry-svc, 14 ws-gateway, 15 delivery-svc, 16 outbox-redrive |
| **Source complete, pending review** (no behavioural gap found; rerun verification) | 3 doc-converter, 10 sticky-relay |
| **Retained** (non-Rust) | 5 graph-gw (RETAINED_NON_RUST_APPROVED; no signed approval record was located — Q-GRAPHGW) |
| **Retired** | none |
| **Blocked** | 9 region-bridge (BLOCKED_BY_OWNER_DECISION: migrate or retire) |
| **Unvalidated** | everything written this phase: 259 new files and 67 changed files, 69,347 Rust lines in new files (`UNVALIDATED_SOURCE_CHANGES.md`) |

"Implemented" is a statement about source, never about behaviour: no compile, lint, unit, integration, differential or CI evidence exists for this phase's code. Entries 3 and 10 keep their older isolated-environment evidence, which was not re-run.

Entries are not uniformly "fully ported": each carries explicit exceptions that the matrix lists — notably auth-svc `GET /auth/captcha` (needs a raster/font crate), email-worker SMTP sending (needs `lettre`), messaging-svc recurring meetings/series edit (501 on D-T1) and recordings/S3 media (refused at boot), task-svc recurrence deadline rules (501 on D-T1), integrations-svc `/docs`+OTel+KMS provider, and OpenTelemetry in every service.

## 2. What was done

* **Process:** one shared agent brief, a master per-entry tracker (`INVENTORY_16_COMPLETION_MATRIX.md`), an owner-decisions register with a decision record and recommendation for each open decision (`OWNER_DECISIONS_REGISTER.md`, `decisions/D-I-integrations.md`), nine implementation/audit agents plus lead-side work on ws-gateway, shared crates and integration. A usage-limit interruption stopped all agents once; they were resumed from their saved work. Each agent's report was treated as a claim, spot-checked where cheap (partitioner usage and murmur2 vectors, lock coverage, module trees), and reported without upgrading it.
* **New services written from nothing:** auth-svc (~16,800 lines, all route families incl. admin read models), billing-svc (24 routes + money state machines), email-worker, notification-svc (11 routes + consumer + FCM), messaging-svc (the largest Go service: DMs, channels, threads, inbox, mail, attachments/media, previews, forwards, calls and sweepers; ~26,000 lines, five binaries).
* **Existing services re-audited against legacy and extended:** task-svc (analytics, export, scheduled/recurring creation and worker, middleware stack, double-verification bug), telemetry-svc (whole HTTP envelope, startup bug that would have refused to start, pydantic-shaped validation, limits), sticky-svc (invalid `traceparent` bug, HTTP parity set, size summaries, consumer edge cases), integrations-svc (ignored config, missing pool gauges, structlog logs, D-I records), ws-gateway (replay-read failure, `normalizeAddr`, middleware, health/ready, Redis TLS), delivery-svc and outbox-redrive (independent audit: 27 findings, 20 fixed — including a redrive that would have written empty outbox entries and a consumer that never reconnected).
* **Read-only audits:** doc-converter and sticky-relay (no behavioural code gap), region-bridge (deployment evidence + disposition), graph-gw (retention record).
* **Cross-service finding with a shared fix:** the shared Kafka producer hard-coded kafka-go's FNV partitioner while every Python legacy producer uses aiokafka's murmur2 (≈8.6 % key agreement at 12 partitions) — a rollout/rollback would break per-key ordering. Fixed in source with a selectable partitioner and wired per producer; must be verified against a real broker (`CROSS_SERVICE_CONTRACT_AUDIT.md` 2.1).
* **Workspace integration:** 5 new members registered (29 total); 5 `Cargo.lock` entries and 2 dependency-list edits hand-written; a static script verified that every dependency of every member exists in the lock and each member's lock entry equals its manifest (0 problems). Cargo has never read the result.

## 3. Open owner decisions (why the programme is BLOCKED)

D-01 (billing isolation), D-02a/D-02b (email/notification isolation), BW2-03 (messaging auth/crypto), D-06 (slowapi bucket compatibility), D-T1 (time zones; blocks recurring creation in task-svc and recurring meetings/series edit in messaging-svc), D-C1 (chrono), D-I1..D-I10 (integrations), the region-bridge disposition, plus D-03/04/05/07/08/09 and the JWT `aud` policy, and the 13 new questions Q-* raised by implementation. None was decided or silently implemented: each service reproduces legacy behaviour behind a named boundary and records the exact blocked functionality (`REMAINING_IMPLEMENTATION_GAPS.md` section A). Recommendations are in the register (D-01 B; D-02 email worker-only global state / notification preserve cross-org; BW2-03 port unchanged and correlate 401s; D-06 C for task-svc per-route budgets + A elsewhere; D-T1 A with a zoneinfo differential; D-C1 A now / B with D-T1; region-bridge verify first).

## 4. What this report does NOT claim
* That anything compiles. Roughly 69,000 lines of new Rust (plus edits to existing files) have never been seen by rustc; compile errors in the hundreds are the expected outcome of the first build. The `Cargo.lock` has never been verified by Cargo, and new crates (OpenTelemetry set, `lettre`, raster/font, `deunicode`, S3, LiveKit egress, time-zone crate, NATS) cannot be added by hand-editing.
* That any behaviour matches the legacy services. Many contracts are "intended to match legacy `file:line`" and some are explicit approximations (pydantic text for JSON-syntax/datetime/UUID errors, `EmailStr` text, rate-limit buckets, slugs, MIME table).
* That the working copy is merged anywhere. It has not been transferred, reconciled with the production repo's uncommitted changes, committed or pushed.
* Parity/CI/deployment of anything.

## 5. Where to look next
`NEXT_VALIDATION_PLAN.md` (dev-host gates in order: transfer + lock regeneration → compile → unit → supply chain → integration → differential parity per service and cross-service → failure/security → observability → packaging), `REMAINING_IMPLEMENTATION_GAPS.md`, `CROSS_SERVICE_CONTRACT_AUDIT.md`, `UNVALIDATED_SOURCE_CHANGES.md`, `INVENTORY_16_COMPLETION_MATRIX.md`, `OWNER_DECISIONS_REGISTER.md`. Per-service detail: `<svc>-migration.md`, per-service `REQUESTS.md`, `delivery-svc-audit.md`, `doc-converter-sticky-relay-gap-audit.md`, `graph-gw-retained-disposition.md`, `region-bridge-migration.md`.

Implementation first. Consolidated validation second. Production deployment last, with separate explicit authorization — none of the second or third has started.
