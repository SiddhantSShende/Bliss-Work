# Legacy differential parity: matrix and runbook

Written for: the owner who must decide cutover, and the engineer running the differentials on an isolated host.
Status as of 2026-11-25: **no service is PARITY VALIDATED by this remediation.** No legacy image was run (the only Docker daemon is the production one, which is excluded).
Evidence below is of three kinds only: **UNIT** (a Rust test against a documented or locally-executed legacy rule), **NOT COMPARED** (no evidence), **BLOCKED** (needs infrastructure that was not available).

## 1. Intentional deviations from legacy (NOT regressions; every differential must expect them)

| ID | Service | Legacy behaviour | Rust behaviour | Why | Evidence | Approval |
|---|---|---|---|---|---|---|
| SEC-1 | email-worker (worker DLQ, `source: "invite"`) | `_to_dlq` copied the whole event minus the secret-URL fields to Kafka, including `email`, and the raw SMTP failure text (which usually quotes the recipient) as `reason`. The Kafka topic has no ACLs | drops every field whose name ends in `email` (`email`, `ownerEmail`, `recipientEmail`, any case), redacts e-mail addresses (`<email>`) in `reason` and in every remaining string value at any depth, adds `"schema": 2`. Envelope keys `reason`/`source`/`event` and ids (`eventId`, `type`, org/user ids) unchanged | PII minimisation; correlation and replay need only `eventId`/`type`, the recipient and secrets are re-read from the outbox row / auth-svc | unit tests in `dlq.rs` (3) and `testkit.rs` (privacy + log capture); legacy-vs-new envelope shape test | owner instruction 2026-11-25 ("Fix the email-worker DLQ email-address exposure"), resolves Q-LEGACY-FLAWS for this flaw |
| SEC-2 | email-worker SMTP | `aiosmtplib.send`: credentials are sent even when the server does not offer STARTTLS (opportunistic mode), i.e. cleartext AUTH | when `SMTP_USERNAME` is set and the port is not 465, STARTTLS is **required**; a server without it is refused and no `AUTH` line or password is sent | cleartext credential exposure | loopback test `credentials_are_never_sent_to_a_server_that_does_not_offer_starttls`; `tls_mode` table test | within the owner's SMTP instruction; operational impact: a deployment that authenticates to a server without STARTTLS must fix the server or use 465 |

Not deviations (mechanism differs, observable outcome equal): Kafka TLS floor (Go: `MinVersion: TLS12`; Rust: bundled OpenSSL 3.6.3 refuses TLS 1.0/1.1, proven with the real client against a pinned-version server) and explicit cert/hostname verification (same as the library defaults).
Rust-only defects fixed (no legacy counterpart): `ws-gateway` SIGTERM handling, `bliss-kafka` invalid TLS property, DEL-escape in `python_json_sorted` (that one IS a parity fix: CPython escapes `0x7f`).

## 2. Parity matrix by surface

