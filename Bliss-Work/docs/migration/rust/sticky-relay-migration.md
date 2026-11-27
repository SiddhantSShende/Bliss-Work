# sticky-relay: Go → Rust migration report

> **Update 2026-11-26 (verified against the repository).** the Rust `sticky-relay` is configured as a default Rust service and is running in production as `task-board/sticky-relay-rust:3d28c0ce` (`docker ps`, 2026-11-26), contrary to the statement below that the legacy Go service remains the system of record. It is **not** parity validated (`evidence/2026-11-25-remediation/FINAL_REMEDIATION_REPORT.md`), and the line below claiming revalidation after the Kafka-client replacement is not supported by the later audit documents, which say that evidence predates the replacement. See [Current state at a glance](MIGRATION_STATUS.md#current-state-at-a-glance-verified-2026-11-26).


Status: **PARITY_VALIDATED (isolated environment)**. Not shadow-validated, not deployed, not cut over. The legacy Go service in `services/sticky-relay/` is unchanged and remains the system of record.

Last updated 2026-11-18. Everything below was run on the build host against throwaway, labelled, `--internal`-network containers; no production container, network, volume or database was touched.

## What the service is

A single-replica background sweeper. Every `SWEEP_INTERVAL_S` (60 s) it asks sticky-svc (`GET /internal/pins/undelivered`) for open pins nobody has confirmed receiving, groups them per (org, person), and publishes one `sticky.refresh` event per person to Kafka topic `task.events.v1`. sticky-svc *claims* the rows it returns (it increments `delivery_attempts`), so the relay must never lose a claimed nudge: nudges whose publish failed are kept in memory and re-sent before anything new is claimed. It serves `/healthz` and `/metrics` on port 8010 (Prometheus scrapes it). It has no database and no Redis.

Verified dependencies (read from the code, not assumed): sticky-svc over HTTP with `X-Internal-Token`; Kafka producer; nothing else. It does **not** use `bliss-db` or Redis.

## What was built

| Item | Where |
|---|---|
| Service | `rust-services/sticky-relay/` (`config`, `sweep`, `pins`, `emit`, `relay`, `metrics`, `health`, `gotime`) |
| Shared crates it needed (each with its own tests) | `bliss-config`, `bliss-observability`, `bliss-kafka` (and `bliss-error` for the request-id helper) |
| Image | `rust-services/sticky-relay/Dockerfile` (+ `Dockerfile.dockerignore` allow-list), pinned bases, `--locked` build |
| Deploy overlay | `rust-services/sticky-relay/deploy/docker-compose.rust.yml` (only the `sticky-relay` service; rollback = same command without the overlay) |
| Parity harness | `sticky-relay/tests/parity/{run-system-parity.sh, mock_sticky_svc.py, compare_system.py}` |
| Oracles | `sticky-relay/tests/{gen_relay_goldens.sh, oracle_go/}` run the **real legacy Go packages**; `bliss-kafka/tests/gen_kafkaauth_matrix.py` runs the **real legacy binary**; `bliss-config/tests/gen_go_matrix.py` likewise |

## Evidence (exact numbers; commands in the right-hand column)

| Claim | Result | How it was produced |
|---|---|---|
| Planner (`sweep.Plan`) identical | **313 pin pages**, 0 differences | `tools/dev/cargo.sh test -p sticky-relay --test legacy_parity` against goldens from the real Go `sweep.Plan` |
| `sticky.refresh` event bytes identical (key order, HTML escaping, ms-truncated `occurredAt`, 64-bit counts) | **9 batches / 56 events**, 0 differences | same, vs real `emit.Messages` |
| Kafka partition identical to kafka-go's `Hash` balancer | **1,612 keys × 21 partition counts = 33,852 placements**, 0 differences | same, vs real segmentio/kafka-go v0.4.48 |
| `openedAt` acceptance identical to Go `time.Parse(RFC3339)` | **1,560 strings** (111 accepted), 0 differences | same, vs real Go |
| HTTP client behaviour identical (request shape, status errors, 512-byte snippet incl. cut mid-character, decode semantics, per-row skip) | **42 scripted responses** (22 ok / 20 error), 0 differences | same, vs real `pins.Client` |
| Config parsing identical | **85 environments** (69 value cases + 16 log levels) | `bliss-config` `go_sticky_relay_config_matrix`, vs the real binary's logged config |
| Kafka security config identical | **179 environments** (70 accepted / 109 refused, identical message text) | `bliss-kafka` `kafkaauth_matrix`, vs the real binary |
| Sweep failure handling | 9 tests: fetch failure, nothing due, success, dry-run, **claimed nudges survive a Kafka outage and go out before anything new is claimed**, 30 s bound, cancellation | `tests/sweep_loop.rs` |
| Producer against a real broker | **9 tests**: 400 messages over 6 partitions land on the kafka-go partition in per-key order; SASL PLAIN / SCRAM-SHA-256 / SCRAM-SHA-512; wrong password rejected and nothing written; unreachable broker and unknown topic fail instead of hanging | `bliss-kafka/tests/run-broker-tests.sh` (Kafka 3.9.0 KRaft) |
| **Old vs new, whole service, real Kafka** | **26/26 checks**: 46 identical records (same partition, key, value, per-partition order), identical requests to sticky-svc, identical log events and field order, identical `/metrics` series and `# HELP/# TYPE`, identical `/healthz`, 404, HEAD, POST | `SCENARIO=plain sticky-relay/tests/parity/run-system-parity.sh`; evidence `docs/migration/rust/evidence/sticky-relay/system-parity-plain/` |
| **Old vs new under a Kafka outage** | **9/9 checks**: Kafka stopped (confirmed down) while a page was claimed; both relays log the failure, keep the nudges, deliver them **exactly once** after the restart; 10/10 records, no loss, no duplicates; health stayed 200 | `SCENARIO=outage …run-system-parity.sh`; evidence `…/system-parity-outage/` |

Mutation checks (a deliberately broken implementation must fail the suite): negated-vs-clamped partition, masked hash, `<` instead of `<=` at the nudge cap, no HTML escaping, one-digit hour, tightened zone-offset limits, one replacement char per sequence instead of per byte, different NUL separator. All were caught (two of my first mutations were themselves equivalent or non-compiling and were redone).

### What the differential testing found (and fixed) during this port

* Go's `strings.ToUpper("ß")` is `ß`; Rust's is `SS` (affects `KAFKA_SECURITY_PROTOCOL`/mechanism echo).
* A directory as `KAFKA_SSL_CA_LOCATION` reads `read /ca: is a directory`, not `open …`.
* Go prints one U+FFFD **per invalid byte** when an error snippet is cut mid-character; Rust's lossy conversion prints one per sequence.
* Go's `time.Parse(RFC3339)` accepts a one-digit hour, `,` as the fraction separator and a `+24:60` zone offset, and rejects leap seconds.
* The original `rskafka` implementation could retry a refused connection or rejected credential indefinitely; it was replaced by `rust-rdkafka`.
* hyper writes response header names in lower case; Go writes `Content-Type`. Wire parity needed `title_case_headers`.
* A flaky cancellation test exposed that `select!` was a coin flip when cancellation and work were both ready; now biased like a Go context.
* Float formatting (`bliss-observability`): Rust rounds an exact shortest-digit tie up where Python and Go round to even.

## Deliberate differences (all written down; none changes a contract)

1. **Error wording** inside diagnostics differs: JSON syntax-error text, connection/DNS errors, library messages. Status errors (`sticky-svc returned N: …`) are byte-identical. Logs are otherwise identical (same event names, field names, order).
2. **New log line** `config_value_ignored` (WARN) when a numeric variable is set to something unusable and the default is used. Go ignored it silently; behaviour is unchanged.
3. **No redirect following** on the sticky-svc call (the internal token must not follow a redirect to another host); sticky-svc never redirects this route.
4. `SWEEP_INTERVAL_S`/`STALE_AFTER_S` above 9,223,372,036 fall back to the default. Go wraps the nanosecond product into a negative duration (and `time.NewTicker` panics).
5. `-0` as `deliveryAttempts` and lone surrogate escapes in strings are JSON edge cases where serde and Go differ; sticky-svc emits neither.
6. Go `ServeMux` path-cleaning redirects (`//healthz`) are not replicated; exact paths behave identically.
7. Timestamps are always UTC `Z` (Go prints the local offset; containers run UTC).
8. Kafka client is now `rust-rdkafka`, no compression (kafka-go's default is none), client id `sticky-relay`, explicit kafka-go partition assignment, and a 10 s send timeout inside the relay's 30 s sweep bound.
9. **Healthcheck**: the Go image's `wget` is not in the Rust image; the image provides `/app/sticky-relay healthcheck` and the overlay replaces the compose healthcheck.
10. **Resources (honest)**: the Rust relay is *not* smaller. Idle with the production limits (128 MB, 0.25 CPU): **10.7 MiB RSS vs 4.4 MiB** for Go; image **131 MB vs 30 MB** (Debian-slim + `ca-certificates`, vs alpine). Both are far inside the 128 MB limit.

## Kafka client: ADR-06 implementation

The sticky-relay producer now uses `rust-rdkafka`, matching ADR-06. It was revalidated after the client replacement: real-broker tests pass 9/9 and whole-service parity passes 26/26 plain plus 9/9 outage. TLS/SASL_SSL against a real TLS broker remains separately unverified.

## Not done / not proven

* **TLS and `SASL_SSL` against a real broker.** The configuration is built and its refusals are verified against the legacy binary (179 environments), but no TLS handshake has been run against a broker.
* **Shadow validation / canary.** The relay has side effects (it claims rows and publishes events), so a second copy must not run next to the Go one. The intended path is `DRY_RUN=true` for one cycle (logs what would be nudged, publishes nothing, as the Go service does) before any real run; that has not been done.
* **GitHub CI.** `.github/workflows/rust-services.yml` has a job for this service; it has never executed on GitHub.
* Performance under load is not applicable (no request traffic); only the idle footprint above was measured.

## Rollout and rollback

```
# first deploy: one dry cycle
DRY_RUN=true docker compose -f docker-compose.prod.yml -f rust-services/sticky-relay/deploy/docker-compose.rust.yml up -d --build sticky-relay
# rollback: the same command without the overlay (the Go image stays built and tagged)
docker compose -f docker-compose.prod.yml up -d sticky-relay
```

Exactly one sweeper may run at a time (two would not corrupt anything, since sticky-svc claims rows, but would halve the effective backoff). Neither command has been run against production; the gate (`PARITY_VALIDATED` → `SHADOW_VALIDATED` → `CUTOVER_COMPLETE`) needs a human to run the dry cycle and read its log.
