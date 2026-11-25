# Remaining implementation gaps

Source-level gaps only (validation work is in `NEXT_VALIDATION_PLAN.md`). "Blocked" = needs an owner decision, a new crate that cannot be hand-added to `Cargo.lock`, or a legacy artefact that does not exist. Everything else listed is plain unwritten work.

## A. Blocked by an open owner decision (see `OWNER_DECISIONS_REGISTER.md`)
| Entry | Gap | Decision |
|---|---|---|
| 2 billing-svc | DB-enforced tenant isolation (RLS, `org_id` on `credit_purchase_attempts`/`outbox`, system-scope policy, role split), billing rate limiting, signed internal assertion | D-01 |
| 4 email-worker | org attribution / RLS / retention for `email_consumed` and `mail_transport`; org-deletion behaviour | D-02a |
| 8 notification-svc | RLS; cross-org visibility; device-token reassignment; org-keyed notifications | D-02b |
| 7 messaging-svc (and desktop refresh) | any change to the token / refresh / crypto contract; messaging cutover sign-off; Go↔Rust↔Python crypto corpus | BW2-03 |
| 12 task-svc | `resolve_deadline` for RELATIVE+DAYS and FIXED_TIME; `recurrence.deadline` on create (501) | D-T1 |
| 13 telemetry-svc, 12 task-svc | non-UTC `ROLLUP_TIMEZONE` | D-T1 / D-C1 |
| 1, 6, 8, 11, 12, 13 | slowapi bucket compatibility, `X-RateLimit-*` headers, export fail-closed, per-route budgets | D-06 |
| 6 integrations-svc | the Rust default of each of D-I1..D-I10 (D-I6 KMS KEK is a hard startup refusal) | D-I1..D-I10, D-03 |
| 9 region-bridge | everything | region-bridge decision |
| supply chain | final `deny.toml` / `audit.sh` policy | D-08, D-09, D-C1 |
| all verifiers | JWT `aud` policy | open |

## B. Blocked by a missing crate (needs a dev host to regenerate/verify `Cargo.lock`)
| Crate / capability | Needed by | Effect today |
|---|---|---|
| `lettre` (SMTP/MIME) | email-worker | **RESOLVED 2026-11-25** (approved, added, compiled, loopback-tested; real TLS handshakes still to be exercised) |
| raster/font renderer | auth-svc `GET /auth/captcha` | **RESOLVED 2026-11-25** (route + renderer implemented, unit-tested; legibility/Redis validation pending) |
| `deunicode` (transliteration) | auth-svc org slugs | slugs ASCII-only |
| OpenTelemetry set (`opentelemetry`, `-sdk`, `-otlp`, `tracing-opentelemetry`) | every service | spans/OTLP export not ported; only `traceparent` propagation when `OTEL_EXPORTER_OTLP_ENDPOINT` is set |
| S3 client, LiveKit egress | messaging-svc | `MEDIA_BACKEND=s3`, `RECORDINGS_ENABLED` refused at boot |
| time-zone crate | task-svc / telemetry-svc | D-T1 |
| NATS JetStream client | region-bridge (if migrated) | n/a |
| Redis Cluster client (`bliss-redis`) | ws-gateway, delivery-svc, outbox-redrive | multi-node `REDIS_URL` refused at startup |

## C. Shared-crate requests not yet applied (all recorded in the services' `REQUESTS.md`)
* Applied this phase: `bliss-kafka` selectable partitioner (`Partitioner::{KafkaGoHash,Murmur2}`), `bliss-outbox-worker::KafkaPublisher::partitioner`, `bliss-redis::TlsOptions`/`open_with_tls`.
* Not applied: `bliss-http-metrics` request/response size summaries (service-local stopgaps in sticky-svc/integrations-svc); `bliss-observability` structlog layer (copied in two services); `bliss-kafka` consumer overrides (`max.poll.interval.ms`) and per-message producer result and consumer-lag query; `bliss-redis` publish/set-if-newer script/pipelines/INCR/EXPIRE/TTL/hash/EVAL/ZCOUNT/error kind (auth-svc has `redisx.rs`, email-worker uses `ZRANGEBYSCORE` as a stopgap); `bliss-outbox-worker` `Publish` receiving the row id (auth-svc has its own poller) and `OutboxTx::insert` able to write `org_id` (notification-svc writes its own SQL); `bliss-db` `Tx::rescope`, a session-lock connection, an unscoped/read-only multi-database pool, no-tenant scope; `bliss-crypto` Go-compatible advisory-lock hash option (`hashtextextended` vs `hashtext`); `bliss-stuck` periodic refresh; a shared HTTP-envelope/rate-limit crate (each service has its own limiter); merge telemetry/task validation modules.

## D. Unwritten source, per entry
* **1 auth-svc:** captcha image: implemented 2026-11-25, validation pending.
* **2 billing-svc:** none beyond D-01.
* **4 email-worker:** SMTP (crate); template byte goldens.
* **5, 3, 10:** none.
* **6 integrations-svc:** `/docs`, `/redoc`, `/openapi.json`.
* **7 messaging-svc:** see the messaging section of `INVENTORY_16_COMPLETION_MATRIX.md`.
* **11 sticky-svc:** `/docs/oauth2-redirect`.
* **12 task-svc:** deadline rules (D-T1).
* **13 telemetry-svc:** nothing in the legacy tree to port for the desktop sampler / ingest tokens (absent); org purge gap is legacy.
* **14 ws-gateway:** HTTP server timeouts, panic recoverer (cluster/OTel above).
* **15/16:** audit findings 19 (consumer eviction), 20 (refusal rule), 23 (in-flight gauge climb), accepted JSON-case differences.

## E. Legacy flaws deliberately preserved and flagged
Email DLQ deny-list leaks invitee email; non-UUID email `eventId` wedges a partition; swallowed email DLQ failure advances the offset; telemetry org purge omits three tables; billing FX/Razorpay failures escape as 500 and `POST /donations` returns 500 when the gateway is disabled; billing internal routes return 422 before 401; messaging bad `GET /inbox` cursor is 500.

## F. Production-host/repo reconciliation (not done)
The working copy is separate from `/home/blisswork/projects/Bliss-Work`; none of this phase's changes have been merged, committed or pushed. Transfer to the dev host and reconciliation with the production tree (which has uncommitted changes to `docker-compose.prod.yml`, `prune-event-tables.sh` and sticky-svc `auth.py`) needs explicit authorization.
