# INVENTORY_16_AUDIT_MATRIX

Independent audit matrix, 2026-11-24. Legend: **M** = matches legacy on reading source · **P** = partial · **G** = gap · **NV** = not verified (needs isolated validation) · **n/a** = legacy has none. "Build evidence" is always *none for the current tree* unless stated; the workspace lock is corrupt (F-X-01) so every row inherits "cannot build `--locked`". Detail and `path:line` evidence: `SERVICE_BY_SERVICE_FINDINGS.md`.

`W` = `/home/blisswork/work/rust-migration-wc/Bliss-Work`. LOC = Rust `.rs` lines.

## A. Overview

| # | Entry | Legacy | Rust (LOC) | Workspace member | Final classification |
|---|---|---|---|---|---|
| 1 | auth-svc | Python `services/auth-svc` (21.4k app lines, 108 routes, 33 migrations, 7 CLIs) | `rust-services/auth-svc` (17.0k) | yes | **PARTIALLY_IMPLEMENTED** |
| 2 | billing-svc | Python (10.7k incl. tests; 24 routes, 10 migrations) | `billing-svc` (8.6k) | yes | **FULLY_IMPLEMENTED_UNVALIDATED** |
| 3 | doc-converter | Python stdlib `http.server` | `doc-converter` (3.2k) | yes | **TESTED_PARITY_PENDING** |
| 4 | email-worker | Python Kafka consumer, no HTTP | `email-worker` (6.5k) | yes | **IMPLEMENTATION_BLOCKED** |
| 5 | graph-gw | Node/TS (1.9k; 2 read-only queries) | none by design | no (correct) | **RETAINED_NON_RUST** |
| 6 | integrations-svc | Python (9 business routes + outbox/refresh/org-consumer) | `integrations-svc` (11.0k) | yes | **PARTIALLY_IMPLEMENTED** |
| 7 | messaging-svc | Go (77k incl. 102 DB test files; 141 route entries) | `messaging-svc` (26.2k, 5 bins) | yes | **PARTIALLY_IMPLEMENTED** |
| 8 | notification-svc | Go (11 routes) | `notification-svc` (5.0k) | yes | **FULLY_IMPLEMENTED_UNVALIDATED** |
| 9 | region-bridge | Go (2.8k, NATS JetStream ↔ Kafka) | none | no | **NOT_IMPLEMENTED** (blocked by owner decision; not retirement-pending) |
| 10 | sticky-relay | Go (0.9k) | `sticky-relay` (2.3k) | yes | **TESTED_PARITY_PENDING** |
| 11 | sticky-svc | Python (4.4k) | `sticky-svc` (4.0k) | yes | **FULLY_IMPLEMENTED_UNVALIDATED** |
| 12 | task-svc | Python (20.5k; 38 routes) | `task-svc` (16.5k) | yes | **PARTIALLY_IMPLEMENTED** |
| 13 | telemetry-svc | Python (14.3k; 10 API + 3 ops routes) | `telemetry-svc` (13.3k) | yes | **FULLY_IMPLEMENTED_UNVALIDATED** |
| 14 | ws-gateway | Go (23.3k) | `ws-gateway` (13.5k incl. 3 bins) | yes | **PARTIALLY_IMPLEMENTED** |
| 15 | delivery-svc | Go `cmd/delivery-svc` | `ws-gateway/src/bin/delivery-svc.rs` + `route_consumer.rs`, `park.rs`, `router.rs`, `fanout.rs` | via ws-gateway | **FULLY_IMPLEMENTED_UNVALIDATED** |
| 16 | outbox-redrive | Go `cmd/outbox-redrive` | `ws-gateway/src/bin/outbox-redrive.rs` + `park.rs`, `redrive.rs` | via ws-gateway | **FULLY_IMPLEMENTED_UNVALIDATED** |

Shared: 13 crates (16.2k) + 4 tools (3.6k); 29 members confirmed (`rust-services/Cargo.toml`).

## B. Parity dimensions (source-reading verdicts)

