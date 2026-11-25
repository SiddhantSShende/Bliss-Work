# D-06 — Rate-limit budgets and bucket compatibility (task-svc first)

**Status:** specified for owner decision; nothing implemented, no bucket design chosen
**Scope:** `task-svc` (the first Rust service that needs it after sticky-svc); the same answer applies to every slowapi service.

## Exact legacy behaviour (services/task-svc/app/rate_limit.py, main.py, routes/)

- Library: `slowapi` `Limiter`, installed with `SlowAPIMiddleware`; the `RateLimitExceeded` handler returns **429** with
  `{"error": {"code": "rate_limited", "message": "too many requests", "requestId": <x-request-id header or "">}}`, header
  `Retry-After: 60` and `X-Request-Id`.
- **Default limit:** `600/minute` per key, applied by the middleware to every route (`default_limits`).
- **Per-route limits (exhaustive grep of `@limiter.limit`):** `GET /tasks/export` **15/minute** ("each call decrypts up to 5000 rows");
  `POST /tasks/availability/hidden` **60/minute**; `DELETE /tasks/availability/hidden/{user_id}` **60/minute**.
  No other task-svc route has its own budget.
- **Key:** `user:<user_id>` when a verified principal is on `request.state`, else `ip:<client ip>`, where the client IP skips
  `TRUSTED_PROXY_HOPS` (default 1) entries from the RIGHT of `X-Forwarded-For` (`services/shared/client_ip/client_ip.py`; identical
  to the Go services' rule).
- **Headers:** `headers_enabled=True`, so slowapi adds `X-RateLimit-*` (and, as observed on integrations-svc, `Retry-After`) to
  responses, including successful ones.
- **Storage:** `SLOWAPI_STORAGE_URI`, else `REDIS_URL`, else `memory://` (per replica). Production runs two replicas behind Caddy.
- **Failure mode:** `swallow_errors=True`: a Redis failure FAILS OPEN (requests are served unlimited).

## What the Rust workspace has today

- sticky-svc and integrations-svc each carry a copy of a **fixed-window Redis `INCR` limiter** (`<svc>:ratelimit:<key>:<window>`,
  600/minute, local in-process fallback when Redis is absent, fail-open on Redis errors). It reproduces the key rule (user, else
  hop-skipped IP), the 429 body and `Retry-After: 60`, but **not** slowapi's Redis key text or window algorithm.
- **task-svc has no limiter at all.** The 600/minute default and the three per-route limits above are therefore NOT enforced in Rust.

## Why this needs an owner decision

slowapi delegates storage to the `limits` library; its exact key text and window strategy are library internals that are not in this
repository, so bucket sharing with still-running Python replicas cannot be asserted from source. During any mixed rollout a Rust
replica and a Python replica count the same caller separately, so the effective ceiling is the sum of both (up to 2x with one of each).

## Options

| Option | Consequence | Security / abuse implication |
|---|---|---|
| A — Same algorithm as the existing Rust services (fixed-window INCR), no bucket sharing with Python | Smallest change, already written and consistent across Rust services. Limit is up to doubled during a mixed Python/Rust rollout. | Brief weaker ceiling per caller during rollout only; export (15/min, decrypts 5000 rows) is the route where doubling matters most. |
| B — Reproduce slowapi/`limits` bucket keys exactly | Shared buckets, no doubling. Requires capturing the real keys and strategy from the legacy image on a disposable Redis and pinning them with a differential test; couples Rust to a library's internals. | Strongest rollout behaviour; fragile if the library version changes. |
| C — A: plus a temporary stricter Rust budget during rollout (for example half of each limit on routes that run on both) | Keeps total near the intended ceiling without library coupling. Needs the owner to approve temporary numbers. | Safe in both directions; slightly lower allowance for users hitting a Rust replica. |

**Recommendation: C for the three per-route budgets and A elsewhere**, because export is the only route whose cost (a 5000-row
decrypt) justifies protecting during rollout, and B couples the migration to undocumented library behaviour. If the owner prefers
exact sharing, do B first on a disposable Redis (run the legacy image, read its keys, then pin them with a test) before any limiter is
written; do not guess the key text.

## Decisions required from the owner

1. Choose A, B or C for task-svc (and state whether the answer applies to all slowapi-backed services).
2. Confirm the budgets to enforce in Rust: default 600/minute; export 15/minute; hide/unhide 60/minute (or supply new numbers).
3. Confirm fail-open on Redis outage (legacy behaviour) or require fail-closed for the export route.
4. Confirm whether `X-RateLimit-*` response headers must be reproduced (no client reads them on success per D-I2).
5. Confirm key scope: per verified user, else hop-skipped IP, with `TRUSTED_PROXY_HOPS` = 1 in production.

Until answered: no limiter is added to task-svc; route handlers document the missing budget (see `availability.rs`).
