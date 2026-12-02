# BlissWork Rust donation parity report

Date: 2026-11-28. Author: fork C (read-only inventory of `rust-services/**`; no cargo, no build, nothing compiled or run).

## Verdict

**Rust parity is NOT claimed and cannot be.** Nothing in `rust-services/` was compiled or tested for this report, and the
Rust `billing-svc` / `auth-svc` implement the **previous** donation design (AEIV-hosted checkout), not the approved one
(BlissWork-owned Razorpay USD orders). Both services are therefore kept **out of the production request path** (see
"How Rust is kept out of production").

## Which implementation serves production today (verified)

| Evidence | Finding |
|---|---|
| `docker ps` on this host | `task-board-prod-auth-svc-{1,2}` = `task-board/auth-svc:3d28c0ce`, `task-board-prod-billing-svc-{1,2}` = `task-board/billing-svc:3d28c0ce` (no `-rust` suffix) |
| `.deploy/rust-active` (written only after a fully healthy deploy) | `doc-converter integrations-svc telemetry-svc sticky-svc sticky-relay email-worker` — **no auth-svc, no billing-svc** |
| `Makefile` `RUST_DEFAULT_SERVICES` (uncommitted working tree, before this change) | had **added** `auth-svc billing-svc task-svc notification-svc` — i.e. the *next* plain `make prod-deploy` would have swapped both services to Rust |
| `docker-compose.rust.d/{auth,billing}-svc.yml` | exist (untracked); image `task-board/<svc>-rust:<tag>`, same service name, so Rust and Python are interchangeable under the Caddy upstream |

So production runs **Python** for both services; the risk was the pending default list, not the current state.

## Capability matrix (required by the donation spec)

`Python` = `services/billing-svc` + `services/auth-svc` as they are in the working tree (written, **also never run**; see the
test report). `Rust` = `rust-services/{billing-svc,auth-svc}` as read from source.

