# Rust migration: differential parity report

Status date 2026-11-27. Source of truth for stages is `RUST_COMPLETE_MIGRATION_AUDIT.md`. This report holds only parity evidence that was actually executed. Per-service
inventories for the services still being compared are written by their harness authors under `docs/migration/rust/parity/` and summarised here when they land.

Method for every run below: legacy image and Rust image (or Rust in-process test) driven by identical scripted inputs on throwaway infrastructure (own `--internal`
docker network, tmpfs, random credentials). No production container, network, volume, secret or traffic was involved. Nothing was built for these runs.

Classification vocabulary: **EXPECTED/APPROVED**, **INTENTIONAL SECURITY IMPROVEMENT**, **LEGACY DEFECT CORRECTED**, **UNEXPECTED REGRESSION**, **NOT YET VERIFIED**.
"Approved" means a signed answer exists in `OWNER_DECISIONS_REGISTER.md`; most D-I* rows there are still `_open_`, so below they are "documented, owner sign-off open".

## 1. Results that exist

| Service | Harness | Executed | Result |
|---|---|---|---|
| sticky-relay | `sticky-relay/tests/parity/run-system-parity.sh`, real Kafka, scripted sticky-svc | 2026-11-27, images `task-board/sticky-relay:63ecf26b` vs `-rust:3d28c0ce` | 26/26 checks identical (Kafka records, per-partition order, partitions, value field order, request shapes, log lines, `/healthz`, `/metrics` series and counters) |
| integrations-svc | `integrations-svc/tests/differential/run-differential.sh`: real Postgres + FORCE RLS, real Redis authz guard, real Kafka, TLS **mock** providers | 2026-11-27, `:63ecf26b` vs `-rust:3d28c0ce` | 16 scenarios, 215 steps, 210 identical, 5 registered differences covering 26 JSON paths, 0 unexpected, 28 DB sections compared (decrypted with the real legacy Cryptor); Kafka-outage, Redis-outage and graceful-shutdown scenarios included |
| sticky-svc | `sticky-svc/tests/differential/run-differential.sh`: HTTP contract matrix (routes + JWT claim cases) | 2026-11-27, `sticky-svc:63ecf26b` vs `-rust:3d28c0ce` | 17 PASS, 1 DIFF (`invalid_org`), see 2.2 |
| bliss-crypto (shared by every Rust service) | `crates/bliss-crypto/tests/interop/run-interop.sh` | 2026-11-27, image `task-board/auth-svc:3d28c0ce` | `crypto.py` byte-identical to the repo's; Rust decrypts Python's corpus; Python's production `Cryptor` verified 1,746 Rust-produced items, 0 mismatches |
| bliss-db migrations | `bliss-db/tests` against Postgres 17 | 2026-11-27 | all 170 legacy migration files apply; Rust ledger checksums equal Python's; racing replicas apply once |

Limits that must not be lost: integrations-svc parity is against **mock** Google/Microsoft/Slack providers, not real ones. The Rust images used were built from commit 3d28c0ce
and the legacy images are `63ecf26b`; Rust source in those six services has not changed since, but the images were not rebuilt for this run.

## 2. Differences found and their classification

### 2.1 integrations-svc: the 5 registered differences (26 JSON paths)

| Id | Behaviour | Legacy | Rust | Classification | Impact |
|---|---|---|---|---|---|
| D-I1 (2 rules) | non-UUID connection id on `DELETE /api/v1/integrations/{id}` and `DELETE .../app-credentials` | unhandled 500 (bad bind parameter; skips security-header middleware) | 404 `connection not found` | LEGACY DEFECT CORRECTED; owner sign-off `_open_` | a client sending garbage sees 404 not 500; no caller depends on the 500 |
| D-I2 | `Retry-After` header on 2xx (`/healthz`, `/readyz`) | present (slowapi) | only on 429 (plus `X-RateLimit-*`) | EXPECTED (framework detail); sign-off open | no client reads it on success |
| D-I5 | invalid `Content-Length` | uvicorn text/plain body | hyper empty body | EXPECTED (HTTP server layer); status identical (400) | none at the application contract |
| D-I4 | `/healthz`, `/readyz` while Redis is down | 500 (slowapi storage error not swallowed) | 200, fail-open like peer services | INTENTIONAL IMPROVEMENT (probes should not fail for a dependency the service does not need to serve); sign-off open | probe behaviour changes: a Redis outage no longer marks the pod unready |

