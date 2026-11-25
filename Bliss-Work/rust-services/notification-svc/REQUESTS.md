# notification-svc: requests to the lead

STATUS: everything in this package was written without a compiler; nothing was compiled or executed.

New workspace member to list in `rust-services/Cargo.toml`: **`notification-svc`**.

## LOCK-EDITS

Package `notification-svc` (new). Path dependencies on shared crates: `bliss-auth`, `bliss-authz`,
`bliss-config`, `bliss-db` (feature `system-scope`), `bliss-http-metrics`, `bliss-kafka`,
`bliss-observability`, `bliss-outbox-worker`, `bliss-redis`.

External crates (all already in `Cargo.lock`; the lead adds the `notification-svc` dependency edges):

| Dependency | Requirement | Note |
|---|---|---|
| `axum` | `0.8` (`http1`, `json`, `tokio`) | as the sibling services |
| `base64` | `0.22` | as ws-gateway / telemetry-svc |
| `form_urlencoded` | `1` | as sticky-svc / integrations-svc (FCM OAuth form body) |
| `metrics` | workspace | |
| `metrics-exporter-prometheus` | `0.16` | |
| `percent-encoding` | `2` | as integrations-svc (FCM project id path segment) |
| `reqwest` | workspace | FCM client and the auth-svc admins lookup |
| `ring` | `0.17` | RS256 signing of the FCM service-account JWT; also SHA-1 for the legacy v5 dedup ids; as ws-gateway |
| `serde_json` | workspace | |
| `sqlx` | workspace | |
| `thiserror` | workspace | |
| `tokio` | workspace, `signal` | |
| `tracing` | workspace | |
| `tracing-subscriber` | `0.3` (`env-filter`, `json`) | |
| `uuid` | `1` (`v4`, `v7`) | |
| dev: `http-body-util` `0.1`, `tower` `0.5` (`util`) | | declared as in integrations-svc; currently unused by the tests (declared so a router test can be added) |

Not used on purpose: `chrono`/`time` (D-C1 open), `serde` derive (JSON is read and written by hand to reproduce
Go `encoding/json`), `rsa` (ring signs instead), `regex`, `tower-http`.

## SHARED-CRATE-REQUESTS

1. **`bliss-outbox`: `OutboxTx::insert` has no `org_id`.** notification-svc's `outbox` has an `org_id` column
   (migration 003) that the org purge depends on, so this service inserts through its own SQL
   (`Repository::enqueue_outbox`). An `insert_with_org` (or an optional org argument) would let it use the shared
   crate. The shared claim/mark/quarantine statements are used unchanged through `bliss-outbox-worker`.
2. **`bliss-http-metrics::go`**: the legacy `path` label for an unmatched route is `other` and the `method` label is the raw
   method; `go::track` uses `unmatched` and a bounded method. Only dashboards that select on `path="other"` would notice.
   Optional: a parameter for the unmatched label.
3. **`bliss-auth` Go flavour (optional)**: legacy Go `jwtauth` accepts a token without `iat` and without `nbf`
   rules of PyJWT, and answers every token failure (including an unreachable JWKS) as 401 `invalid token`.
   This service maps `AuthFailure` onto that, but `bliss-auth` still *requires* `iat` and `sub` as PyJWT does
   (auth-svc always mints both, so real tokens are unaffected).
4. **`bliss-observability`**: if the lead wants Go `slog` log lines rather than `tracing-subscriber` JSON, this
   service should be switched to `Logger::slog` (not done; see QUESTIONS).

## NEW-CRATES-NEEDED

None.

## QUESTIONS

1. **Authz metric label.** Legacy `jwtauth` builds its guard with the service label `go-http`
   (`authzver.FromEnv("go-http")`), so notification-svc and messaging-svc share `authz_check_total{service="go-http"}`.
   This port keeps `go-http` (existing series/alerts group `by (service)`). Should it become `notification-svc`?
2. **Privileged database role.** `bliss-db` refuses a role with `SUPERUSER`/`BYPASSRLS` outside `TB_ENV=development`.
   The legacy had no such check and has no RLS policy. If production's `notification` role is privileged, the Rust
   service will not start until the role is changed (or the lead sets the policy to `Warn` in `db_config`).
3. **Metrics outermost vs the legacy order.** `bliss_http_metrics::go::instrument` is the last layer (brief rule),
   so CORS preflights and handler 500s are now counted; the legacy counted neither.
4. **Single outbox drainer.** The shared worker takes an advisory lock (`taskboard:notification:outbox-drain`), so only
   one replica drains; legacy replicas drained disjoint batches concurrently (`SKIP LOCKED`). Throughput per
   replica is unchanged; the extra replicas no longer add publish parallelism.
5. **Consumer failure handling.** Legacy stopped the process on any abandoned batch (`c.stop()`); this port
   seeks every partition back and retries in-process (the brief's pattern). Confirm.
6. **`GET` implies `HEAD` in axum**, chi answers 405 for `HEAD` on these routes.
