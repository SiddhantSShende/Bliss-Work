# messaging-svc: requests to the lead

Nothing here was compiled. All items are for the lead to apply.

## LOCK-EDITS

New workspace member: `messaging-svc` (add `"messaging-svc"` to `[workspace] members` in `rust-services/Cargo.toml`).

`messaging-svc` (package) adds these dependency names (also `hmac`, used for the media link signer) (all already locked by sibling services; none new):

* path crates: `bliss-auth`, `bliss-authz`, `bliss-config`, `bliss-crypto` (feature `postgres`), `bliss-db` (feature `system-scope`),
  `bliss-http-metrics`, `bliss-internal-auth`, `bliss-kafka`, `bliss-observability`, `bliss-redis`
* external: `axum 0.8`, `metrics`, `metrics-exporter-prometheus 0.16`, `reqwest` (workspace dependency, doc-converter + map providers), `serde`, `serde_json`,
  `sha1 0.10` (UUIDv5 for forward ids; already locked, used by auth-svc), `sha2`, `sqlx`, `thiserror`, `tokio`, `tracing`,
  `tracing-subscriber 0.3`, `uuid 1` (features `v4`, `v7`, `serde`)

No dependency was removed. `sha2` (workspace dependency) is used for the dead-letter payload hash. The
`messaging-svc` lock entry needs the edges above; `bliss-observability` gains a new reverse edge (it had none from a service).

## SHARED-CRATE-REQUESTS

1. `bliss-redis`: an `EVAL`/script helper (or `token_bucket(key, rate, burst, ttl)`) so the fleet-wide limiter (Lua token bucket,
   key `rl:<bucket>`, 100 ms timeout, TIME from Redis) of `internal/middleware/ratelimit_shared.go` can be ported. Until then the limiter is per pod.
2. `bliss-kafka` `Producer`: a publish variant returning a per-message result (`Vec<Result<(), String>>`), so the outbox poller can
   reproduce the Go row-level rejection handling (`row_rejections`, `next_attempt_at` exponential backoff, migrations 0042/0043).
3. `bliss-crypto` `PgDekStore`: an option selecting the Go advisory-lock hash (`hashtextextended(key, 0)`) and, ideally, first-key creation on
   a connection of its own (Go `KeyCommitter`), so a mixed Go+Rust fleet serialises first-key creation / rotation (BW2-03 acceptance item).
4. `bliss-db`: optional per-service `statement_timeout = 0` (the Go pool has none) if exact parity is wanted; default 30 s is kept.
5. `bliss-kafka` `Consumer`: a watermark/lag query so `messaging_consumer_lag{consumer="task_projector"}` (kafka-go `Stats().Lag`) can be published.
6. `bliss-http-metrics` `go::builder`: allow extra bucket registration without rebuilding the builder (currently chained in `metrics::install_recorder`).

7. `bliss-db` `Tx`: a purpose-labelled, scoped mid-transaction widening to the system scope (for example `tx.with_system_scope(SystemPurpose::..., |tx| ...)` that restores the previous GUC value afterwards, the equivalent of Go `beginBypassGUC`/`restoreBypassGUC`). messaging-svc needs it in `rostersTx`, `endCallTx` and `clearLobbyTx`, which touch the call-participant rows of OTHER organizations inside a caller-scoped transaction. Until then those statements run in a second transaction (see the migration doc, differences).

## NEW-CRATES-NEEDED

* An S3 client (SigV4) for `MEDIA_BACKEND=s3` (attachments, org-purge blob removal, recordings). Today the Rust service refuses that backend at boot.
* A LiveKit server SDK or an HS256 JWT minter plus Twirp client for room tokens, egress and the webhook signature (`internal/livekit`).
* (No longer needed: `POST /attachments` uses a hand-written multipart reader in `media.rs`; signed downloads, MIME sniffing, commit/links, forwards, previews and maps need no new crate: `hmac`, `sha1`, `sha2`, `reqwest` are locked.)
* (Done without a new crate: LiveKit room tokens, `DeleteRoom` and webhook verification are in `livekit.rs` on `hmac`, `sha2`, `reqwest`.) LiveKit: room tokens are HS256 JWTs (`hmac`+`sha2`+`base64`) and the webhook check is an HMAC; egress/room admin are Twirp over `reqwest` (locked). So calls are blocked by SIZE, not by a missing dependency; only S3 recording output needs the S3 crate above.
* An MD5 implementation is hand-written in `store::md5` (only for version-3 UUIDs of server notices); the `uuid` `v3` feature would replace it if `md-5` is ever locked.

## QUESTIONS

1. BW2-03 item 4: may `auth.rs` (a shim reproducing the Go verifier contract over `bliss-auth`) be promoted before a captured 401 is classified?
2. Are Go and Rust messaging replicas ever to run together against one `messagingdb` (changes the priority of SHARED-CRATE-REQUESTS 2 and 3)?
3. Is a Redis cluster (comma-separated `REDIS_URL`) used in any environment? The Rust read cache uses the first URL only.
4. Should the 501 `not_implemented` answer for unported kinds/origins be replaced by a gateway-level fallback to the Go service?

## QUESTIONS (seventh pass)

* `reqwest` is locked WITHOUT its `stream` feature, so previews buffer the source document and the artifact in memory (bounded by `PREVIEW_MAX_INPUT_BYTES` / `PREVIEW_MAX_OUTPUT_BYTES`, default 100 MiB each). If streaming is wanted, the workspace `reqwest` needs `stream` (and `futures-util`/`tokio-util` for the body adapters).
* `backfill-threads` (Go) writes plaintext previews and fails on encrypted rows; the Rust port is encryption-aware. Is the tool still required, or should it be retired?
* The per-user preview budget (`PREVIEW_USER_PER_MINUTE`) and the other limiter keys stay per pod until request 1 above lands.
* New binaries in the crate: `redrive-dead-letters`, `backfill-threads` (Dockerfile ships all five). They need the same environment as the server (`Config::from_env`), including `MESSAGING_DATABASE_URL`.

## QUESTIONS (calls, meetings)

* Owner decision D-T1 / D-C1 (time-zone library, date-time crate): messaging-svc needs the same `TimeZoneResolver` contract as task-svc (`is_known_zone`, `to_local`, `to_utc` with `fold = 0`). The recurrence engine (`recurrence.rs`) is complete behind that trait; recurring meetings answer 501 until one `impl` exists. Unlike task-svc's schedule maths, the Go meeting recurrence is zone-dependent (wall-clock hour:minute in an IANA zone), so a UTC-only reuse would be wrong.
* `UpdateSeries` is ported but always needs the resolver (Go runs `recurrence.New` on every edit), so `PATCH /meeting-series/{id}` answers 501 until D-T1 is decided.
