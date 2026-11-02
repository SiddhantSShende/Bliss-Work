# BlissWork Performance Phase 5.1: `GET /auth/me` Optimization Attempt

**Date:** 2026-11-02
**Scope:** `auth-svc`'s `service.user_dto()` only.
**Outcome classification: Not resolved — investigated, implemented, benchmarked, and reverted on evidence that the proposed fix is a regression for this call site.**

---

## 1. Original Bottleneck

Phase 5 (`docs/PERFORMANCE_PHASE_5_REPORT.md`, §5.2) measured `GET /auth/me` via live Prometheus histograms:

| Route | p50 | p95 | p99 |
|---|---|---|---|
| `/auth/me` | 62.3 ms | 398.9 ms | 479.8 ms |
| every other auth-svc route | ~50 ms | ~95 ms | ~99 ms |

and attributed it to three sequential `await cryptor().decrypt()` calls in `user_dto()`, citing `crypto.py`'s own comments describing this exact per-item pattern as already identified as a problem and already fixed in `task-svc`'s `/tasks/inbox` via a batch API (`peek_version` + `warm_dek_versions` + `decrypt_batch_cached`, run once via `asyncio.to_thread`).

## 2. Root Cause — Investigated, Then Revised

### 2.1 What the three decrypt calls do (confirmed)

`user_dto()` reads one `users ⋈ orgs` row, then decrypts `email_enc`, `display_name_enc`, `avatar_enc` — three independent columns, no data dependency between them, each under the org's current DEK (same key almost always, since all three are written together on signup/profile-save; see §2.3 for the one exception). The shared `Cryptor.decrypt()` is `async`, takes the open connection, and on a cache hit for the DEK never actually performs I/O — it is a dict lookup plus an in-process AES-256-GCM operation (microseconds).

### 2.2 Whether the existing batch abstraction is appropriate here — investigated and benchmarked, found NOT appropriate

This is the central finding of Phase 5.1, and it reverses the plan the brief described.

`task-svc`'s `/tasks/inbox` batches **up to ~300 ciphertext fields** (100 rows × 3 columns) into one `asyncio.to_thread(decrypt_batch_cached, ...)` call — a single fixed thread-dispatch cost amortized across hundreds of AES-GCM operations, which is a clear win. `user_dto()` only ever has **3** fields to decrypt. A controlled, non-production benchmark (scratch Postgres, real `Cryptor`/`DevKEKProvider`, same code paths — see §8) measured:

- **Isolated, warm-cache, 200 sequential calls:** the original 3-sequential-await form averaged 0.014 ms/call; the batched `asyncio.to_thread` form averaged 0.194 ms/call — **~14× slower**, because `asyncio.to_thread`'s per-call dispatch overhead is a fixed cost on the order of tenths of a millisecond, and 3 microsecond-scale AES-GCM operations never amortize it.
- **Concurrent, 50 simultaneous calls on one event loop (the actual auth-svc deployment shape — one uvicorn worker):** the original form's p50/p95/p99 were 0.011 / 0.055 / 0.065 ms; the batched form's were 6.902 / 11.452 / 11.923 ms — **roughly 600× worse at p50**, and the thread pool saturated badly enough that an unrelated coroutine sharing the event loop (standing in for "every other in-flight request this pod is serving," which is exactly the risk the original decrypt()/unwrap() code comments warn about from the *other* direction — blocking I/O on the loop) only completed 1 iteration in the batched run's time window versus 21 in the original's.

In other words: the fix the brief proposed, applied faithfully and correctly (it is functionally correct — see §6), **makes this specific endpoint measurably slower**, not faster. This is a batch-size sensitivity the brief's own instruction anticipated ("do not copy the implementation blindly... determine whether the same abstraction is appropriate") and the benchmark step (§7 of the brief) is what surfaces it.

### 2.3 A second, independent correctness issue found during investigation (now moot, but worth recording)

While implementing the batched version, a real edge case surfaced and was fixed before benchmarking invalidated the approach: if `update_display_name`/`update_avatar` in `update_me()`'s own transaction generates a **brand-new** org's first-ever DEK (no `org_keys` row committed yet), `crypto.py`'s `Cryptor._keep_until_commit` deliberately keeps that DEK "provisional" — visible only to `decrypt()`'s direct, transaction-aware lookup, not to `decrypt_batch_cached`'s cache-only read — until the transaction commits. A same-transaction `user_dto()` call reading that just-encrypted field would have raised `CryptoError: ... is not warm`. This was caught by the regression test suite (§6) before it could ship as a correctness regression, and the fallback that handled it was removed along with the rest of the batching when the approach was reverted. It is recorded here because it's a genuine subtlety of this codebase's DEK-provisioning design that any *future* attempt at batching this call site will need to handle again.

### 2.4 What was NOT determined

The actual cause of the measured 480ms p99 tail remains open. Given §2.2's finding that the 3 decrypt operations themselves cost microseconds on a warm cache, a multi-hundred-millisecond tail is not well explained by CPU cost of decryption at all. More plausible candidates, not investigated this phase (out of scope — this phase was scoped to the proposed batching fix specifically):

