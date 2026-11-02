# BlissWork Performance Phase 5.4: DEK Cache, KMS and Encryption Latency Investigation

**Date:** 2026-11-02
**Scope:** Read-only analysis of `/auth/me`'s latency and the DEK/KMS cache architecture behind it. No code, configuration, or production state was changed.

---

## 1. Executive Summary

**KMS/Vault is not active in this production deployment.** The running `auth-svc` processes themselves report `data_kek_provider = "dev"` (confirmed by executing `from app.config import settings; print(settings.data_kek_provider)` inside the live container — a read-only Python expression, no secret material printed). This directly **rules out** Phase 5.1's leading hypothesis (a KMS/Vault thundering herd) — there is no Vault Transit call anywhere on this path today, so there is nothing for a herd to stampede toward.

**Decryption cost is not the dominant factor either**, consistent with Phase 5.1's own benchmark (microseconds per call on a warm cache) — and this phase found a stronger piece of corroborating evidence: `/auth/directory` and `/auth/users`, which decrypt the *same kind* of fields (email, display name, avatar) for potentially *many* rows per request via a shared bulk-role/per-row-decrypt path, show **no** equivalent latency anomaly at any point in the measurement window, despite meaningful request volume (3,036/hour and 1,012/hour respectively, vs. `/auth/me`'s 21,986/hour).