| Surface | Legacy contract (source) | Rust implementation | Evidence today | Status | To complete |
|---|---|---|---|---|---|
| HTTP routes | each legacy service's route table (FastAPI routers / Go mux); `GET /auth/captcha` in `routes/captcha.py` | `routes/mod.rs` registers only implemented routes (unknown path -> 404 envelope); `/auth/captcha` registered 2026-11-25 | none automated | NOT COMPARED | enumerate legacy routes from OpenAPI (`/openapi.json` of each FastAPI image) and Go routers, replay one request per route against both images; diff status + body |
| Request validation | pydantic v2 422 envelopes; Go field errors | `Fields`/`FieldIssue` (auth-svc), per-service validators | unit tests per service; `replaces` > 64 -> 422 unit-tested | NOT COMPARED (unit only) | fuzz/golden corpus of invalid bodies through both images, diff the 422 `detail` arrays |
| Response schemas | pydantic DTOs (e.g. `CaptchaChallengeDTO`: `captchaId`, `captchaImage`, `expiresIn`) | `serde_json` `json!` bodies | `body_has_exactly_the_legacy_dto_fields_in_order` (captcha) and similar unit tests; integrations 215-step differential (previous session, mock providers only; must be re-run on the current revision) | UNIT / partial | run the per-service differentials of section 4 |
| JSON serialization | CPython `json.dumps` (`ensure_ascii=True`, `sort_keys`, separators); Go `json.Marshal` (HTML-escape `<>&`, U+2028/9) | `python_json_sorted` (telemetry), `gojson::marshal` (messaging), `pyjson` (auth/integrations) | **CPython differential executed** (12 hard cases incl. DEL, U+2028/9, astral, controls; found and fixed the DEL bug); Go escaping asserted from documented `encoding/json` rules **(Go not installed here: not executed against Go)** | PASS for CPython cases / UNIT for Go | run a Go-generated corpus (`go run` on the legacy tree) through `gojson`; extend CPython corpus to `pyjson` and the task-svc request fingerprint (hash input: byte-exactness across a mixed fleet) |
| Error handling | status + envelope per service (`{"error":{"code","message","requestId"}}` for Go; `detail` for FastAPI) | `ApiErr`/`ApiError` | unit tests; captcha failures all return one 400 `invalid or expired captcha` | UNIT | differential on error paths (404, 405, 413, 422, 429, 5xx masking) |
| Authentication | JWT (Ed25519) verify, JWKS, refresh rotation/reuse, MFA, internal token | `bliss-auth`, `bliss-internal-auth`, auth-svc | `bliss-auth` live test needs real Redis (BLOCKED); interop with Python crypto needs the legacy auth image (BLOCKED) | BLOCKED | run scripts 4 and 6 of the integration runbook, then token forgery/replay matrix against both |
| Authorization | tenant RLS, `authz` Redis propagation, 503 `AUTHZ_PROPAGATION_PENDING` | `bliss-authz`, RLS via `bliss-db` | `bliss-authz` live tests BLOCKED (Redis) | BLOCKED | scripts 1 and 3; authz publish -> every Rust verifier |
| Pagination | cursor/limit rules per list endpoint | per-service | unit tests | NOT COMPARED | differential with page-boundary and malformed-cursor cases |
| Cursor encoding | telemetry `cursor.py`: base64url, strict alphabet, **re-encode canonical check**, `ts|id` with offset, UUID id | `decode_cursor` (strict engine + the same rules) | unit test with a 62-byte payload (non-canonical trailing bits rejected), earlier 69-byte fixture corrected | UNIT | feed identical valid/invalid cursors to both images |
| Kafka messages | partitioner per producer (murmur2 for Python/aiokafka producers: task, auth, billing, sticky, integrations, email DLQ; FNV for Go: sticky-relay, notification, messaging, delivery park); header/key/value shapes | `bliss-kafka` `Partitioner::{Murmur2, KafkaGoHash}` | murmur2 unit vectors pass; **no real-broker or real-`aiokafka` comparison** | UNIT / BLOCKED | integration script 5 + a topic with >= 12 partitions; same keys through the legacy producer and the Rust producer; compare partition per key |
| WebSocket behaviour | Go gateway frames, ack/retry, presence windows (120 s / 70 s), cross-node push | `ws-gateway` | unit tests (`retry_delay` boundary matrix, SIGTERM); Redis suites BLOCKED | BLOCKED | multi-node run against the Go gateway image; outbox byte equality; Redis outage > 5 min eviction |
| Email delivery | `aiosmtplib` + `email.message.EmailMessage`: envelope, headers, multipart, attachments, List-Unsubscribe, 20 s timeout | `lettre_transport.rs` | loopback SMTP tests (envelope, plaintext, 5xx classification, refused connection); **MIME bytes not compared with Python; no Jinja template goldens; no TLS handshake test** | UNIT | Mailpit (STARTTLS) end-to-end with both workers; Jinja goldens for every template; header/MIME diff |
| DLQ handling | `email-worker-dlq` (invite envelope deny-list; relay envelope allow-list) | `dlq.rs` | relay envelope: unit tests unchanged; invite envelope: **intentional deviation SEC-1** | UNIT + deviation | read back both generations from a real topic; replay by `eventId` |
| CAPTCHA lifecycle | `captcha_service.py`: CSPRNG value from the 36-char alphabet, SHA-256 stored, TTL, attempt cap, atomic validate-and-consume, `replaces`, exempt platforms, `CAPTCHA_ENABLED` | `captcha.rs`, `captcha_image.rs`, `routes/captcha.rs` | 21 unit tests (single use, case-sensitive, attempts, expiry, replay, refresh, exempt, disabled, alphabet) with the in-process store; 6 samples reviewed visually | UNIT | Redis-backed store + Lua script against real Redis; run the legacy `tests/test_captcha_service.py` and `test_login_registration_captcha_gate.py` scenarios against both images; compare PNG properties (300x90 RGB, size distribution), **not pixels** (every draw is random); human/OCR legibility review |