- **DEK-cache-expiry thundering herd:** `Cryptor._current_dek`'s single-flight `asyncio.Lock` only guards the *current*-version fetch path. If `DATA_KEK_PROVIDER=kms` in production (not verified this phase — `dev` is the default, but a production deployment handling real PII plausibly runs `vault-transit`), a cache-TTL expiry (300s default) under concurrent `/auth/me` traffic for a busy org would serialize many requests behind one Vault Transit HTTP round trip (`KMSKEKProvider._transit`, 5s timeout, dispatched to a thread specifically because it blocks). This is consistent with "most requests fast, rare multi-hundred-millisecond tail" far better than §2.2's microsecond CPU cost is.
- Lock contention or lookup cost in `roles_for_user()`'s separate query, not investigated this phase.
- Something upstream of `user_dto()` entirely (JWT verification, middleware) — Phase 5's own per-handler breakdown already isolated the cost to `/auth/me` specifically, which argues against this, but it wasn't re-checked here.

**This is the right next step for a future phase**, and is flagged in §9/§10 below rather than guessed at further.

## 3. Existing Implementation (task-svc, as studied)

`services/task-svc/app/routes/tasks_read.py`'s `_sticky_list`: collects every `title_enc`/`description_enc`/`review_enc` blob across up to `limit` rows (default allows up to 100), calls `peek_version` + `warm_dek_versions` once while the connection is still open, releases the connection, then runs `decrypt_batch_cached` via one `asyncio.to_thread` for the whole batch. Studied directly (not copied blindly, per §2.2); its batch size is what makes the pattern pay off there and not at `/auth/me`.

## 4. Changes Implemented

**Net change to production code: none, after revert.** The implementation was built, tested for correctness, benchmarked, found to regress this call site, and reverted to its original form. What remains:

- `services/auth-svc/app/service.py`: `user_dto()`'s decrypt block is unchanged in behavior from before Phase 5.1 (still 3 sequential `await cryptor().decrypt()` calls); the surrounding comment was updated to record what was tried, measured, and why it was reverted, so a future session doesn't re-attempt the same thing without re-deriving this evidence.
- A new regression-test file was added (kept, not reverted) — see §7.

## 5. Files Modified

```
 M services/auth-svc/app/service.py                              (comment only; decrypt logic unchanged from pre-Phase-5.1)
?? services/auth-svc/tests/integration/test_user_dto_batch_decrypt.py   (new)
```

No other file was modified by this phase. `services/auth-svc/tests/test_theme_prefs.py` was briefly edited (to add fake batch-method stubs while the batched implementation existed) and reverted back to its original content once the implementation was reverted — it shows no diff against HEAD now.

## 6. Cryptographic Correctness Verification

Verified for both the (since-reverted) batched implementation and the final (original) implementation, via the new integration test file against a real, migrated, RLS-scoped scratch Postgres with the real `Cryptor`/`DevKEKProvider`:

- Correct plaintext recovered for all three fields (email, display name, avatar URL).
- Null `avatar_enc` handled (returns `None`, not an error).
- **DEK rotation**: a user whose email was encrypted under DEK version 1 and whose display name/avatar were encrypted under version 2 (after an intervening `rotate_dek`) decrypts both correctly — each field resolves independently against its own embedded key version.
- **Fail-closed on corrupted ciphertext**: a tampered GCM tag raises `CryptoError`, not a wrong or partial `UserDTO`.
- **Concurrency**: 5 different users of the same org, fetched concurrently, each get their own correct plaintext — no cross-request leakage.

No cryptographic algorithm, key-version handling, AAD, or error-handling behavior was changed at any point in this phase — the batched attempt preserved `decrypt()`'s exact semantics (confirmed via the fail-closed and rotation tests above, written specifically to probe that), and the final state is byte-for-byte the pre-existing logic.

## 7. Regression Test Results

New file: `services/auth-svc/tests/integration/test_user_dto_batch_decrypt.py` (5 tests, `integration` marker, needs Postgres):

| Test | Result |
|---|---|
| `test_user_dto_decrypts_all_three_fields_correctly` | PASS |
| `test_user_dto_handles_null_avatar` | PASS |
| `test_user_dto_survives_dek_rotation_mixed_versions` | PASS |
| `test_user_dto_fails_closed_on_corrupted_ciphertext` | PASS |
| `test_user_dto_concurrent_requests_same_org` | PASS |

Full suite runs against the final (reverted) code:

