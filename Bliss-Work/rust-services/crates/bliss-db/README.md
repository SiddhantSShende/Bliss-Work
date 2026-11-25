# bliss-db

Postgres access where **tenant isolation fails closed**, following the conventions of the Python and Go services.

```rust
let db = Db::connect(&DbConfig::new("task-svc", url)).await?;     // refuses a role that bypasses RLS
db.require_forced_rls(&["tasks", "org_keys"]).await?;             // ENABLE + FORCE, per table

db.with_tenant(org, async |tx| {                                  // commit on Ok, rollback on Err/panic/cancel
    sqlx::query("SELECT ...").fetch_all(tx.conn()).await.map_err(DbError::from)
}).await?;
```

## Guarantees

* **The tenant GUC is the transaction's first statement**: `SELECT set_config('app.org_id', $1, true)` — transaction-local, so it is discarded at commit *and* rollback and cannot leak through a pooled connection. (Messaging's call tables additionally bind `app.user_id` in the same statement: `Tenant::with_caller`.)
* **There is no way to reach the pool without a scope.** `Db` exposes no pool; every query goes through a `Tx` that was scoped before the caller saw it. IDs are typed (`OrgId`/`UserId`), so a malformed value is rejected here rather than inside a policy's `::uuid` cast.
* **The database still fails closed by itself**: with no context, the production policy (`org_id = NULLIF(current_setting('app.org_id', true), '')::uuid`) matches no rows, and `WITH CHECK` refuses unscoped and cross-tenant writes (`DbError::RlsViolation`).
* **No privileged bypass.** A role that is a superuser or has `BYPASSRLS` is refused at connect (`PrivilegedRolePolicy::Refuse`, the default; `Warn` is an explicit, logged opt-out for local development).
* **The only escape hatch is the policy's own `app.bypass_rls` switch** that cross-org workers and pre-org auth flows already use (129 call sites in the legacy services). It sits behind the off-by-default **`system-scope`** Cargo feature, takes a closed `SystemPurpose` (never a string, never request-derived), and is counted (`db_system_scope_total{purpose}`). A service has to enable the feature in its own `Cargo.toml` to use it.
* **Errors are value-free**: `DbError` carries only a fixed message, a constraint name or a SQLSTATE — never a bound value, a statement, a URL or a server `DETAIL` (the legacy `hide_parameters=True`).

## Conventions preserved

Defaults match every Python service: 10 connections (`pool_size 5 + max_overflow 5`), `max_lifetime` 30 min (`pool_recycle`), `test_before_acquire` (`pool_pre_ping`), 30 s acquire timeout, server `statement_timeout=30000`; TLS from the URL (`sslmode=verify-full&sslrootcert=…`) with the system trust store. Metrics: `db_pool_checked_out`, `db_pool_idle`, `db_pool_max_capacity`, `db_pool_acquire_duration_seconds`, `db_pool_acquire_timeouts_total` (`service`, `pool` labels).

**`migrate::run` is a port of the Python startup runner** so Python and Rust replicas share one ledger: every `*.sql` in lexical order, one transaction, `pg_advisory_xact_lock(hashtext('taskboard:migrations')::bigint)` first, `schema_migrations(filename, checksum, applied_at)`, the checksum taken over the text as Python's `read_text` yields it (universal newlines), a changed file re-runs with a warning, and any failure rolls the whole run back.

## How it is verified

Against a real Postgres (throwaway `postgres:17-alpine`, internal network, tmpfs data, random passwords, non-superuser service role) with the **production policy copied verbatim**: no-context reads return nothing; cross-tenant INSERT/UPDATE/DELETE are refused or touch nothing; after commit, rollback, drop, error, panic and a *cancelled in-flight statement* the reused connection carries no tenant identity; 48 tasks × 25 transactions on a 3-connection pool never observe another tenant; hooks fire with the right outcome; superuser and `BYPASSRLS` roles are refused. **Mutation-checked:** making the GUC session-scoped (`is_local = false`) makes the leak tests fail.

The runner applies **all 111 real migrations of the 7 Python services** to empty databases as the unprivileged role; every ledger checksum equals Python's (and Rust's checksum equals Python's for all 160 files in the repo); a second run is a no-op; and every table that has a policy has RLS both enabled and forced. (That run also confirms from the actual DDL that `billing-svc` and `email-worker` define **no** RLS policies — owner decisions D-01/D-02.)

```bash
tools/dev/cargo.sh test -p bliss-db                                   # 12 unit/checksum tests, no database
crates/bliss-db/tests/run-db-tests.sh                                 # + 20 database tests here (13 RLS, 7 migration) and 8 in bliss-crypto
```

## Not covered / limits

TLS to Postgres is configured and parsed but not exercised against a TLS-enabled server; PgBouncer transaction pooling is supported only with `statement_cache_capacity = 0`; `LISTEN/NOTIFY`, read replicas and the Go services' pgx-specific settings are not ported.