| # | Functional | Security | Database | Kafka | Redis | Workers/jobs | External integrations |
|---|---|---|---|---|---|---|---|
| 1 auth | P — 107/108 routes; **captcha route absent** | P→M — verify order/strings, reuse detection, lockout, TOTP, argon2 params read as matching; unbounded Argon2 concurrency; legacy weaknesses kept | P — RLS GUC kept; startup FORCE-RLS check new; migration runner omits `bypass_rls` prepend (3 migrations affected) | P/NV — murmur2 (matches aiokafka default); blocking metadata fetch per publish; no traceparent | M — keys/TTL/Lua/channels identical; default limiter not bucket-compatible (D-06) | M (source) — 5 loops + 7 CLIs + 2 extra; **ops scripts/healthcheck still Python; no deploy overlay** | P — AEIV/doc-converter/Prom ported, none executed |
| 2 billing | M (source) — 24/24; one 405-vs-fallthrough nuance | P — webhook HMAC sound; **no RLS (D-01)**; no limiter; internal token service-wide | P — SQL unchanged; txn advisory locks (idle-in-txn over Razorpay call) | M/NV — murmur2, lock key same | M — authz guard only | M — outbox, `run-renewals`, `run-reconciliation` | P — Razorpay/FX written; mock tests none |
| 3 doc-converter | M — evidence-backed historically | M — sandbox/limits tested historically | n/a | n/a | n/a | n/a | n/a |
| 4 email-worker | P — all consumers written | P — legacy flaws kept (DLQ leaks email; wedge on non-UUID id) | P — statements unchanged; no RLS (D-02a) | P — 3-state claim/DLQ; async commits | M — presence ZRANGEBYSCORE | M | **G — no SMTP; refuses to start** |
| 5 graph-gw | n/a (retained) | n/a | n/a | n/a | n/a | n/a | upstream `/auth/users`, `/inbox/peers` present in Rust with matching keys (source only) |
| 6 integrations | P — 9 routes M; non-prod `/docs` 404 | P — token encryption via `bliss-crypto`; extra hardening in MS chat id | P — tenant scope; callback state in system scope | P — murmur2; consumer reconnect/offset-reset constants (D-I9) | P — D-06 | M (source) — same constants | **P — KMS refused (D-I6, but `VaultTransitKekProvider` exists in `bliss-crypto`)**; providers mock-tested only |
| 7 messaging | **P — 137/141 routes; series 501; 4 recording routes absent** | P — JWT lib different; fleet limiter absent; blanket system scope; 2-txn deviation | P — schema reused; runner semantics differ; `hashtext` vs `hashtextextended` | P — FNV correct; **no per-row rejection handling (one row stalls topic)**; no lag gauge | P — `rl:*` not ported; first URL only | P — sweepers faithful; top-up skipped | **G — LiveKit Egress, S3 absent**; LiveKit token/webhook M |
| 8 notification | M (source) — 11/11 | P — D-02b cross-org + token reassignment preserved; auth stricter | P — no RLS (D-02b) | P — in-process seek-back vs legacy restart; FNV correct | M | M | M (source) — FCM v1; `ring` RSA API from memory |
| 9 region-bridge | G | G | G | G | G | G | G (no NATS crate in lock) |
| 10 sticky-relay | M (historical evidence) | M | n/a | M — FNV vs Go oracle 33,852 placements (pre-rdkafka) | n/a | M | n/a |
| 11 sticky-svc | M (source) | P — D-06 | P | M/NV — murmur2; W3C `traceparent` fix verified in `trace.rs` | M | M | n/a |
| 12 task | **P — 38/38 routes; `recurrence.deadline` 501** | P — org purge leaves `outbox` plaintext rows (legacy flaw); limiter added vs decision doc | P | M/NV — murmur2; CachedAuth single verify verified | P — D-06 | **P — deadline occurrences with DAYS/FIXED_TIME silently dropped after 1 h** | P — KMS refused |
| 13 telemetry | M (source) — 10+3 | P — org purge omits 3 tables (legacy gap kept) | M — startup check fixed in WC (frozen snapshot still has bug) | n/a (consumer only) | P — D-06 | M | n/a |
| 14 ws-gateway | P — gateway side written; gaps below | P — `/presence/query` cross-org oracle & token-in-query (legacy kept); peer push signed | n/a | M — FNV | P — **no cluster client**; refuses multi-URL | M (source) | n/a |
| 15 delivery | M (source) — 19 "fixed" claims all hold; 6 open + 1 accepted + 1 inherited | M | n/a | M — FNV; blocking parker | P — **ignores `REDIS_CA_CERT`/`REDIS_TLS_SKIP_VERIFY`**, `REDIS_CLUSTER_URLS` residue in gateway bin | M | n/a |
| 16 redrive | M — empty-entry protection verified (`park::decode` rejects bad base64 before any write) | M | n/a | n/a (consumer) | P — TLS env ignored | M | n/a |