- `auth-svc` unit tests (`pytest tests/ --ignore=tests/integration`): **505 passed**, 0 failed (ran twice — once with the batched implementation in place with its test-double updates, once after revert; both green).
- `auth-svc` integration tests, the two files exercising `user_dto`/decrypt directly (`test_user_dto_batch_decrypt.py`, `test_mfa.py`): **21 passed**, 0 failed, against a fresh scratch Postgres container.
- The full `tests/integration/` directory has 30 pre-existing failures and 5 pre-existing errors, all in `test_admin_access_control.py`, `test_admin_success_paths.py`, and `test_super_admin_login.py`, all traced to the same root cause: `ModuleNotFoundError: No module named 'kafka_stuck_metrics'` when `app.main` imports `app.routing.consumer`. This package exists at `services/shared/kafka_stuck_metrics` and is used identically by `sticky-svc`, `integrations-svc`, `telemetry-svc`, and `task-svc` — it is simply not installed into this `.venv`, a pre-existing local-environment gap confirmed unrelated to this phase's change (same failures reproduce on a clean checkout with no Phase 5.1 edits applied).
- `python -m py_compile` and `python -c "import ast; ast.parse(...)"` both clean on the final `service.py`.
- Not applicable this phase: `go build`/`go vet`/`gofmt` — auth-svc is Python; no Go code was touched.

## 8. Before-and-After Measurements

**A real deployed before/after is not possible this phase** — per the brief's explicit constraint, no restart or deployment was performed, and the implementation was reverted before any deploy would have been considered anyway. Confirmed live: `/auth/me`'s p99 is still ~99ms-bucket-limited in the current Prometheus window (the still-deployed, unchanged code), i.e., there is nothing to compare against post-fix because nothing shipped.

What **was** measured — a controlled, non-production benchmark (scratch Postgres, real `Cryptor`, no artificial production load) isolating exactly the code that changed:

| Scenario | Original (3 sequential `await decrypt()`) | Batched (`asyncio.to_thread` + `decrypt_batch_cached`) |
|---|---|---|
| Isolated, warm cache, avg over 200 calls | 0.014 ms/call | 0.194 ms/call (~14× slower) |
| 50 concurrent calls, one event loop — call latency p50/p95/p99 | 0.011 / 0.055 / 0.065 ms | 6.902 / 11.452 / 11.923 ms (~600×/~200×/~180× slower) |
| Unrelated coroutine sharing the loop, p50 (iterations completed) | 0.010 ms (21 iterations) | 11.405 ms (1 iteration) |

This is a genuine before/after — of the *change*, not of the *production endpoint* (which was never touched). It directly contradicts the premise that batching would help, which is why the change was not shipped. Per the brief's own instruction ("If a reliable before-and-after comparison cannot be performed, document the limitation rather than claiming improvement"): no improvement is claimed, because none occurred — the honest result is a measured regression that was caught before deployment.

## 9. Remaining Latency Contributors

Unchanged from Phase 5 — `/auth/me`'s p99 is still ~480ms in the last live measurement, and this phase did not reduce it. §2.4 above lists the most plausible unexamined causes (DEK-cache-expiry thundering herd against a blocking KMS/Vault unwrap being the leading hypothesis if production runs `DATA_KEK_PROVIDER=kms`), explicitly flagged as the next investigation step rather than guessed at further.

## 10. Outstanding Risks

- The real root cause of the 480ms p99 is still unknown. This phase eliminated one hypothesis with direct evidence but did not replace it with a confirmed one.
- If a future phase pursues the KMS/Vault thundering-herd hypothesis, verifying it requires knowing production's actual `DATA_KEK_PROVIDER` setting, which was not checked this phase (reading `.env.prod.example`/live config was out of scope for a code-only optimization phase) — recommended as the very first step before any further implementation attempt.
- §2.3's provisional-DEK edge case is specific to this call site's write path (`PATCH /auth/me` on a brand-new org's first encrypted field) and will resurface if anyone revisits batching here — recorded so it isn't rediscovered from scratch.
- A mid-task git incident occurred and was resolved: an external `git stash` (not run by this session) briefly swept every uncommitted change in the repository — including this phase's own in-progress edit and unrelated concurrent-session work on `apps/mobile`/messaging-svc — into a stash entry, which was then partially consumed by a second concurrent operation before this session could act. The commit object was still reachable (not garbage-collected); it was re-registered as a named stash entry via `git stash store` to make it unlosable, and every non-`apps/mobile` file was restored from it by targeted `git show`/comparison rather than a tree-wide `stash pop` (to avoid conflicting with the live mobile session). The working tree was independently verified, file-by-file, to exactly match the recovered commit afterward. No destructive git command was run by this session; the recovered stash entry was left in place rather than dropped. This is recorded here as a process note, not a Phase 5.1 performance finding — no application code was affected beyond what this report already describes.

## Outcome Classification

**Not resolved.** The proposed fix (batch the three decrypt calls via the existing `task-svc` pattern) was investigated, correctly implemented, verified for cryptographic correctness, and then benchmarked — and the benchmark showed it is a regression for a batch this small, not an improvement. It was reverted rather than shipped. `/auth/me`'s p99 is unchanged from Phase 5's measurement. The value delivered this phase is negative evidence (closing off the originally-proposed fix with real numbers) plus a correctness regression-test suite for `user_dto()` that any future attempt at this optimization — or any other change to this function — can run against, plus a more plausible root-cause hypothesis (§2.4) for the next phase to pursue.

---

**Stopping here per the phase brief's explicit instruction. Phase 5.2/5.3 have not been started.**
