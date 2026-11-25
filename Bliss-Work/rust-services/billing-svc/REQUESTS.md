# billing-svc: requests to the lead

STATUS: everything in `billing-svc/` was written without a compiler; nothing was compiled, tested or executed.

## LOCK-EDITS

`billing-svc` is NOT a workspace member and has NO `Cargo.lock` entry. The lead must (1) add `"billing-svc"` to
`[workspace] members` and (2) add a `[[package]] name = "billing-svc"` entry. Every external crate below is already
in `Cargo.lock` (same names/versions/features as `sticky-svc` / `task-svc`); only the new package entry changes.

Dependencies of package `billing-svc` (direct):

* path crates: `bliss-auth`, `bliss-authz`, `bliss-config`, `bliss-db` (**feature `system-scope`**), `bliss-error`
  (feature `axum`), `bliss-http-metrics`, `bliss-internal-auth`, `bliss-kafka`, `bliss-observability`,
  `bliss-outbox-worker`, `bliss-redis`.
* external (already locked): `axum 0.8`, `form_urlencoded 1`, `hmac`, `metrics`, `metrics-exporter-prometheus 0.16`,
  `reqwest`, `serde`, `serde_json`, `sha2`, `sqlx`, `thiserror`, `tokio` (+`signal`), `tracing`,
  `tracing-subscriber 0.3` (`env-filter`, `json`), `uuid 1` (`v4`, `v7`, `serde`).

Relative to the pre-existing fragment manifest: ADDED `bliss-db`, `bliss-http-metrics`, `bliss-outbox-worker`,
`bliss-redis`, `form_urlencoded`, `metrics`, `metrics-exporter-prometheus`, `sqlx`, `tracing-subscriber`; REMOVED the
`[dev-dependencies]` `http-body-util` and `tower` (nothing uses them yet). Nothing else changed.

## SHARED-CRATE-REQUESTS

1. `bliss-db`: a way to hold a **session-scoped** advisory lock on a dedicated connection that is not part of a
   `Tx` (legacy `pg_try_advisory_lock` for `purchase_order:{id}` / `donation_order:{id}`). billing works around it
   with a transaction-scoped lock held by an open `Tx` (`store::OrderLock`, same key space, released by rollback);
   no change is required, but a native "dedicated lock connection" would match legacy 1:1.
2. `bliss-outbox-worker`: `OutboxTx::insert` / `claim` (in `bliss-outbox`) bind `serde_json::Value` / decode jsonb,
   which needs sqlx's `json` feature, while the workspace builds sqlx without it. billing's own insert
   (`store::outbox::enqueue`) casts text to jsonb and does not depend on it, but the shared worker's `claim` does:
   please confirm the lead's sqlx feature set compiles `bliss-outbox`.

## NEW-CRATES-NEEDED

None. (A `chrono`-free design is used throughout: `timeutil.rs`, `dec.rs`; D-C1 is untouched.)

## QUESTIONS

1. D-01 (all questions in the packet). Until answered billing keeps legacy behaviour and `store/` is the only
   place that changes (see the migration doc, "D-01 boundary").
2. `PrivilegedRolePolicy`: billing follows the siblings (warn in `TB_ENV=development`, otherwise refuse a
   superuser/BYPASSRLS role). Legacy did not check, and the billing STAGING compose stack connects as the Postgres
   bootstrap superuser, so the Rust candidate would refuse to start there. Is a non-superuser staging role
   acceptable (D-01 question 4d), or should billing carry an explicit, named development override?
3. Metrics: legacy billing exposed no HTTP RED metrics. `bliss_http_metrics::instrument` is wired (additive,
   observation only) so billing appears in the `http_requests_total` alerts; remove if not wanted.
4. Scheduling of `run-renewals` / `run-reconciliation`: legacy had no production unit for either; none is added.
