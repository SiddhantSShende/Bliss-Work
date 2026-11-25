# task-svc requests to the lead

## LOCK-EDITS

None in this pass: no dependency name was added to or removed from `task-svc/Cargo.toml`. (Earlier source-only passes hand-edited the
`task-svc` lock entry for `base64`, `reqwest`, `bliss-internal-auth`, `bliss-kafka`, `bliss-outbox-worker`, `sha2`; the first real `--locked`
build must confirm them.) This pass only uses crates already in the manifest: `tokio` (`time`, `task_local!`), `tracing-subscriber` (`EnvFilter`),
`bliss-kafka` (`partitioner::Partitioner::Murmur2`), `bliss-redis`, `thiserror`.

## SHARED-CRATE-REQUESTS

1. A shared rate-limit crate (suggested `bliss-ratelimit`): sticky-svc, integrations-svc and task-svc now each carry a copy of the fixed-window Redis `INCR`
   limiter (`middleware.rs` here adds per-route budgets). One crate with the key rule (`user:` else hop-skipped `ip:`), the 429 body, `Retry-After`, `X-RateLimit-*`,
   fail-open and the in-process fallback would remove the copies and give D-06 one place to change.
2. A shared request-id / security-headers / body-size / CORS middleware set for the Python-compatible services (identical copies in sticky-svc and task-svc).
3. `bliss-kafka` `stuck::StuckTracker` lifecycle verified against the brief: one tracker per consumer task created outside the reconnect loop, `on_shutdown()` only on deliberate stop (task-svc `consumer.rs`); no change requested.

## NEW-CRATES-NEEDED

* Pending owner decision D-T1: one time-zone crate (`jiff` or `chrono-tz`, or the PostgreSQL option) implementing `deadline_rules::TimeZoneResolver`
  (3 methods; the `fold=0` contract is in that file's docs). Needs the supply-chain approval and `deny.toml`/`audit.sh` updates.
* Pending owner decision D-C1: if the owner wants `calendar.rs` replaced by a crate, `chrono` (already in the lock for telemetry-svc and integrations-svc) or `time`/`jiff`.

## QUESTIONS

1. D-06: is a route with its own slowapi decorator (`/tasks/export`, hide/unhide) ALSO charged against the 600/minute default? Implemented as "no" (`middleware::limit_for`).
2. Confirm the legacy runtime zone is UTC (naive `from`/`to` export bounds are read as UTC, as asyncpg encoded them).
3. D-T1: confirm production schedules with `DAYS`/`FIXED_TIME` deadline rules exist (they stay parked in Rust until a resolver is configured); and the production `ROLLUP_TIMEZONE` for telemetry-svc.
4. `DATA_KEK_PROVIDER=kms` / Vault Transit is refused at startup by the Rust service (not ported). Is production on `dev`?
5. Should `DATA_DEK_CACHE_TTL_SECONDS` be honoured (needs `bliss-crypto` to accept a TTL from config; the crate default is used)?