| # | Capability | Python (new design) | Rust |
|---|---|---|---|
| 1 | Create donation, integer minor units, idempotency key | yes (`routes/donations.py`) | yes, but inserts `payment_provider = 'aeiv'` (old flow); `routes/donations.rs` |
| 2 | Presets $1/$5/$10/$25 + custom, backend min/max | `GET /donations/config`, `DONATION_MAX_USD` | `GET /donations/limits` only; no `/config` |
| 3 | USD Razorpay order creation (`razorpay_usd`) | `donation_service.create_checkout`, `razorpay.create_order(currency="USD", api_only=True)` | **missing.** `razorpay.rs` has `create_order` for INR credit purchases only; no donation caller |
| 4 | Checkout payload / key id exposure / enable gating (`DONATIONS_ALLOW_LIVE`, key mode) | `donations_checkout_state`, `checkout_payload` | **missing** (no `DONATIONS_ALLOW_LIVE`, no `DONATIONS_PAYPAL_ENABLED`, no `razorpay_api_ready`) |
| 5 | Verify browser callback (checkout signature, then independent Razorpay fetch) | `verify_checkout` → `sync_donation` | **missing** for donations (`verify_checkout_signature` exists for credit purchases) |
| 6 | Refresh / cancel / receipt endpoints | `donation_payments.py` | **missing** (router comment: "no `confirm`: AEIV settles donations") |
| 7 | State machine (pending, processing, completed, failed, cancelled, partially_refunded, refunded, disputed) | `donation_state.py` (pure, unit-testable) | **missing.** Rust vocabulary is the 0011 set (`pending/completed/failed/refunded/partially_refunded/disputed`); no `processing`/`cancelled` |
| 8 | Settlement from Razorpay's own report (`sync_donation`) | yes | **missing.** `donation_sync.rs` applies an AEIV *snapshot by version* (trusts the snapshot) |
| 9 | Operator refund (idempotent, provider-status driven) | `refund_donation`, `POST /admin/donations/{id}/refund` | **missing** (no `create_refund`, no `get_refund`) |
| 10 | Refund/dispute tables + `support_donation_provider_events` | migration `0012` | **missing in code** (the Rust image bundles the Python migrations, so it would *apply* 0012, but nothing reads the new tables) |
| 11 | Disputes (open/won/lost/closed) | `upsert_dispute`, `get_dispute` | **missing** |
| 12 | AEIV event → trigger independent fetch (hints) | `donation_events.py` + `POST /internal/v1/billing/donations/events` | **missing.** Rust `donations_internal` has `pending`, `{id}`, `apply` only |
| 13 | AEIV signature verification (`t=…,v1=…`, ±300 s, constant-time, multi-key) | `auth-svc/app/billing/signing.py` | present for the subscription webhook (`auth-svc/src/routes/billing.rs`, `aeiv.rs`); not re-checked against the new receiver changes |
| 14 | Event store-first / dedupe / 200-vs-503 semantics | `aeiv_webhook.py` + `billing/events.py` (donation routing changes are fork A's) | present for the old `donation.*` snapshot events only |
| 15 | Reconciliation of unsettled donations from Razorpay | `reconcile_donations`, `jobs/run_donation_reconciliation.py` | **missing.** Rust `billing_sync.rs` reconciles AEIV-hosted pending donations via AEIV's pull API (retired design) |
| 16 | Audit trail (`support_donation_transitions` with trigger/actor/provider status/note) | `_transition` writes the extended columns | writes the old columns only |
| 17 | Idempotent duplicate-event / replay protection | `support_donation_provider_events.event_id` PK | `billing_events` (subscription) / version ordering (old donations) |
| 18 | Retire AEIV hosted checkout (handover token, `billing_handover_tokens` donation purpose) | owner of auth-svc changes: fork A | **still present**: `auth-svc/src/donation.rs`, hand-over route in `routes/billing.rs` |
| 19 | Rust tests | n/a | `billing-svc/tests/postgres.rs` covers the *old* donation flow only; **never run for this report** |

## Missing components list (to reach parity)

1. billing-svc: `razorpay_usd` order creation + checkout payload, verify/refresh/cancel/receipt routes, `/donations/config`.
2. billing-svc: port of `donation_state.rs` (pure) with the same derivation table; `donation_service` equivalents (`sync_donation`, refunds, disputes).
3. billing-svc: `create_refund`, `get_refund`, `get_dispute`, `list_payment_refunds`, `api_only` readiness (`razorpay_api_ready`) in `razorpay.rs`.
4. billing-svc: `POST /internal/v1/billing/donations/events` + `donation_events` (hint harvest, resolution, store-first, retry semantics).
5. billing-svc: reconciliation job and a timer for it; provider-event sweeper (`reprocess_open_events`).
6. billing-svc config: `DONATIONS_ALLOW_LIVE`, `DONATIONS_PAYPAL_ENABLED`, `DONATION_RECONCILE_*`, `RAZORPAY_DIRECT_WEBHOOK_ENABLED`, `DONATIONS_AEIV_HOSTED_SYNC_ENABLED`.
7. auth-svc: retire the hand-over route and `donation.rs`; forward Razorpay-routed events to billing-svc `/events`; 410 for hosted-sync.
8. `py_migration_checksums.json` must list billing `0012` (see below) or `rust_ledger_checksums…`/`the_reference_covers_every_migration_file…` fail.
9. Compile (`cargo build`, `cargo clippy`, `cargo test`) and run the Postgres integration tests on a **dev host**, then a differential test against the Python service with Razorpay mocked.

## Migration checksum file

`rust-services/crates/bliss-db/tests/data/py_migration_checksums.json` **does not contain** `billing-svc/migrations/0012_donations_blisswork_razorpay.sql`
(it ends at `0011_donations_via_aeiv.sql`). `bliss-db/tests/migration_checksums.rs::the_reference_covers_every_migration_file_currently_in_the_tree`
will fail until it does.

I ran the repository's generator (`gen_py_migration_checksums.py`, pure file I/O) in a throwaway offline `python:3.13-slim`
container with `services/` mounted read-only. Result: 171 files; compared with the checked-in JSON the **only** difference is the
added key `billing-svc/migrations/0012_donations_blisswork_razorpay.sql` =
`3b06bdab94ea7d3abcede496f9bd58b5aa05c39f189af7eeb1d4b13a27289934`; no existing checksum changed. Because this fork treats
`rust-services/**` as read-only, the regenerated file was **not** written into the tree; it is at
`/tmp/claude-1000/-home-blisswork-projects-Bliss-Work/036757b8-7702-4151-a840-4a09db81690d/scratchpad/new_checksums.json`.
To apply: `cp` that file over `rust-services/crates/bliss-db/tests/data/py_migration_checksums.json`. If migration 0012's SQL changes
again, regenerate (the checksum is of the exact file text).

Note: the Rust billing image copies `services/billing-svc/migrations` and runs them under the same advisory lock and ledger, so a Rust
boot against this database would apply 0012 the same way Python does.

## How Rust is kept out of production

1. **Source-controlled default list.** `Makefile` `RUST_DEFAULT_SERVICES` no longer contains `auth-svc` or `billing-svc`
   (now: `doc-converter integrations-svc telemetry-svc sticky-svc sticky-relay email-worker task-svc notification-svc`).
   `make prod-deploy` therefore builds and runs Go/Python for both. Verified with `make -pn`: `DEPLOY_RUST_SERVICES` omits them.
2. **CI policy.** `scripts/ci/check-rust-first.sh` requires every non-default service to have an approved, dated exception;
   `docs/migration/rust/RUST_APPROVED_EXCEPTIONS.txt` now lists `auth-svc` and `billing-svc` (review-by 2026-12-31) pointing at this report.
   `bash scripts/ci/check-rust-first.sh` → `rust-first policy OK: 13 services, 8 Rust defaults, 5 approved exceptions`;
   `bash scripts/ci/check-rust-first.test.sh` → `11 passed, 0 failed` (three cases that used `auth-svc` as their example Rust default now use `task-svc`).
3. **Not covered:** an operator can still force Rust with `make prod-deploy RUST_SERVICES="… auth-svc billing-svc"`. The
   per-service fallback only catches a failed build or unhealthy container, **not** a behavioural difference — a Rust billing-svc
   would boot healthy and then 404 `/donations/{id}/checkout`. Do not pass those names until the missing components above are ported and tested.
4. If a Rust billing-svc ever ran against the 0012 schema anyway: its `POST /donations` creates `payment_provider = 'aeiv'` rows that
   nothing can pay after the hosted checkout is retired; rows from the new flow would be invisible to its sync. No data would be destroyed.

## Docs that still say the Rust defaults include auth/billing (not edited here)

`docs/migration/rust/MIGRATION_STATUS.md`, `RUST_COMPLETE_MIGRATION_AUDIT.md`, `RUST_MIGRATION_FINAL_STATUS.md` (other sessions' uncommitted
edits). `docs/deployment/rust-first.md` line 14 was corrected.
