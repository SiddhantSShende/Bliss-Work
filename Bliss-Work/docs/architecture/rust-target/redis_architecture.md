# Redis Architecture (Target)

Section 9 of the design brief. Client selection is in `rust_technology_stack.md` §4 (fred); this document is the contract.

## 1. Contracts that MUST remain byte-for-byte compatible (do not rename, do not reformat)

| Key/channel | Owner | Must stay identical because | Evidence |
|---|---|---|---|
| `authz:v:<user_id>` | auth-svc writes; every service reads | Live, exact cross-language contract today between Python (`authz_version`) and Go (`authzver`) — confirmed by direct side-by-side source read, not just similar naming | AUDIT-VERIFIED, Phase 4 §7 |
| `authz:ready` | auth-svc writes; every service reads | Fail-closed sentinel every service's guard checks | AUDIT-VERIFIED |
| `authz:changed` (pub/sub channel) | auth-svc publishes; ws-gateway subscribes | Mid-session revocation announcement | AUDIT-VERIFIED, Phase 1 §7 |
| `orgsusp:<org_id>` | auth-svc writes; every service + ws-gateway read | Org-suspension flag | AUDIT-VERIFIED |
| `orgsusp:changed` (pub/sub channel) | auth-svc publishes; ws-gateway subscribes | Org-suspension announcement | AUDIT-VERIFIED |
| `presence:u:<user_id>`, `presence:o:<org_id>` (ZSETs) | ws-gateway only | Internal to ws-gateway, no cross-language reader, but renaming mid-migration would break a rolling (old-binary + new-binary) deploy of ws-gateway itself | AUDIT-VERIFIED, Phase 2 §5 |
| `outbox:user:<user_id>` (ZSET, replay outbox) | ws-gateway only | Same reasoning — a mixed-version ws-gateway fleet during its own rolling Rust cutover must agree on this key | AUDIT-VERIFIED |
| `node:<node_id>` | ws-gateway only | Cross-node push routing | AUDIT-VERIFIED (existence); internal structure INFERRED, not independently re-verified |

A Rust implementation of any service touching these keys must use the **identical literal strings**, not a reasonable-looking variant (e.g. not `authz_version:` instead of `authz:v:`). This is a compatibility requirement, not a style preference — during any mixed-fleet window, a Rust auth-svc and a still-running Go messaging-svc read and write the same Redis instance.

## 2. Internal implementation details that MAY be redesigned

- The Lua script implementing `authz_publish.py`'s "set only if newer" conditional write is an **implementation detail** of auth-svc's own publish loop — a Rust rewrite may reimplement the same atomicity guarantee with a different Lua script or with `fred`'s native atomic primitives, as long as the **externally observable behavior** (never let an out-of-order write clobber a newer `authz:v:*` value) is preserved. No other service reads this script's internals.
- `captcha:<captcha_id>`'s Lua `eval` body (never extracted in any audit phase, OPEN) is auth-svc-internal; a Rust captcha implementation may use a different internal mechanism as long as the external `captcha:<id>` hash+TTL contract (if anything else ever reads it — not found in any phase) is preserved. Confirm no other service reads this key before assuming full freedom here (OPEN, verify during auth-svc's migration gate).
- `authrl:<method>:<path>:<ip>` (auth-svc's hand-rolled rate limiter) — internal; a Rust rate limiter may use any internal key format.
- 5 of 6 Python services' rate limiting via `slowapi`/`limits` — that library's internal Redis key format is **not** a BlissWork contract (nothing else reads it) — a Rust rate-limiting equivalent does not need to match it, but must pick and document **its own** consistent format across all Rust services that need rate limiting (DESIGN-DECISION: one shared `bliss-ratelimit` pattern, not a per-service ad-hoc one — avoiding the current system's own inconsistency of "5 services share a library, 1 has nothing" without silently fixing billing-svc's gap, see D-01).
- `ws-gateway`'s `s.tag(id)` wrapper (applied to every key, body never read in any of 5 phases — OPEN) is plausibly a Redis-Cluster hash-tag convention. A Rust port should read this wrapper's actual body before porting (part of ws-gateway's migration gate) rather than assume its purpose.
- `org_admins:{org_id}` (notification-svc) and `donation_order:{id}` (billing-svc) — named by grep only, never opened in any phase (OPEN). Confirm their actual read/write call sites during each service's own migration gate before deciding whether they're externally observable contracts or purely internal.

## 3. Unknowns requiring further verification before full confidence

- Live Redis `INFO`/keyspace statistics have never been obtained in any audit phase, by deliberate choice (the Redis password was never retrieved without authorization) — OPEN, see `open_decisions_and_blockers.md`. This affects capacity planning (`performance_and_capacity_requirements.md`), not correctness.
- Exact TTL values for `authrl:*` and `captcha:*` (named constants, not extracted) — OPEN, confirm during each service's migration gate.

## 4. Rust design for Redis access (`bliss-redis` crate)

- One `fred::RedisPool` per service, matching today's one-client-per-service model.
- Named-constant key-builder functions for every row in §1's table (e.g. `AuthzKeys::version(user_id) -> String`), so no call site constructs these strings ad hoc — this is the single most effective guard against an accidental rename during the port.
- Pub/sub subscriptions (`authz:changed`, `orgsusp:changed`) use `fred`'s dedicated subscriber connection, matching the existing architectural pattern of a separate connection for pub/sub vs. command execution (standard Redis client practice, consistent with — though not independently confirmed as identical to — the existing Python/Go clients' own connection management).
- Atomicity: reuse Lua `EVAL` via `fred`'s scripting support for any port of `authz_publish.py`'s conditional-set logic; use `fred`'s native `MULTI`/pipeline support for ws-gateway's ZSET operations, matching the existing pipelined-pattern Redis access.

## 5. Rate limiting — deliberate consistency improvement, not silently fixing a flagged gap

Today: 5 of 6 Python services use `slowapi`; billing-svc has none (BW4-01). The target design's `bliss-ratelimit` pattern will be available to every Rust service including billing-svc — but **applying it to billing-svc's Rust port is explicitly gated on D-01**, not a default. See `open_decisions_and_blockers.md` and `rls_and_tenant_isolation_design.md` §3.
