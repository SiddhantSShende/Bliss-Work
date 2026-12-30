# Organisation deletion — coverage by service and datastore

Audience: engineers, privacy/legal reviewers and operators. Scope: deleting a whole organisation (a single person deleting their own account is [legal/ACCOUNT_DELETION_BEHAVIOUR.md](legal/ACCOUNT_DELETION_BEHAVIOUR.md); the two are kept as separate documents because their triggers, events and statuses differ). "New in this change" below means the 2026-12-23 change, committed in `f47bfff4`. Runtime labels ("Rust is the active runtime") were written 2026-12-23; on 2026-12-30 `.deploy/rust-active` on this host lists `doc-converter integrations-svc telemetry-svc sticky-svc sticky-relay email-worker`, consistent with the matrix, but that file is local deploy state (**Unverified** as a statement about production).

Status: **source and disposable-database tests only.** Nothing here was applied to production, no production deletion was
run, and the Rust twins are **uncompiled** (no toolchain or development host was available). Do not read this as "organisation
deletion is verified in production".

## How an organisation is deleted

1. The owner requests deletion (typed slug), a grace period starts (`ORG_DELETE_GRACE_DAYS`), every other member is signed
   out. The owner can cancel until the purge runs. (`auth-svc` `routes/org_lifecycle.py`.)
2. `auth-svc` `jobs/purge_orgs.py` (daily, after the backup) purges one org per transaction: tombstone (`deleted_orgs`), mark
   `orgs.deleted_at`, **crypto-shred** (`org_keys`), queue the AEIV deletion notice, delete the auth-side rows (below), and
   enqueue `org.deleted` in the same transaction.
3. Each service consumes `org.deleted` from `auth.events` and erases its own data. Every handler is idempotent and is retried
   by leaving the event uncommitted; none dedup-claims `org.deleted`.
4. **New in this change:** each service writes a `purged_orgs` tombstone *first* (own commit); a database trigger then refuses
   any INSERT / UPDATE that would put a row back for that org (SQLSTATE `23514`, a permanent error class for every consumer),
   so a delayed event, a background job or a stale access token cannot recreate the org's data.
5. **New in this change:** `python -m app.jobs.replay_org_deleted --org <id> | --all` (auth-svc) re-announces `org.deleted` from
   the permanent tombstone, for the case Kafka forgot the event (retention is 7 days) — after a consumer outage longer than
   that, or after restoring any service database from a backup.

## Service-by-service matrix

"Test" = a test run against a disposable Postgres (or Redis-less unit test) in this change. "Twin" = the second implementation
of the same service in this repository. Active runtimes: telemetry, integrations, sticky (Rust); auth, task (Python);
messaging, notification (Go).

