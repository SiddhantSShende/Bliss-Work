# BlissWork donations: auth-svc side (fork A, 2026-11-28)

Scope: `services/auth-svc/**` only. No commits, no deploys, no restarts, no secrets, no network calls to AEIV or Razorpay.
Status: source changed and tested against a scratch Postgres/Redis; **not deployed**.

## What AEIV's contract is, and is not (read this first)
AEIV's Razorpay-routing source, event builder/signer/outbox and `razorpay-routing-vectors.json` are **not on this host**.
Verified and reused: the signed-envelope scheme already in the repo (`{id,type,api_version,created_at,data}`,
`X-AEIV-Key-Id` / `X-AEIV-Signature` = HMAC over `"<t>." + raw body`, ±300 s, `signing.verify_event_signature`).
**Not verified:** AEIV's event names, `data` field names, and the order `notes` keys. So the receiver is key-name agnostic: an event is
recognised as "about a donation" only by Razorpay id *shapes* (`order_/pay_/rfnd_/disp_`) or a `donation_id` UUID anywhere in `data`
(`app/billing/donation_hints.py`, mirrors billing-svc `donation_contract.harvest_hints`). The synthetic fixture
`tests/fixtures/aeiv/synthetic_envelopes.json` is **BlissWork-authored guesses (`"_synthetic": true`), not AEIV's contract.**
`tests/integration/test_aeiv_vector_compat.py` runs the *real* vectors the moment they exist at
`tests/fixtures/aeiv/razorpay-routing-vectors.json` (or `AEIV_ROUTING_VECTORS=<path>`); until then it **skips with
"AEIV vectors not available on this host"**. AEIV compatibility is therefore **unproven**.

## Behaviour now
| Path | Behaviour |
|---|---|
| `POST /v1/integrations/aeiv/billing/webhook` (unchanged route/signing) | raw body, key by `X-AEIV-Key-Id`, constant-time HMAC, ±300 s; 401 + nothing stored on failure; store first, duplicate = no-op 200; 503 only if it could not store |
| `subscription.*` events | unchanged path (`events._apply`) |
| non-subscription event **with** Razorpay hints | stored, then forwarded to billing-svc (below); marked done only on `processed`/`ignored`/`duplicate` |
| legacy `donation.*` event **without** hints | kept, status `stale`, note "retired: AEIV-hosted donation event recorded, not applied"; not applied anywhere, not alerting |
| any other event without hints | kept, status `conflict`, "unsupported event type" (visible to a person, nothing guessed) |
| billing-svc down / 5xx / 429 / 401 / 403 / 404 / 405 / bad answer / outcome `retry` | stays queued (`failed`, back-off, retried by `billing_sync` step 2 via `events.process_pending`); webhook still answers AEIV 200 |
| billing-svc 400 / 413 / 422 | permanent refusal of that payload: `conflict` + note, not looped |
| `POST /auth/billing/donations/handover` | **410 Gone**, code `DONATION_HANDOVER_RETIRED`; mints no token, returns no AEIV URL, calls nothing |
| `GET /auth/billing/donations/availability` | `{"available": false, "deprecated": true, "configUrl": "/api/v1/billing/donations/config"}` (a deliberate `false`: an old cached client must never offer a hosted flow that no longer exists) |
| `billing_sync` job | no donation pull / `reconcile_donations` (moved to billing-svc against Razorpay); `stats.donations = "retired_moved_to_billing_svc"` (so no `blisswork_billing_sync_donations_*` series is emitted); `donation_events_attention` now counts non-`subscription.*` events in conflict/orphaned/failed in the last 7 days. Subscription reconciliation and the lifecycle tick are untouched |

## Contract sent to billing-svc (exact)
`POST {BILLING_INTERNAL_BASE}/internal/v1/billing/donations/events`, header `X-Internal-Token`, JSON body:
```json
{"eventId": "<envelope id exactly as delivered>", "eventType": "<envelope type>", "data": { "<the envelope data object, untouched>" }}
```
Expected answer `200 {"outcome": "processed"|"ignored"|"duplicate"|"retry", "donationId"?: "<uuid>"}`. Any other word, a non-JSON/non-object
body, or any status other than 400/413/422 failures keeps the event queued. auth-svc never decides a donation state.
billing-svc must be idempotent on `eventId` (the same event can be sent more than once: webhook, feed replay, retry).

## Files
Changed: `app/billing/events.py` (dispatch), `app/billing/billing_svc_client.py` (`forward_donation_event`; removed `get_donation`/`list_pending`/`apply_snapshot`),
`app/billing/donation.py` (hand-over token builder removed; only `LEGACY_EVENT_TYPES`), `app/routes/billing_donation.py` (retired),
`app/billing/reconcile.py` (`reconcile_donations` removed), `app/billing/aeiv_client.py` (`get_donation` removed), `app/jobs/billing_sync.py`, `app/config.py` (comments only),
`tests/aeiv_sim.py` (records non-subscription events without crashing). New: `app/billing/donation_hints.py`, `tests/fixtures/aeiv/synthetic_envelopes.json`,
`tests/test_donation_hints.py`, `tests/integration/test_aeiv_vector_compat.py`. Rewritten for the new contract: `tests/integration/test_donation_flow.py`,
`tests/integration/test_aeiv_feed_donation_events.py`. No migration added (existing `billing_events` statuses sufficed); `billing_handover_tokens` rows of purpose `donation` are history and untouched.

## Operational notes
* `AEIV_EVENT_SECRETS` verifies the donation events too; `AEIV_API_SECRETS` is still needed for the subscription integration and the events-feed pull only.
* `DONATION_RECONCILE_*` settings in auth-svc are now unused (kept so existing env files load). `donations_enabled` here no longer gates anything; billing-svc owns that switch.
* Alert rules `infra/.../donations.yml` that reference `blisswork_billing_sync_donations_errors/unapplied` can no longer fire (series gone) -- infra is out of this fork's scope; the owner of infra should replace them with billing-svc's own reconcile metrics.
* The retry cadence for a queued event is the 15-minute `billing_sync` tick (plus the in-request attempt). If faster recovery is wanted, billing-svc's own reconciliation against Razorpay is the backstop.
* Rust `auth-svc` (`rust-services/auth-svc/src/routes/billing.rs`) still implements the old hosted flow: not touched here, out of scope; keep it off the production path for donations until ported.

## Tests (scratch containers only; repo mounted read-only; removed afterwards)
Image `bw-authsvc-test:scratch` (python:3.13-slim + auth-svc requirements), Postgres 17 + Redis 7 on a private network, `--memory` capped.
* Baseline before the change (12 AEIV/billing files): 255 passed, 2 failed (a Redis-dependent test with no Redis, and a rate-limit state leak that passes when its file runs alone).
* After: those files + new ones: **247 passed, 2 skipped** (the two skips = missing real AEIV vectors), with Redis available.
* Unit tree `tests --ignore=tests/integration`: 639 passed. Integration tree (`tests/integration`): **638 passed, 2 skipped, 5 errors**; the 5 errors are all `test_admin_success_paths.py`, which starts its own testcontainers Postgres and cannot reach a Docker socket from inside the scratch container (environmental, unrelated to donations). The Redis-dependent `billing_sync_job` test passed once a scratch Redis was supplied via `AUTHZ_TEST_REDIS_URL`. `tests/` and `tests/integration/` cannot be collected in one pytest run (pre-existing duplicate `test_super_admin_login.py` basename), so they were run as two trees.
* Not runnable here: anything against real AEIV or Razorpay; the real routing vectors.
