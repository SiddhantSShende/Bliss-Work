# bliss-redis

A small Redis client with the failure behaviour the services rely on, built from the **documented** Redis usage (`docs/migration/rust/analysis/MASTER_MIGRATION_AUDIT.md` (section "Merged record: Redis usage inventory (spec input for the Rust `bliss-redis` crate)")), not from a wishlist.

* **Lazy**: `open` parses the URL and never connects.
* **Hard limits**: 250 ms to connect, 250 ms per command (`RedisConfig::guard`). The authz guard sits on every authenticated request, so this is a latency SLO.
* **No retries**: one attempt, then the error; the caller decides what a failure means.
* `redis://` and `rediss://` (TLS via rustls + ring and system roots); user, password and DB from the URL. Errors never contain the URL.
* Commands: `MGET`, `GET`, `SCAN MATCH`, `PING`. More are added with the first service that needs them (sticky-svc's rate limiter needs `INCR`/`EXPIRE`).

Verified against a real Redis 7 (`tests/run-redis-tests.sh`, 6 tests): `MGET` order with missing keys and Unicode/empty values; a 1,800-key `SCAN` over many cursor pages; a refused connection fails fast without leaking the URL; **a `docker pause`d server is cut off at the 250 ms response limit**; the connection is re-established after the server drops it; a malformed URL is rejected without echoing a password.

Not yet verified: `rediss://` against a real TLS Redis.
