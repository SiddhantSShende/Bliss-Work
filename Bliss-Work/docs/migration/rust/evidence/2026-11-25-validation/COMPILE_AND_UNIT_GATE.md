# Compile + unit-test gate, 2026-11-25

**Host:** Blisswork-prod, by explicit owner authorisation on 2026-11-25 ("continue within this vm only; i authorise it").
This is an exception to the earlier "never build on prod" rule. Guardrails used: host `cargo` (no Docker, no production
container/network/Kafka touched), `systemd-run` scope capped at 12 GB RAM / 6 CPUs, `nice 10`, a watchdog that kills cargo
below 80 GB free, target dir `/home/blisswork/work/cargo-target` (36 GB peak; removed after the loop). Free disk stayed >190 GB.
Toolchain: rustc/cargo 1.100.0 (`rust-toolchain.toml`).

## Status moved
| Item | Result |
|---|---|
| Lockfile recovery | Hand-edited lock (corrupt copy kept: `Cargo.lock.handedited-corrupt`) replaced by the FROZEN lock (sha256 `fde785e2...`, verified against the handoff) + 5 new workspace members. **No external version bumps**: the "25 undocumented bumps" were artefacts of the hand edit. `cargo metadata --locked` passes. The 23 duplicate package *names* are legitimate multi-version crates and also exist in the frozen lock. |
| `cargo check --workspace --all-targets --locked` | PASS |
| `cargo clippy --workspace --exclude email-worker --all-targets --all-features --locked -- -D warnings` | PASS |
| `cargo clippy -p email-worker --all-targets --locked -- -D warnings` (default features) | PASS. `--all-features` is **not** possible: `smtp-lettre = []` has no `lettre` crate (Q-LETTRE, see below) |
| `cargo fmt --all -- --check` | PASS (rustfmt applied once, tree-wide) |
| `cargo test --workspace --locked --no-fail-fast` | first run 1225 passed / 7 failed / 129 ignored; after the fixes below, all 6 affected crates re-ran green (705 passed / 0 failed / 96 ignored) |

NOT done by this gate (still `SOURCE_IMPLEMENTED`, not validated): the `#[ignore]` Postgres/Redis/Kafka suites, differential
parity, Docker builds, cargo deny/audit, observability diff. Nothing here is PARITY_VALIDATED.

## Compile defects fixed (all were never-seen-by-rustc code)
bliss-redis private `ConnectionInfo.addr` (use `set_addr`); auth-svc 4x `query(&format!(..))` temporaries + a closure lifetime
(`admin_reads`); `ZoneRules` not `Sync` (telemetry, also broke two axum `Handler` impls); ws-gateway fan-out future not `Send`
(`router.rs::persist_chunks`: closure inside `stream::iter().buffered()`); telemetry `main.rs` use-after-partial-move;
messaging missing `IntoResponse` / `sqlx::Row` imports; `ws-gateway/frames.rs` `.expect` removed (finding F-X/ws);
`bliss-kafka` `chunks_exact` -> `as_chunks::<4>()` (murmur2; vectors still pass).
`clippy.toml`: `large-error-threshold = 256` (handler error types are 128-216 B; ~500 `result_large_err` hits).
Design-neutral lints carry `#[allow(.., reason = "..")]` (too_many_arguments, type_complexity, result_unit_err, should_implement_trait).
`clippy --fix` removed two imports used only by test modules (billing `json`, task-svc `normalize_project_name`); restored in the test modules.
Dead assignments removed in `auth-svc/aeiv.rs` and `archive.rs` (behaviour unchanged: value was never read).
`ws-gateway/ack.rs::retry_delay`: real (tiny) defect: `Duration::from_secs_f64` rounds to nearest, so a draw just below 1.0 returned exactly the window
instead of strictly below it; now floored to ns and held to `window-1`.

## The 7 unit-test failures, classified (record test errors separately from code defects)
| Test | Verdict | Evidence |
|---|---|---|
| telemetry `detail_json_matches_python_sorted_ascii_dumps` | **test wrong** | legacy `ingest.py:234` `json.dumps(.., sort_keys=True)` has default `ensure_ascii=True`; Rust output `é`/`😀` is right |
| messaging `rewrite_remaps_drops_and_sorts_like_go` | **test wrong** | Go `json.Marshal` HTML-escapes `<`/`>` to `<`/`>`; test's own comment said "HTML escaped" |
| task-svc `the_read_gate_binds_the_caller_everywhere` | **test wrong** | legacy `_AUTHORIZED_PROJECT` names `:me` 5 times; Rust SQL has 5, test expected 6 |
| telemetry `cursors_round_trip_...` | **test wrong** | payload of 69 bytes is 3-aligned: no spare base64 bits, so a changed last char is just another valid cursor. Rewritten with a 62-byte payload; decoder correctly rejects non-canonical (legacy re-encode check) |
| ws-gateway `retry_delay_is_full_jitter...` | **code defect (minor)** | see above |
| integrations-svc doctest `maintenance (line 3)` | **doc defect** | CLI usage snippet compiled as Rust; fenced as `text` |
| email-worker `transient_failures_retry_then_dead_letter...` | **test asserted a fix, code = legacy** | `worker_dlq_envelope` is a faithful port of `_to_dlq` (deny-list only); legacy test `test_dlq_never_carries_the_raw_secret_url` asserts the email survives. Test now pins legacy parity; the fixed-behaviour assertion is kept as an `#[ignore]`d test pending **Q-LEGACY-FLAWS** (owner) |

Also checked: ws-gateway bin const `MAX_PUSH_RECIPIENTS` was unused, but the 50 000-recipient cap (Go `MaxBatchRecipients`) is enforced in `push.rs::authorize_batch` (413 `too_large`, unit-tested). Duplicate removed; no parity gap.

## Open
* **Q-LETTRE:** adding `lettre` was blocked by the permission check pending an explicit instruction; `smtp-lettre` therefore still uncompiled, `lettre_transport.rs` never compiled.
* **Q-LEGACY-FLAWS** now has a concrete test waiting on the owner's answer.
* Evidence binds to the source hashes in `SOURCE_SHA256_after_gate.txt`; full change set vs the pre-validation backup in `changes-since-pre-validation-backup.diff`.