**What this phase found instead, directly from live Prometheus data, is more specific than Phase 5's original finding:** `/auth/me`'s p99 is **not continuously elevated**. It sits at its ~99ms histogram-bucket ceiling almost all the time, then jumps to a **repeatable ~0.47–0.50 second plateau for 20–40 minute stretches**, recurring roughly every 1.5–2.5 hours, and then drops back. This pattern is:
- **Specific to `/auth/me`** — sibling routes (`/auth/directory`, `/auth/users`) stay flat at baseline through the *same* windows.
- **Not explained by request volume** — the spike windows do not correlate with `/auth/me`'s own request-rate trend (which rises steadily and smoothly across the whole measurement period, including through both spiking and non-spiking windows).
- **Not explained by a process-wide stall** — if it were GC, CPU throttling, or a DB-wide issue, sibling routes sharing the same process and connection pool would show it too, and they do not.
- **Not explained by sustained connection-pool exhaustion** at the resolution available — `db_pool_checked_out{job="auth-svc"}` reads exactly 0 at every 5-minute sample across the entire 6-hour window examined, including during spikes (though this metric's resolution is too coarse to rule out a *sub-15-second* contention burst between scrapes — see §13).

**The exact mechanism producing these recurring plateaus was not confirmed in this phase.** Candidate explanations were evaluated and are reported below with explicit confidence levels; none reached "Confirmed." This is reported honestly as **Unresolved**, per the brief's instruction not to present speculation as a confirmed finding.

---

## 2. Encryption Architecture

Re-confirmed by direct code read (not from documentation) — same architecture Phase 1/5/5.1 already established, revalidated here rather than assumed:

- `services/shared/crypto/crypto.py` is the single shared implementation for every Python service (`auth-svc`, `task-svc`, `integrations-svc`, `telemetry-svc`) — a local package (`pyproject.toml` in that directory), not copied per service. Each service has its own `org_keys` table and its own DEKs.
- `services/messaging-svc/internal/crypto/crypto.go` is an independent Go implementation of the **same on-disk ciphertext format** (self-describing header + key version + nonce + AES-GCM), used only by messaging-svc.
- AES-256-GCM per value; envelope encryption with a per-org DEK wrapped by a KEK; KEK provider is pluggable (`dev` = local Argon2id-derived passphrase key, `kms` = Vault Transit via HTTP).
- DEKs are cached **in-process**, per service instance, keyed by `(org_id, key_version)`, with a default 300-second TTL (`Cryptor(kek, blind_index_key, cache_ttl: float = 300.0)` in Python; `cacheTTL time.Duration` defaulting to 300s in Go). There is no shared/external cache (no Redis-backed DEK cache) — each of the two running auth-svc replicas has its own independent, unsynchronized cache.
- Key retrieval (`_dek_for_version`/`_current_dek` in Python, the equivalent in Go) is `async`/goroutine-safe but not inherently blocking: on a cache hit it's a dict/map lookup; on a miss it's one Postgres read (`org_keys` table) plus a KEK `unwrap()` call, whose cost depends entirely on which KEK provider is configured.

**Confidence: Confirmed** (direct code read, not documentation).

---

## 3. Effective Production Provider Configuration

| Check | Method | Result |
|---|---|---|
| Is `DATA_KEK_PROVIDER` set in `.env.prod.example`? | `grep -n "^DATA_KEK_PROVIDER" .env.prod.example` | Not present (no line at all) |
| Is `DATA_KEK_PROVIDER` set in the live `.env.prod`? | Same grep against the live file | Not present |
| Is it set via `docker-compose.prod.yml`'s `environment:` block for auth-svc? | Read the compose file's `auth-svc` service definition in full | No — only `IMAGE_TAG` is set there |
| What does the **running process itself** resolve to? | `docker exec <auth-svc container> python3 -c "from app.config import settings; print(settings.data_kek_provider)"` | **`dev`** |
| Is the dev passphrase a real value or the unfilled template default? | Same technique, comparing against the known default string, without printing the value itself | **Not the default** — a real, non-placeholder passphrase is configured |

Since `data_kek_provider` has no env var set anywhere and its code default (`services/auth-svc/app/config.py`) is `"dev"`, the running configuration is exactly what the default would produce — there is no discrepancy or surprise here, just direct confirmation that production genuinely runs the local/dev KEK path, not KMS.

**This single fact invalidates Phase 5.1's §2.4 hypothesis ("DEK-cache-expiry thundering herd against a blocking KMS/Vault unwrap call") as the cause of `/auth/me`'s latency.** There is no Vault Transit HTTP call anywhere in this deployment's current request path. `KMSKEKProvider`'s code (5-second timeout, dedicated thread dispatch because it's blocking I/O) is dead code at runtime right now — present and correct in the repository, simply never exercised.

**Confidence: Confirmed** (direct runtime inspection of the live process's own resolved settings — the strongest possible evidence short of reading the raw env var file, which was also checked and agrees).

---

## 4. DEK Cache Implementation

- **Cache shape (Python, `Cryptor`):** `self._dek_cache: dict[tuple[str, int], tuple[bytes, float]]` — unbounded by entry count (no LRU/size cap), pruned only lazily on read (an expired entry is simply treated as a miss and overwritten; nothing proactively evicts it). `self._current: dict[str, tuple[bytes, int, float]]` tracks each org's "current" (latest) DEK version separately, same TTL.
- **Concurrency control:** `self._locks: dict[str, asyncio.Lock]`, one lock **per org_id**, used only around `_current_dek`'s miss path (`_lock(org_id)` in `async with` — single-flight). A concurrent cache miss for a *different* org does **not** contend with this lock at all — each proceeds independently and in parallel, each making its own DB round trip. This is true in both languages: the Go implementation has the identical shape (`locks map[string]*sync.Mutex` + `locksMu sync.Mutex`, `orgLock(orgID)`, documented with the same single-flight rationale: *"avoids redundant work when two requests race the same org's DEK."*
- **Cache invalidation on rotation:** `InvalidateCurrentDEK`/`PurgeOrgDEKs` exist in the Go implementation explicitly for this; the Python side relies on the TTL expiring naturally plus the "provisional" mechanism (Phase 5.1 §2.3) for same-transaction visibility — a rotation's new DEK becomes visible to other requests once committed, consistent with correctness, not examined further here since it's unrelated to the latency question.
- **Is retrieval sync or async?** Async end-to-end: `await self._dek_for_version(...)`, `await self._unwrap(...)`. The `_unwrap`/`_wrap` dispatch is conditional on `KEKProvider.blocking` — `DevKEKProvider.blocking = False` (an in-process AES-GCM operation on 32 bytes, microseconds, so it runs inline rather than paying a thread-hop it doesn't need); `KMSKEKProvider.blocking = True` (genuinely blocking HTTP, dispatched to a thread) — **not relevant here since `kms` isn't the active provider (§3).**

**Is a thundering herd technically possible in the current code?** Yes, in a narrow sense: if many *different* orgs' DEKs expire around the same moment, each triggers its own independent cache-miss path with no cross-org coordination — this is a real code-path property, not a flaw introduced by this investigation's imagination. But given §3's finding (no KMS), the "miss" cost in production today is bounded by one Postgres read, not a network call to an external KMS — so even a clustered multi-org miss burst would manifest as a burst of ordinary, already-pooled Postgres reads, not as blocking external I/O.

**Confidence: Confirmed** for the implementation details (direct code read in both languages). **Theoretical** for "a cross-org thundering herd is possible" — the code permits it, but §9/§10 found no production evidence that it is actually occurring, and §3 means its worst-case cost today is much smaller than the KMS scenario Phase 5.1 had worried about.

---

## 5. Cache Hit/Miss and Expiration Analysis

**No hit/miss/eviction metric exists for the DEK cache in either language.** This was checked directly: Prometheus's full metric-name list for `job="auth-svc"` was enumerated and contains no `dek_cache_*`/`crypto_cache_*` series; `services/shared/crypto/crypto.py` and `services/messaging-svc/internal/crypto/crypto.go` were both read in full and neither exposes a Prometheus counter/gauge for cache hits, misses, or evictions. This is a genuine, confirmed observability gap (§13), not something this phase could work around safely (synthetically forcing a miss was explicitly disallowed).

Because of this gap, the brief's request to "determine whether cache expiration causes a burst of external key retrieval" cannot be answered with direct cache-level telemetry. The closest available proxy — `db_pool_checked_out`/`db_pool_idle` (§6 of Phase 5, re-checked here) — shows no sustained pool pressure during the observed latency spikes, which argues against a *large, sustained* multi-org miss burst, but cannot rule out something brief enough to fall between 5-minute (or even 15-second) Prometheus scrapes.

**Confidence: Unresolved** for hit/miss rates and expiration frequency specifically — no instrumentation exists to measure them, and this phase did not add any (out of scope — analysis only).

---

## 6. KMS/Vault Latency Analysis

Moot given §3: KMS is not active. No `KMSKEKProvider._transit` call has any reason to occur in this deployment right now, so there is no KMS/Vault latency, request count, timeout, or retry behavior to measure on the production path. This was not assumed — it follows directly from §3's runtime-config confirmation.

**Confidence: Ruled out** — "KMS/Vault latency affecting `/auth/me`" is ruled out by direct evidence that KMS is not the configured provider.

---

## 7. `/auth/me` Code-Path Analysis (Reassessed Against Current Code)

The implementation is exactly as Phase 5.1 left it (confirmed by re-reading `services/auth-svc/app/service.py` directly in this phase): `user_dto()` performs

1. One `users ⋈ orgs` query.
2. `roles_for_user()` — a second, separate query (`user_roles ⋈ roles` filtered by `ur.user_id`), **used only by the single-user path** — `/auth/directory`/`/auth/users`/`/auth/members` use a different, batched `roles_by_user_id()` (one `= ANY(...)` query for all rows in the response) instead. This is a genuine code-path difference between `/auth/me` and its siblings, confirmed by reading both functions, though its magnitude (one extra simple indexed query) does not plausibly account for a 400+ millisecond gap on its own.
3. Three sequential `await cryptor().decrypt()` calls (email, display name, avatar) — the original, reverted-to form from Phase 5.1, confirmed unchanged: no `asyncio.to_thread`/batch call exists in the current `service.py`.

**Does the request wait for Vault/KMS?** No (§3/§6).
**Do database queries dominate?** Not demonstrably — `/auth/directory`'s decrypt-scan path touches comparably many or more rows per request (it decrypts across a paginated result set) and shows no equivalent spike.
**Does connection-pool wait contribute?** No sustained evidence of it (§4/§5), though the available metric's resolution cannot rule out a sub-scrape-interval contribution.
**Is the Phase 5.1 benchmark still representative?** Yes — the code is unchanged since Phase 5.1 reverted it, confirmed by this phase's own fresh read.

**What IS different about `/auth/me` from its siblings, confirmed by this phase:** it is the only one of these routes using the single-row `user_dto()`/`roles_for_user()` pair instead of the batched `_user_dtos_from_rows()`/`roles_by_user_id()` pair, and it is by far the highest-traffic route of the group (21,986 req/hr vs. 3,036 and 1,012). Neither difference was shown to *cause* the specific ~470–500ms plateau pattern; they are recorded as the only confirmed structural differences found.

**Confidence: Confirmed** for "the code is unchanged from Phase 5.1 and matches what was benchmarked there." **Unresolved** for "what causes the periodic plateau" (see §9/§10/§11).

---

## 8. Cross-Service Comparison (Go vs. Python)

| Property | Python (`services/shared/crypto/crypto.py`) | Go (`services/messaging-svc/internal/crypto/crypto.go`) |
|---|---|---|
| DEK cache shape | `dict[(org_id, version)] -> (dek, expiry)`, unbounded, lazy-expired | Equivalent map shape, same semantics (confirmed by code comments referencing the same design) |
| Default TTL | 300s | 300s |
| Single-flight scope | Per-org `asyncio.Lock` | Per-org `sync.Mutex` — explicitly commented "avoids redundant work when two requests race the same org's DEK" |
| Cross-org coordination | None (by design) | None (by design) |
| Blocking KEK dispatch | Conditional on `KEKProvider.blocking`, dev=False/inline, kms=True/threaded | Same `blocking`-conditional dispatch pattern (per that file's own comments) |
| Batch decrypt API | `decrypt_batch_cached` + `warm_dek_versions` (Phase 5.1 subject) | `decrypt_batch_cached`-equivalent split exists too (`dekForVersion`, referenced in that file's comments as "Phase 5 of that service" — i.e., messaging-svc's own Phase 4 dbtracing-era work, not Phase 5.1's reverted attempt) |
| Rotation/invalidation hooks | TTL expiry + provisional-DEK mechanism (Phase 5.1 §2.3) | Explicit `InvalidateCurrentDEK`/`PurgeOrgDEKs` methods, not present in Python |

**Finding: the two implementations are structurally equivalent in every way relevant to this investigation.** Neither has a design feature the other lacks that would explain a Python-specific (or Go-specific) latency anomaly. The one asymmetry (Go has explicit invalidation methods; Python relies on TTL+provisional) is about rotation correctness, not request-path latency, and is not implicated here.

**Confidence: Confirmed** — "the issue is specific to one implementation" is **ruled out**; the two languages' DEK-cache designs do not differ in a way that would explain `/auth/me`'s pattern, which in any case is isolated to a single Python route (`/auth/me`) rather than to "Python" as a whole (its Python siblings don't show it).

---

## 9. Production Metrics and Correlation

All times UTC, 2026-11-02, gathered from the already-authorized live Prometheus instance (`localhost:9091`), a 6-hour window (05:05–11:07) unless noted, cross-referenced against the full 30-day retention where relevant.

**`/auth/me` p99 (15m rate window, 10-minute step) over 6 hours:**
```
05:05  0.469      05:45  0.108      06:25  0.099      07:05  0.463      08:45  0.099
05:15  0.488      05:55  0.165      06:35  0.100      07:15  0.099      08:55  0.099
05:25  0.495      06:05  0.113      06:45  0.450      07:25  0.099      09:05  0.099
05:35  0.495      06:15  0.100      06:55  0.487      07:35  0.099      09:15  0.099
                                                         07:45  0.099      09:25  0.491
                                                         07:55  0.099      09:35  0.471
                                                                             09:45–11:05  0.099 (flat)
```
Three distinct elevated plateaus: ~05:05–05:35 (≥30 min), ~06:45–07:05 (≥20 min), ~09:25–09:35 (≥10 min, this one shorter). Between and after them, p99 sits at the histogram's own ~99ms bucket ceiling.

**`/auth/directory` and `/auth/users` p99, same exact windows:** flat at 0.099 throughout, including during all three `/auth/me` plateaus (full series in the investigation log — every single 10-minute sample reads 0.099). **This is the strongest single piece of evidence that the cause is specific to `/auth/me`'s own code path or request pattern, not systemic.**

**`/auth/me` request rate, same window:** rises smoothly and monotonically from ~0.55 req/s (05:05) to ~7.4 req/s (11:05) with no discontinuity at the plateau boundaries — ruling out "a traffic burst caused it" as a simple explanation (the spikes occur at both lower and higher traffic points in this rising trend, and plenty of equally-busy or busier windows show no spike at all).

**`auth-svc` `process_cpu_seconds_total` rate, same window:** noisy, ranges from ~0.008 (idle) to ~2.8 cores; elevated-CPU windows (08:07–10:07, sustained 1–2.7 cores) do **not** line up with the three p99 plateaus (which occur at 05:05, 06:45, 09:25) — ruling out a simple "CPU-bound burst" explanation, at least at this granularity.

**`db_pool_checked_out{job="auth-svc"}`, same window, 5-minute samples:** reads exactly `0` at every single sample point across the full 6 hours, including during all three plateaus. At face value this rules out *sustained* pool exhaustion; it cannot rule out a contention burst shorter than the sampling interval (§13).

**Distributed tracing:** confirmed unavailable, as Phase 5.2 established and as instructed to assume by this phase's own brief — the `OTEL_EXPORTER_OTLP_ENDPOINT` fix identified in Phase 5.2 was not applied (same production-safety boundary), so there is no span-level breakdown of where time goes inside a single `/auth/me` request. This is the single biggest limitation on this phase's ability to move any of §11's "Unresolved" items to "Confirmed."

**Confidence: Confirmed** for every specific numeric claim above (all read directly from Prometheus, not estimated). **Unresolved** for the causal mechanism connecting them.

---

## 10. Evaluation of Optimization Opportunities

Per the brief, only evidence-supported recommendations are given. Given §11's classifications, most candidate "optimizations" from the brief's own list (cache coalescing, TTL/jitter, warm-up, avoiding unwraps, provider timeout tuning) target a KMS-thundering-herd or cache-miss-storm mechanism that this phase did **not** confirm is occurring — recommending a fix for an unconfirmed cause would violate the brief's own instruction ("do not implement optimizations based on assumptions"). The two recommendations below are the only ones directly supported by this phase's evidence.

1. **Add cache-level observability (hit/miss/expiry counters) to both `Cryptor` implementations.**
   - *Evidence:* §5 found no such metric exists, and that gap directly blocked confirming or ruling out the DEK-cache-expiry hypothesis in §11.
   - *Code location:* `services/shared/crypto/crypto.py` (`_dek_for_version`, `_current_dek`), `services/messaging-svc/internal/crypto/crypto.go` (`dekForVersion`-equivalent).
   - *Expected benefit:* The next investigation of this exact question would have a direct answer instead of needing to infer from proxies.
   - *Security implications:* None — counters would carry no key material, only hit/miss/expiry counts.
   - *Concurrency/consistency implications:* None — purely additive observability.
   - *DEK rotation implications:* None.
   - *Failure-mode behavior:* A metrics-library failure must not be allowed to raise into the decrypt path (same pattern already used elsewhere in this codebase for optional instrumentation).
   - *Regression tests required:* None functional; a smoke test confirming the new metric increments on a real cache miss against a scratch DB.
   - *Safe benchmark:* N/A — this is observability, not a behavior change.

2. **Add fine-grained (sub-minute) sampling or a histogram for DB-pool acquire-wait time in auth-svc**, matching the `messaging_db_pool_acquire_duration_seconds_total` pattern Phase 4 already added for messaging-svc's Go pool.
   - *Evidence:* §9's `db_pool_checked_out` gauge is a point-in-time snapshot on a 5-minute cadence (effectively worse, since global `scrape_interval: 15s` governs collection but this report queried at 5-minute steps for readability) — it structurally cannot see a contention burst shorter than the gap between samples, which is exactly the blind spot blocking confirmation of §11 item 6.
   - *Code location:* `services/auth-svc/app/db.py` (the `create_async_engine` call) and `services/shared/db_pool_metrics/db_pool_metrics.py` (the existing gauge-based instrumentation, which would need a companion acquire-duration histogram, not a replacement).
   - *Expected benefit:* Would let a future investigation directly confirm or rule out "the plateaus are brief pool-acquire stalls" instead of inferring it from an absence of signal.
   - *Security/concurrency/rotation implications:* None.
   - *Failure-mode behavior:* Same as item 1.
   - *Regression tests required:* None functional.
   - *Safe benchmark:* N/A.

No change to the DEK cache, the KEK provider, sampling, TTLs, or the decrypt code path itself is recommended — there is no confirmed problem there to fix, and Phase 5.1 already demonstrated that "optimizing" this exact function without benchmark evidence produces a measured regression.

---

## 11. Root-Cause Classification

| # | Hypothesis | Classification | Basis |
|---|---|---|---|
| 1 | KMS/Vault latency affecting `/auth/me` | **Ruled out** | `data_kek_provider` confirmed `"dev"` on the live running process; no Vault Transit call exists on this path in production today |
| 2 | DEK cache-expiration thundering herd | **Theoretical** | The code permits a cross-org uncoordinated-miss burst (§4); no production evidence (cache metrics don't exist; the available DB-pool proxy shows no sustained pressure) confirms it is actually happening, and even if it were, its cost today is bounded by cheap Postgres reads, not KMS calls |
| 3 | Duplicate concurrent cache misses for the *same* org | **Ruled out** (as a herd specifically) | Both languages' per-org single-flight lock (§4, §8) prevents this by design; not re-verified under live load this phase (would require triggering a real miss, disallowed), but the code guarantee is unambiguous |
| 4 | Sequential decryption overhead (Phase 5's original hypothesis) | **Ruled out** as the dominant cause | Phase 5.1's benchmark (microseconds/call on warm cache) plus this phase's new corroboration: `/auth/directory`/`/auth/users` decrypt comparable or more data per request with no equivalent latency anomaly |
| 5 | Cache inefficiency (too-short TTL, poor hit rate) | **Unresolved** | No hit/miss telemetry exists (§5) to evaluate this at all |
| 6 | Database latency contribution (query time or pool-acquire wait) | **Unresolved** | No sustained pool pressure observed at 5-minute resolution; cannot rule out a sub-scrape-interval contribution; no acquire-duration histogram exists for this service (unlike messaging-svc's Go pool) |
| 7 | Go/Python implementation differences | **Ruled out** | §8 found the two DEK-cache designs structurally equivalent in every way relevant to this investigation |

**The actual observed phenomenon — recurring ~20–40 minute plateaus at ~470–500ms p99, specific to `/auth/me`, uncorrelated with traffic volume or CPU — is a Confirmed observation in itself**, but its root mechanism remains **Unresolved** given the evidence available in this phase.

---

## 12. Confirmed Findings

1. KMS/Vault is not the active KEK provider in production; it is not contacted on this path today. (§3)
2. `/auth/me`'s decrypt code is unchanged since Phase 5.1's revert — still 3 sequential `await decrypt()` calls, no batching. (§7)
3. `/auth/me`'s p99 is **not** continuously ~480ms; it is intermittent, sitting at baseline (~99ms bucket ceiling) most of the time and jumping to a repeatable ~470–500ms plateau for 20–40 minute stretches, 2–3 times observed in a 6-hour window. (§9)
4. Sibling routes `/auth/directory` and `/auth/users` — which also decrypt comparable or larger volumes of the same kind of data — show **no** equivalent plateau during the exact same time windows. (§9)
5. The plateaus do not correlate with `/auth/me`'s own request-rate trend, nor with auth-svc's process CPU usage, at the granularity available. (§9)
6. `db_pool_checked_out` shows no sustained pool exhaustion at 5-minute resolution during the plateaus. (§9)
7. The Go and Python DEK-cache implementations are structurally equivalent; this is not a language-specific issue. (§8)
8. No DEK-cache hit/miss/expiry metric exists in either implementation. (§5)

## 13. Observability Gaps

1. **No DEK-cache hit/miss/eviction metrics** in either language (§5) — the single biggest gap preventing confirmation of hypothesis #2/#5.
2. **No DB-pool acquire-duration histogram for auth-svc** (only point-in-time gauges, §6/§9) — unlike messaging-svc's Go pool (Phase 4), which has exactly this. Prevents confirming or ruling out hypothesis #6 at sub-scrape-interval resolution.
3. **No distributed tracing** (Phase 5.2's unapplied fix) — would have let this phase directly see where time goes inside one slow `/auth/me` request during a plateau, rather than reasoning from aggregate metrics and process of elimination.
4. **Only one auth-svc replica is visible to Prometheus** (`instance: auth-svc:8001` — a single DNS-resolved target despite 2 running replicas) — this phase could not determine whether the plateaus affect one replica, both simultaneously, or alternate between them, which would itself be a strong clue (e.g., simultaneous-across-replicas would argue against a per-replica cache-TTL coincidence, since each replica's cache has its own independent clock).
5. **No logs were correlated** with the plateau windows in this phase (log aggregation/correlation by timestamp across the three observed windows was not performed — a reasonable next step that was out of scope for the metrics-first approach taken here, and would not have risked violating any safety constraint).

## 14. Recommended Remediation

### P1 — Close the observability gaps blocking root-cause confirmation
- **Components:** `services/shared/crypto/crypto.py`, `services/messaging-svc/internal/crypto/crypto.go` (cache metrics); `services/auth-svc/app/db.py`/`services/shared/db_pool_metrics` (pool acquire-duration histogram); `prometheus.yml` (resolve the single-target-for-2-replicas issue, likely a DNS/service-discovery configuration, not inspected further this phase since it's outside the encryption-latency scope).
- **Expected benefit:** Converts §11's four "Unresolved"/"Theoretical" rows into answerable questions.
- **Risk:** Low — purely additive instrumentation.
- **Verification:** Confirm new metrics populate against a scratch/non-production instance before relying on them.

### P2 — Capture the next plateau with targeted log/metric correlation (no code change required)
- **Component:** Operational procedure, not code.
- **Change:** When `/auth/me`'s p99 next crosses its baseline (observable live via the same PromQL used in §9), immediately pull auth-svc logs for both replicas for that exact window and look for anything unusual (GC pause markers if logged, slow-query warnings, connection errors) — a zero-risk, read-only action that could confirm or refute several of §11's hypotheses without needing new instrumentation first.
- **Expected benefit:** Could resolve this without waiting for P1's instrumentation to ship.
- **Risk:** None.
- **Verification:** N/A — this is the verification step itself.

### P3 — Apply Phase 5.2's tracing fix (cross-reference, not new work)
- **Component:** `.env.prod` (already identified by Phase 5.2, not re-proposed here as new work).
- **Change:** None beyond what Phase 5.2 already documented and left pending authorization.
- **Expected benefit:** Would give this exact investigation a span-level view directly, obsoleting most of P1.
- **Risk:** As already documented in Phase 5.2.

No P0 items — there is no evidence of data loss, security exposure, or correctness failure; this is purely a latency-characterization question.

## 15. Safe Verification and Benchmark Plan

1. Re-run the exact PromQL from §9 (`histogram_quantile(0.99, sum(rate(http_request_duration_seconds_bucket{job="auth-svc",handler="/auth/me"}[15m])) by (le))`) at any future time to check whether the pattern persists — zero risk, read-only.
2. If P1's cache-hit-rate metric ships, correlate it against the next observed plateau using the same timestamp-alignment technique used in §9.
3. Do not attempt to reproduce this under synthetic load in production (disallowed by this phase's constraints and by general caution — the pattern's irregularity suggests it may not be reproducible on demand anyway).
4. Any future benchmark of a proposed fix must follow Phase 5.1's precedent exactly: benchmark before AND after, in a controlled non-production environment, and be prepared to find that the "obvious" fix doesn't help.

---

## 16. Files and Systems Inspected

Source (read only, no edits): `services/shared/crypto/crypto.py`, `services/messaging-svc/internal/crypto/crypto.go`, `services/auth-svc/app/service.py`, `services/auth-svc/app/db.py`, `services/auth-svc/app/config.py`, `services/shared/db_pool_metrics/db_pool_metrics.py`, `docker-compose.prod.yml` (auth-svc block).

Live runtime inspection (read-only): `docker exec <auth-svc container> python3 -c "from app.config import settings; print(settings.data_kek_provider)"` and an equivalent check confirming the passphrase is not the template default — no secret value was printed or logged at any point.

Prometheus (`localhost:9091`, existing authorized read path): `http_request_duration_seconds_bucket`/`http_requests_total` for `/auth/me`, `/auth/directory`, `/auth/users`; `db_pool_checked_out`/`db_pool_idle`/`db_pool_max_capacity`; `process_cpu_seconds_total`; `up{job="auth-svc"}`. Both single-point queries and `query_range` over a 6-hour window (05:05–11:07 UTC, 2026-11-02).

Prior reports read for context (already in session memory from this conversation; not re-read from disk this phase): Phase 5, 5.1, 5.2, 5.3 reports, `docs/BLISSWORK_APPLICATION_PERFORMANCE_AUDIT.md`, `docs/PERFORMANCE_REMEDIATION_BASELINE.md`.

## 17. Explicit Confirmation of No Changes

- No application code was modified.
- No production configuration (`.env.prod`, `docker-compose.prod.yml`, or any other) was modified.
- No service or container was restarted, recreated, or redeployed.
- No Vault/KMS state was read, changed, or contacted (confirmed moot — it isn't the active provider).
- No key material (DEK, KEK, passphrase, blind-index key) was printed, logged, or copied — only a provider-name string and a boolean "is this the default placeholder" comparison were ever evaluated.
- No DEK cache was flushed, forced to expire, or otherwise deliberately disturbed.
- No synthetic or production load was generated.
- No Git history, stash, reset, or clean operation was performed.
- The recovered named stash (`stash@{0}: recovered: WIP on Prod-Sid: 6117c7b9 ...`) was confirmed present via `git stash list` and was not inspected, applied, or modified.
- `git status --short`, filtered for already-known concurrent-session drift, at the end of this phase shows exactly the same set of files as at the start of this phase, plus this one new report:
  ```
  ?? docs/PERFORMANCE_PHASE_5_4_REPORT.md
  ```
  All other entries (`docs/SECURITY.md`, `services/auth-svc/app/service.py` from Phase 5.1, the messaging-svc store files, the earlier phase reports, the Phase 5.1 test file) are unrelated prior-phase or concurrent-session state, untouched by this phase.

---

## Final Response (per brief's required closing)

1. **Is KMS actually active in production?** No. Confirmed directly from the running process: `data_kek_provider = "dev"`.
2. **Is `/auth/me` latency caused by encryption or key retrieval?** Not demonstrably — decryption cost was already shown to be microseconds-scale (Phase 5.1), and this phase found no evidence connecting the observed latency pattern to decrypt or key-retrieval activity specifically. Ruled out as the dominant cause; not proven to contribute zero, either, given remaining observability gaps.
3. **Is cache-expiration thundering herd observed, merely possible, or ruled out?** Merely possible (Theoretical) — the code permits a cross-org uncoordinated-miss burst, but no production evidence confirms it is occurring, and it is not blocking on KMS in this deployment even if it does occur.
4. **The dominant confirmed latency contributor, if identifiable:** Not identifiable with the evidence available this phase. What IS confirmed is the *shape* of the problem: a route-specific, intermittent, volume-uncorrelated ~470–500ms p99 plateau recurring every 1.5–2.5 hours for 20–40 minutes at a time — but its cause remains open.
5. **Highest-priority evidence-based remediation:** P1 — add DEK-cache hit/miss metrics and a DB-pool acquire-duration histogram for auth-svc; without them, this exact question cannot move past "Unresolved" no matter how many more Prometheus queries are run against the metrics that already exist.
6. **Should Phase 5.5 proceed, or is further investigation needed first?** Recommend that before any further `/auth/me`-specific optimization work (Phase 5.5 or otherwise), the P1 instrumentation gap be closed and/or Phase 5.2's tracing fix be authorized and applied — attempting another optimization (as Phase 5.1 already demonstrated once) without first being able to see *where* the time actually goes risks repeating that exact mistake. If Phase 5.5 is scoped to something other than `/auth/me`'s latency specifically, it can proceed unchanged; if it is scoped to continuing this exact investigation, it should be adjusted to assume the observability gaps in §13 as its starting point.