## 3. Per-service status

| Service | Legacy | Harness in repo | Evidence | Parity status |
|---|---|---|---|---|
| auth-svc | Python (FastAPI) | none | unit; CAPTCHA route new | NOT COMPARED |
| billing-svc | Python | none | unit; Postgres suite BLOCKED | NOT COMPARED |
| doc-converter | Python (per its parity scripts) | `tests/parity/run-parity.sh`, `run-python-suite.sh` | earlier labels PARITY_VALIDATED are **stale** (not tied to a revision hash) | BLOCKED (re-earn) |
| email-worker | Python | none | unit + loopback SMTP | NOT COMPARED; SEC-1/SEC-2 expected |
| integrations-svc | Python | `tests/differential/run-differential.sh` (215 steps) | previous run 0 unexpected differences, mock providers only; code changed since | BLOCKED (re-run on current revision, then real sandboxes) |
| messaging-svc | Go 1.26 | none | unit only; **no DB tests exist**; BW2-03 crypto corpus not run | NOT COMPARED |
| notification-svc | Go 1.26 | none | unit; Postgres suite BLOCKED | NOT COMPARED |
| sticky-relay | Go 1.26 | `tests/parity/run-system-parity.sh` | earlier label stale | BLOCKED (re-run on current Kafka client) |
| sticky-svc | Python | `tests/differential/run-differential.sh` | HTTP contract matrix, not re-run | BLOCKED |
| task-svc | Python | none | unit; Postgres suite BLOCKED | NOT COMPARED |
| telemetry-svc | Python | none | unit + CPython JSON differential | NOT COMPARED |
| ws-gateway (+delivery-svc, outbox-redrive) | Go 1.26 | none | unit; Redis suite BLOCKED | NOT COMPARED |
| region-bridge, graph-gw | Go / unknown | n/a | not migrated (`NOT_IMPLEMENTED` / `RETAINED_NON_RUST`) | out of scope |

## 4. Legacy images and versions needed

All legacy images are built from git commit **`63ecf26b`** (the tag the existing scripts expect): `task-board/auth-svc`, `task-board/billing-svc`, `task-board/doc-converter`, `task-board/email-worker`,
`task-board/integrations-svc`, `task-board/messaging-svc`, `task-board/notification-svc`, `task-board/sticky-relay`, `task-board/sticky-svc`, `task-board/task-svc`, `task-board/telemetry-svc`, `task-board/ws-gateway`
(`:63ecf26b`). Infrastructure images: `postgres:17-alpine`, `redis:7-alpine`, `apache/kafka:3.9.0`, `python:3.13-slim`, plus `axllent/mailpit` (not yet used by any script) and a Python image with `aiokafka`
for the partitioner comparison. Rust images are built per `DOCKER_BUILD_RUNBOOK.md` from the same working copy.
Isolation, ports and cleanup: `INTEGRATION_TEST_RUNBOOK.md`.

## 5. How to classify a difference

1. **Intentional deviation**: listed in section 1; the differential asserts the *new* behaviour explicitly (e.g. no address in the DLQ envelope; no `AUTH` before STARTTLS) rather than ignoring the field.
2. **Accepted difference**: not security-motivated (e.g. random CAPTCHA pixels, timestamps, ids): written down with the reason and approved by the owner before it is normalised away.
3. **Unexplained difference**: a failure. Fix the Rust side (or, if the legacy behaviour is a confirmed defect, record it as a new deviation with approval).

A service reaches **PARITY VALIDATED** only when every surface in section 2 that applies to it has an executed comparison with zero unexplained differences, against the images in section 4, on the current revision with source hashes recorded.
