# R7: refresh-token reuse detection can be bypassed by a concurrent burst

Status: **OPEN. Awaiting owner approval. No behaviour has been changed in Python or Rust.** The fix, when approved, must be made in **both** implementations at the same time (a Rust-only fix is forbidden by the owner). Date 2026-11-28. Evidence tags: **[src]** read from source, **[ran]** executed.

## 1. Python behaviour [src]

`services/auth-svc/app/service.py` `rotate_refresh_token` (about lines 800-900):

1. Locks the presented token's row: `SELECT ... FROM refresh_tokens WHERE token_hash = :hash FOR UPDATE`. Concurrent refreshes with the SAME token therefore run one after another.
2. If the row is already `revoked` or has `rotated_to` set, it is a replay. The replay is tolerated ("fresh replay", a legitimate double-submit) only when the successor row (a) is not revoked, (b) `is_latest_in_family` is true, meaning `NOT EXISTS (SELECT 1 FROM refresh_tokens later WHERE later.family_id = :fam AND later.issued_at > successor.issued_at)`, and (c) `now - successor.issued_at <= REFRESH_REPLAY_GRACE`. Otherwise the whole family is revoked and `RefreshError("reused")` is raised.
3. A tolerated replay mints a sibling token. The stale row's `rotated_to` is written at most once (`AND rotated_to IS NULL`).
4. `refresh_tokens.issued_at` is `timestamptz NOT NULL DEFAULT now()` (`services/auth-svc/migrations/0001_init.sql:50`). In PostgreSQL `now()` is the **transaction start time**, not the time the row is inserted.

The code comment states the intent: after one grace replay has minted a sibling, a second replay must NOT look fresh ("anchors the check to the original rotation event").

## 2. Rust behaviour [src]

`rust-services/auth-svc/src/service.rs` `rotate_refresh_token` (about lines 633-740) is a line-for-line port: the same `FOR UPDATE` on the presented token, the same `is_latest` / `within_grace` successor query (`later.issued_at > refresh_tokens.issued_at`), the same `rotated_to IS NULL` guard, and the same `DEFAULT now()` column (the migration files are shared and unchanged). So the weakness is **inherited, not introduced**. *Python was not executed under a burst in this work; the equivalence is from reading the two implementations. A differential burst test would turn that into evidence (see section 6).*

## 3. Mechanism

The row lock orders the concurrent transactions by when they **acquire the lock**, but `issued_at` records when each transaction **started**. A transaction that started earlier but acquired the lock later stamps its sibling with an `issued_at` that is EARLIER than the first successor's. For the next waiting transaction `later.issued_at > successor.issued_at` is then false, `is_latest_in_family` stays true, and another sibling is tolerated. The intended invariant, "at most one grace replay per rotation", is therefore not guaranteed for transactions that overlap.

## 4. Reproduction

* **[ran]** Rust, throwaway Postgres 17: `auth::concurrent_refreshes_with_one_token_never_error_stay_in_one_family_and_the_family_ends_revoked` (agent worktree, `tests/postgres/auth.rs`): a signup, then N=8 simultaneous `POST /auth/refresh` carrying the **same** refresh token. Observed 3 successes of 8 (not at most 2); no 5xx; every token stays in one family; the family is revoked when the burst finishes. The exact count varies run to run.
* **Not run:** the same burst against the legacy Python service.
* Manual form: obtain a valid refresh cookie; send 8 parallel refresh requests; count 200 responses and inspect `refresh_tokens` for the family afterwards.

## 5. Security implications

* An attacker who holds a **current** refresh token (stolen cookie) and races the legitimate client can obtain more than the single tolerated sibling session before reuse detection revokes the family. In the burst test the family ends revoked, which also kills the siblings; the exposure window is the burst itself plus the lifetime of any access tokens already minted (access tokens are not revoked individually; `authz_version` bumps invalidate them only where that mechanism applies).
* It does not allow minting tokens indefinitely: the next stale-token use, or the end of the burst, revokes the family.
* Severity (assessment, not measured exploitability): low to moderate. It weakens, but does not remove, replay detection. It is not a Rust regression.

## 6. Atomic correction design (for owner approval; applies to Python AND Rust)

Preferred, minimal and atomic: record the grace replay on the stale row **under the lock already held**.
1. Add a nullable column `refresh_tokens.replay_granted_at timestamptz` (a migration shared by both services, so it must be backward compatible with running legacy replicas: nullable, no default).
2. In the replay branch: `UPDATE refresh_tokens SET replay_granted_at = clock_timestamp() WHERE id = :stale AND replay_granted_at IS NULL RETURNING ...`. Only the first replay gets a row back; every other replay finds it set and revokes the family. This depends only on the row lock, not on timestamps, so it holds for any interleaving.
3. Keep the successor/grace checks as a second condition (`within_grace`), but drop `is_latest_in_family` as the uniqueness mechanism.

Alternative with no migration: generate `issued_at` with `clock_timestamp()` when the token is inserted. That orders siblings by insertion time, which matches the lock order, but relies on clock monotonicity and still leaves a theoretical equal-timestamp case. Less robust; not recommended.

## 7. Required regression tests (to be written when approved)

1. Strengthen the existing burst test to assert **at most 2 successes** (one rotation plus at most one grace replay) and that the family is revoked afterwards, repeated across many bursts and several concurrency levels.
2. Sequential replay: first replay inside the grace window tolerated once, second revokes (exists; keep).
3. Interleaving test with controlled start times: a transaction that starts before another but acquires the lock after it must not obtain a second sibling.
4. **Differential**: the same burst against the Python service and the Rust service on identical databases; compare the invariants (successes at most 2, family revoked, no 5xx), not exact counts.
5. A migration test: the new column is nullable and the legacy code still works with it present (rolling deploy safety).

## 8. Decision needed

Approve (a) the design in section 6 and (b) making the change in Python and Rust together. Until then R7 stays open and the burst test deliberately asserts only the safe invariants.