## C. Build, tests, gaps, decisions

| # | Build evidence (current tree) | Test evidence | Key known gaps | Owner decisions |
|---|---|---|---|---|
| 1 | none; static: lock corrupt; 2 unused deps; stale headers | 98 unit tests never run; no integration/DB/redis/kafka/http/differential; no `tests/` | captcha; ops wiring; Argon2 bound; migration runner `bypass_rls`; `Content-Length`-less 1–2 MiB body | D-06, D-04, D-07, BW2-03, JWT aud, D-10, Q-CAPTCHA, Q-DBPOOL |
| 2 | none; healthcheck/`REQUESTS` stale | 50 unit + 5 `#[ignore]` PG; legacy ~175 tests unmirrored | D-01 RLS; superuser refusal blocks staging; Python-shaped ops | **D-01**, Q-BILLING-ROLE |
| 3 | last built 2026-11-17 (image); current lock can't build | 45 unit + 10 integration + sandbox + parity executed 2026-11-17; **no hashes bound** | none behavioural; zip acceptance corpus | — |
| 4 | **cannot compile under `--all-features`** (`lettre` undeclared) | 77 unit (fakes), 4 PG ignored | SMTP; template goldens; legacy flaws | **D-02a**, Q-LETTRE, Q-LEGACY-FLAWS |
| 5 | n/a | n/a | unsigned approval | Q-GRAPHGW |
| 6 | none for edits; 8 files changed after last evidence | differential 16 scenarios/215 steps, 0 unexpected, mock providers, pre-edit | KMS; `/docs`; OTel; real providers | D-I1..D-I10, D-06, D-C1, D-03 |
| 7 | none; Dockerfile "never built"; image lacks `wget` | 165 unit; **0 DB tests** (legacy 102) | series/recordings/S3; limiter; outbox rejection handling; memory buffering | BW2-03, D-T1, D-C1, Q-S3, Q-RLS-WIDEN, Q-BACKFILL |
| 8 | none; `ring` API from memory | 41 unit + 7 PG ignored | OTel, recoverer, ReadHeaderTimeout; Go UUIDv5 vector | **D-02b**, D-06 |
| 9 | n/a | n/a | whole entry | **region-bridge** |
| 10 | built 2026-11-18 (pre-rdkafka); current `bliss-kafka` uncompiled | plain 26/26, outage 9/9 (11-18) | rerun on rdkafka; IDEMPOTENT_WRITE ACL | Q-PART |
| 11 | none; 7/8 src files changed after freeze | 27 unit; no evidence dir (doc gate tables DOC-ONLY) | OTel; `/docs/oauth2-redirect`; auth.py question mis-stated | D-06, Q-STICKY-AUTH |
| 12 | none | 133 tests, 35 ignored; none run | deadlines; resolver; export/analytics unverified; purge leaves outbox | **D-T1**, D-06, D-C1 |
| 13 | none; `audit.sh` red | 126 tests, 22 ignored; none run | non-UTC rollup refused; org purge omission | D-06, D-C1/D-T1, Q-TELEM (resolved: removed from legacy) |
| 14 | none; image has no HEALTHCHECK/EXPOSE/overlay; refuses `TB_ENV=production` | 213 tests; none run | SIGTERM; timeouts; recoverer; OTel; cluster; 1013 close | — (cutover gate) |
| 15 | none | in 213 above | 6 open audit findings; TLS env | — |
| 16 | none | in 213 above | `-apply=true` form; SIGTERM; TLS env | — |

Classification rule applied: any missing route/worker/integration, 501/refusal, placeholder, or known legacy gap prevents `FULLY_IMPLEMENTED_UNVALIDATED`; `PARITY_VALIDATED` requires revision-bound evidence (none exists, so 0 entries qualify); `COMPILED_UNTESTED` requires a compile log of the current tree (none exists).
