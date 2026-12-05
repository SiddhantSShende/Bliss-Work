# Rust auth-svc deployment guard

**Status:** active since 2026-12-04. **Python `services/auth-svc` is the authoritative auth-svc.** The Rust port (`rust-services/auth-svc`) must not
become a deployment target until independent parity is demonstrated and explicitly approved.

## Why

The Rust port is "written without a compiler; never compiled or executed" (`rust-services/auth-svc/src/aeiv.rs:24`) and lacks what the AEIV
subscription lifecycle depends on: payment-evidence validation (`snapshot_rules`, the `subscription_payments` ledger, reused-reference and
seat-payment checks), BlissWork-calculated expiry, the deleted-terminal rule, pull-snapshot organisation binding, the 3-day reminder, the
fail-closed deletion executor, the durable AEIV deletion notice and the post-deletion event handling. A Rust deploy would activate paid access
that Python denies. `docker-compose.rust.d/auth-svc.yml` exists and, before this guard, `make prod-deploy RUST_SERVICES="… auth-svc"` selected it.

## What is blocked, and where (three layers)

| Layer | Mechanism | Blocks |
|---|---|---|
| Parse time | `Makefile`: `RUST_BLOCKED_SERVICES := auth-svc`; `$(error RUST AUTH-SVC GUARD …)` when `auth-svc` appears in `RUST_SERVICES`, `RUST_DEFAULT_SERVICES` or `.deploy/rust-active` (`RUST_ACTIVE_NOW`) and no approval record exists | any `make` invocation that would select it (including `RUST_SERVICES="a auth-svc"`) |
| Deploy time | `rust_apply_args` (the single place that layers `docker-compose.rust.d/<svc>.yml`) `die`s for `auth-svc` without approval | a state-file or script path that reaches the overlay without going through the parse check |
| CI | `scripts/ci/check-rust-first.sh` fails if the Makefile lost the guard (variable, or either check) or if `auth-svc` is a Rust default without approval; `scripts/ci/check-rust-first.test.sh` has 12 cases incl. parse-only `make` runs | someone deleting the guard or adding auth-svc to the defaults |

The guard is parse-only to test: the tests run `make -n help …`, never a deploy.

## How the guard is lifted (not now)

Create `docs/migration/rust/RUST_AUTH_SVC_PARITY_APPROVAL.txt` containing non-empty lines

```
Approved-By: <named reviewer / owner>
Parity-Report: <path to an independent parity report>
```

**Do not create it** until an independent parity run exists for: payment-evidence rules (`pay_` + alphanumerics, ledger, reuse), expiry calculation,
seat-payment rule, `subscription.deleted` semantics and terminality, organisation binding, reminder/grace/suspension boundaries, the deletion
executor's gates (AEIV + backup), the durable deletion notice, post-deletion event handling, and the Redis suspension flag. Empty or partial
values do not lift it (tested). Registry/preloaded (release-*) deploys were already legacy-only.

## Not covered (stated)

`scripts/apply-memory-reservations.sh` reads `.deploy/rust-active` only to compute memory reservations; the parse-time guard still stops any `make`
run when that file names `auth-svc`. Nothing here changes the Rust code, other Rust services, or `RUST_APPROVED_EXCEPTIONS.txt` (auth-svc remains an approved exception, review-by 2026-12-31).