| # | Service / datastore | Org data it holds | Deletion mechanism | Gaps found in this audit → fixed | Verified by | Residual / not covered |
|---|---|---|---|---|---|---|
| 1 | **auth-svc** Postgres (Python) | org, members (`users`, roles, tokens, MFA backup codes, refresh tokens), invites, invite batches, subscription/billing mirror (payments, transitions, seat requests, subscriptions, billing events/attempts/notifications, handover tokens, complimentary grants, owner assignments), feature-config revisions, exemptions, audit log, outbox payloads, invite routing rows, logins used only here | `PURGE_STATEMENTS` in one transaction + `audit_purge_org()` + crypto-shred | 14 org-scoped tables were not purged (subscription/billing mirror, invite batches, feature-config revisions, exemptions, owner assignments, outbox payloads, invite routing rows) and members' now-orphaned logins stayed → all added | `tests/integration/test_org_purge_completeness.py` (drift guard over the real schema + behavioural purge incl. a shared login that must survive and another org that must be untouched + replay), `test_org_deletion.py`, `test_aeiv_deletion_notice.py` and the purge/race/safety suites (111 pass) | **Kept on purpose (minimal tombstone):** `orgs` stub (id, slug, name set to "(deleted)", dates), `deleted_orgs`, `aeiv_deletion_notices`, `organization_deletion_jobs`, the `org` routing row (id + site only), and `organization_subscriptions` **scrubbed** to (org id, AEIV subscription id, last event id/version) — AEIV's expected echo of the deletion (`subscription.cancelled`/`deleted`) is recognised from it and must stay quiet (`test_post_deletion_events.py`). `admin_audit_log` (platform-operator actions, not org-scoped). |
| 2 | **task-svc** Postgres (Python; Rust twin) | tasks, assignees, channels, comments, schedules, projects, project channels, availability, user projection, idempotency keys, org keys | `app/org_purge.py` via shared `purge_org_tables` + outbox payload scrub | `task_comments`, `project_channels` were only removed by FK cascade → listed explicitly | `tests/integration/test_org_purge.py` (drift guard + tombstone blocks a late write + idempotent), shared helper unit tests | Rust twin `src/purge.rs` updated, **not compiled** |
| 3 | **messaging-svc** Postgres (Go; Rust twin) | messages, reactions, stars, hides, forwards, mail, external mail (incl. credentials), inbox, threads, conversations, channels, calls (recordings, invites, screen shares, chat, notes, participants, stints, series), task discussions, attachments (rows), user projection, dead letters, outbox | `internal/store/org_purge.go` `PurgeOrg` in bounded batches | `consumer_dead_letters` and `task_discussions` were not purged; outbox payloads kept → added | `internal/store/org_purge_guard_db_test.go` (drift guard, tombstone, outbox, no-op repeat) + existing PurgeOrg suites + `./internal/kafka` | Rust twin updated, **not compiled** (and its blob removal handles the filesystem only; the Go service, the active one, handles S3 too) |
| 4 | messaging-svc **object storage** (filesystem `blobs/<org>/…` or S3 prefix) | attachment bytes, derived previews, call recordings (`blobs/<org>/recordings/…`) | `blob.Store.RemoveOrg` (idempotent; a failure withholds the commit so the event is retried) | none | existing blob/consumer tests (`TestPurgeOrg_BlobFailure_ReturnsFalse`) | S3 path not exercised against a real bucket |
| 5 | messaging-svc **Redis read cache** (`mc:up:<org>:*`, `mc:mail:<org>:*`) | display names, mail responses | **new** `readcache.DelOrg` (SCAN + UNLINK) on `org.deleted`; TTL (10 / 5 min) is the backstop | not previously erased | unit test of the key patterns; **the SCAN/UNLINK itself was not run against a Redis** | best-effort (a failure is logged, never fails the purge) |
| 6 | **notification-svc** Postgres (Go) | notifications, device tokens, outbox | `purgeOrg` in the event's transaction | published outbox rows (plaintext copies) were kept → deleted | `internal/consumer/org_deleted_db_test.go` (erases all, keeps another org, tombstone, repeat, drift guard) | — |
| 7 | **integrations-svc** Postgres (Python; **Rust is the active runtime**) | connections (encrypted OAuth tokens), identities, activity, in-flight OAuth state, app credentials, send attempts, org keys, outbox | `org_consumer.py` / `workers.rs` `purge_org` | outbox payloads kept → scrubbed; tombstone added | `tests/integration/test_org_purge.py` (Python) | **Rust (active) updated, not compiled.** Tokens are also crypto-shredded. Nothing reaches out to Gmail/Slack/Teams to revoke the grant on the provider side. |
| 8 | **sticky-svc** Postgres (Python; **Rust active**) | pins | `org_purge.py` / `workers.rs` | outbox payloads kept; tombstone added | Python integration tests | **Rust (active) updated, not compiled.** `sticky-relay` holds no org data of its own (reads sticky-svc). |
| 9 | **telemetry-svc** Postgres (Python; **Rust active**) | activity events (day partitions), sessions, user sessions, rollups, intervals, ingest tokens, beacon batches, client claims, tracking settings, org keys | `org_purge.py` / `purge.rs` | `activity_devices`, `activity_ingest_counters`, `meeting_stints` were **never** purged → added | `tests/integration/test_org_purge.py` (4 pass, incl. drift guard and tombstone) | **Rust (active) updated, not compiled.** Retention pruning also continues to apply. |
| 10 | **billing-svc** Postgres (decommissioned) | credit accounts/ledger, purchases, renewal state, support-donation records | **new** offline `python -m app.org_purge <org>…` (no running consumer exists) | had no org purge at all | `tests/integration/test_org_purge.py` (3 pass) | **Must be run by an operator** for every id in `deleted_orgs`; it is not wired to any event |
| 11 | **email-worker** Postgres | `email_consumed` (event id, recipient user id, state), `mail_transport` (mail id) | none | no org column, no content: opaque ids only | inventory | pseudonymous ids remain until its own retention prunes them |
| 12 | **ws-gateway** Redis | per-user replay buffer `outbox:user:<id>` (24 h TTL), presence | none (the gateway does not consume `org.deleted`) | — | — | **Not erased on deletion; expires on its own within 24 h** (per-user keys cannot be enumerated by org). Revoked sessions stop receiving. |
| 13 | **Kafka** topics | events naming the org | none | — | — | Events age out after the topic retention (7 days). Secret fields are stripped before publish. |
| 14 | **Backups / dumps** | everything, as of backup time | none (no purge or rewrite without explicit approval) | — | — | Expire on the backup rotation (Privacy Policy: up to 14 days). The deletion job is ordered after the backup on purpose. |
| 15 | Logs / metrics (Loki, Prometheus) | org ids in structured logs; no content | none | — | — | Bounded by their own retention (Prometheus 30 d). |
| 16 | **doc-converter**, **graph-gw**, **region-bridge**, **sticky-relay** | none persisted (temporary job directories are removed; routing events carry ids only) | n/a | — | inventory (no database/volume of their own) | — |
| 17 | Search indexes | none exist (no search engine, no `tsvector`/trigram index in any service) | n/a | — | inventory | — |