Also recorded in the decision register, not produced by this harness: D-I6 `DATA_KEK_PROVIDER=kms` is refused at startup in Rust (`.env.prod` does not set that key, so production uses the default provider and is not affected); D-I7 invalid UUID claims 500 -> 401; D-I8 no OTel yet; D-I9 `auth.events` offset reset `earliest` vs `latest` for a brand-new group; D-I10 no webhook receiver exists in either.

### 2.2 sticky-svc: `invalid_org` (legacy 500, Rust 401 `missing claims`)

Investigation (static evidence plus the run; behaviour was **not** changed to improve the score):

* The probe case `invalid_org` sends `org_id=7` (an integer). The legacy image used for the run (`sticky-svc:63ecf26b`) predates commit ccc75ab8, which added
  `if not isinstance(sub, str) or not isinstance(org_id, str): raise 401 "missing claims"` to `services/sticky-svc/app/auth.py:129-130`. **Current repo HEAD Python
  would answer 401 for that exact case, so the recorded DIFF is an artifact of the older legacy image**, not a Rust divergence from the current legacy. This was
  established by reading source; it was not re-run, because re-running needs a legacy image built from HEAD and builds are prohibited.
* A different, still-real difference remains: a non-UUID **string** `org_id` (for example `"abc"`) passes both Python type guards and reaches Postgres as a bad bind
  parameter -> 500 in every legacy variant, while Rust parses the UUID at the handler and answers 401 `missing claims` (`sticky-svc/src/app.rs:532-538`). Same class as D-I7.
  Classification: **LEGACY DEFECT CORRECTED**, plus a minor security hardening (malformed identity claims are rejected before any query). Owner sign-off is open
  (`SERVICE_BY_SERVICE_FINDINGS.md` F-SS-01, REQUESTS.md question 4).
* Second known difference (F-SS-01): the patched legacy rejects a non-string claim before the authz guard; Rust runs the guard first, so a non-string `org_id` can yield a guard answer (401 stale / 403 / 503) instead of 401 `missing claims`. **NOT YET VERIFIED** by execution.
* Open follow-up: re-run `sticky-svc` differential against a legacy image built from HEAD (requires an image build; blocked by the no-build rule).

### 2.3 messaging-svc meeting presence (not a harness result; code review against the approved branch)

The Rust `mark_joined_from_sfu_at` refuses to let a stale or untimed webhook join re-open a closed participant or replace its session id. That matches the Go on branch
`meeting-reconciliation-review-2026-11-26` (dc0778a7) and its test `TestReconcile_StaleJoinAfterClosureCannotReplaceSessionOrReopen`; it is **not** in Prod-Sid's Go (59570c3c).
Both commits descend from 3d28c0ce and carry the same large meeting-reconciliation change; relative to each other they differ in exactly: (a) the stale/untimed guard above,
(b) `MarkJoinedFromSFU` (no event time) passing `time.Now()` instead of the zero time, (c) Prod-Sid additionally carries the media-quality telemetry (`calls_token.go`,
`metrics/calls.go`, `media_quality_contract.json`) that the branch lacks.
Review result: the guard (a) is preserved in Rust and was **not weakened**. Divergence (b) existed in Rust (its no-time wrapper passed `None`, i.e. "untimed", contradicting its own
doc comment); it was aligned to the branch (pass the current time). Only tests call that wrapper in Rust and in Go, so production behaviour is unaffected. Divergence (c):
Rust has the media-quality telemetry (ported with the Prod-Sid commit). Classification: Rust is aligned with the approved reconciliation behaviour; **Prod-Sid's Go is behind it**. Nothing was merged.

## 3. Not yet compared (no harness result exists)

auth-svc, billing-svc, task-svc, notification-svc, messaging-svc, ws-gateway, telemetry-svc, email-worker, doc-converter (harness exists, its run does an image build), graph-gw (port in progress).
Harnesses for billing-svc, notification-svc, task-svc, telemetry-svc and email-worker are being written by worktree agents; their results will be added here with every
difference classified. Until then these services have **no P-level evidence**.
