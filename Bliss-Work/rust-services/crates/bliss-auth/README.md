# bliss-auth

Bearer-token verification for the Rust services: the `verify_bearer` flow of sticky-svc's `app/auth.py`, with the JWKS cache and circuit breaker it depends on (`services/shared/jwks_auth`, `services/shared/resilience`).

| Module | What it does |
|---|---|
| `jwt` | EdDSA (Ed25519, via `ring`) JWT verification with **PyJWT 2.13's** claim semantics: `alg` must be exactly `EdDSA`, `kid` must be a string, `crit`/`b64` rules, issuer match, 30 s leeway, `sub`/`exp`/`iat` required, `sub`/`jti` must be strings, any truthy `aud` is refused (the decoder expects none) |
| `resilience` | `CircuitBreaker` (5 consecutive transient failures open it for 30 s, then one half-open probe; a cancelled probe re-opens) and `retry_async` (3 attempts, full-jitter backoff, transient = transport errors and 5xx) |
| `jwks` | `JwksCache`: **single-flight** refresh, 300 s TTL, **10 s kid-miss cooldown** (an unknown `kid` is unauthenticated input; without the cooldown a flood of bogus kids is a flood of fetches aimed at auth-svc), retry + breaker on the fetch; `HttpJwksFetcher` (3 s timeout, no redirects, `X-Request-Id` forwarded) |
| `authenticate` | `Authenticator::verify_bearer(authorization, method, request_id)` → `Principal` or `AuthFailure{status, detail}`: 401 `missing bearer token` / `malformed token` / `unknown signing key` / `invalid token` / `missing claims`; 503 `auth keys unavailable`; then the authz-version guard (`bliss-authz`: 401/403/503) |

## Verified against the real Python code

* **`verify_bearer`** (`tests/gen_goldens.sh`, `tests/run-live-tests.sh`): the actual `app.auth.verify_bearer` (PyJWT 2.13, JwksCache, httpx, the guard on a real Redis, PyJWT's clock frozen) over **1,238 generated cases**: claim removal and 20+ alternative values for each claim, time edges either side of the leeway, header variants (`alg`, `kid`, `crit`, `b64`, `jku`, …), signature and encoding mutations, Authorization-header spellings, 120 guard/Redis-state combinations and 700 random combinations. Result: **234 identical principals, 963 identical refusals (same status and `detail`), 41 in pinned classes below, 0 unexplained**. The rule "Rust never accepts what Python rejects" held in every case.
* **`JwksCache`** (`tests/gen_jwks_golden.sh`): the actual `jwks_auth.JwksCache` through 12 scripted scenarios with a frozen clock (cold start, TTL boundary, kid-miss cooldown, breaker open → half-open probe → closed, seven consecutive 404s never opening it, concurrent callers → one fetch, document replacement, an empty document): same result and the same **fetch count** at every step. One real quirk reproduced on purpose: with an *empty* JWKS document every request refetches (the cooldown only guards the unknown-kid path).
* `HttpJwksFetcher` against a local server: status classes, redirects not followed, a hang, bad JSON, a refused connection, request-id forwarding.

Mutation checks (issuer not checked, audience ignored, `<` for expiry, any `alg` accepted, `sub` type unchecked, cooldown removed, TTL `<`, breaker off by one, 4xx counted as failure, empty cache treated as fresh) each fail the suite. Two of my first mutations survived: one was equivalent (a double-checked cooldown), one exposed a scenario too short to distinguish a 4xx counting toward the breaker; both were fixed or redone.

## Pinned differences (all reject more; none is reachable except with the signing key)

1. **Non-canonical base64url** (padding, junk characters, the standard alphabet) is refused; Python silently drops junk and accepts padding, so a signature segment is malleable there.
2. **Payloads** with JSON `NaN`/`Infinity`, integers beyond 64 bits (an `av`, an `org_id`) or non-ASCII digits in numeric strings are refused or approximated; Python's `json`/`int()` accept them.
3. Claim shapes that make PyJWT (or the authz guard, for a numeric `roles`) raise an unhandled `TypeError`/`OverflowError` (a 500) are a 401/503 here.
4. A JWKS document that is malformed, or an Ed25519 key that is not 32 bytes, fails the refresh (503, old keys kept); Python raises (500).
5. Non-scalar `roles`/`org_id`/`username` values are formatted with Python's `repr` (`{'a': 1}`); strings with exotic non-printable Unicode are written raw.

Open decision (JWT `aud`): tokens carrying a non-empty `aud` are refused, exactly as Python does today because it passes no audience. See `docs/migration/rust/OWNER_DECISIONS_REGISTER.md` (section "Merged record: Owner decisions the migration needs").