Members: every member's rows are keyed by the org, so the org purge covers all of them in each service; a person who also
belongs to another org keeps their shared login and their rows in that org.

## Reliability properties (and what tests show them)

* **Retryable / idempotent.** Re-running any purge deletes nothing and succeeds (each service test calls the purge twice).
* **Atomic announce.** `org.deleted` is enqueued in the same transaction as the shred (existing property).
* **Not recreated.** After the tombstone, a write for the org fails with `23514` (tests per service); other orgs unaffected.
  The check lives in the database, so Python, Go and Rust writers are covered alike. Residual race: a write that already passed
  the trigger and commits *after* the purge's deletes survives until the next replay of `org.deleted` — run the replay job
  (or wait for a redelivery) to sweep it.
* **Missed event.** `replay_org_deleted` (above) + `org_purge` for billingdb.
* **Order of operations on deploy.** The six `*_purged_orgs_guard.sql` migrations must be applied before (or with) the new
  service code, because the purge now writes `purged_orgs`. Each service applies its migrations at start-up, so a normal
  deploy satisfies this; applying the code without the migration would make `org.deleted` fail and retry until it is applied.
  **Not applied anywhere yet.**

## Decisions flagged for the owner (not silently taken)

* Orphaned logins (a person whose only membership was the deleted org) are now **hard-deleted**; the previous behaviour (and
  the test that pinned it) kept every identity. A login that still belongs to another org is never touched.
* Local subscription/payment mirrors (`subscription_payments`, billing events, grants, …) are deleted with the org and the subscription row is scrubbed to opaque ids; AEIV (merchant) keeps its own books.
* The minimal tombstone listed in row 1 is retained indefinitely; it contains no member data.

## Not complete — do not claim otherwise

Organisation deletion is **not** complete or production-verified: the active Rust runtimes (telemetry, integrations, sticky) are
uncompiled; `readcache.DelOrg`, S3 removal, Kafka end-to-end and the migrations on the production database were not exercised;
ws-gateway Redis, Kafka, backups and logs are time-bounded rather than erased; billingdb needs an operator run.

## Re-running the evidence

Python (from the app root): `tools/dev/python-svc-sandbox.sh <auth-svc|task-svc|sticky-svc|integrations-svc|billing-svc> tests/integration/test_org_purge*.py`
(auth: `tests/integration/test_org_purge_completeness.py`); telemetry: the telemetry sandbox on `tests/integration/test_org_purge.py`.
Go: `MESSAGING_TEST_DATABASE_URL` / `NOTIFICATION_TEST_DATABASE_URL` against a throwaway Postgres, `go test ./internal/store ./internal/kafka ./internal/consumer ./internal/readcache`.

## Related documentation

[legal/ACCOUNT_DELETION_BEHAVIOUR.md](legal/ACCOUNT_DELETION_BEHAVIOUR.md) · [operations/MICROSOFT_STORE_READINESS.md](operations/MICROSOFT_STORE_READINESS.md) · [TELEMETRY.md](TELEMETRY.md). The six `*_purged_orgs_guard.sql` migrations exist in `services/{task-svc,telemetry-svc,messaging-svc,integrations-svc,notification-svc,sticky-svc}` (checked 2026-12-30: task 022, telemetry 0016, messaging 0054, integrations 0024, notification 009, sticky 007); auth-svc relies on `deleted_orgs` instead.

Last verified 2026-12-30 (cited source/test paths exist; not re-run).
