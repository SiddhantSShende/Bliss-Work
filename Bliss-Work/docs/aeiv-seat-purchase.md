# AEIV additional-seat purchase

**Audience:** BlissWork operators, release owners and engineers who run, enable, debug or extend the "Add seats" feature.
**Purpose:** how an organisation admin buys additional member seats on a running AEIV subscription, what BlissWork checks before granting them, how to enable, recover and roll back the feature, and what is still not covered.

**Status (2026-12-30):** BlissWork's half of the **canonical contract** (`aeiv-seat-contract-reconciliation-final.md` section 3) is **Implemented / verified** against the in-repo simulator, real PostgreSQL and AEIV's archived token verifier (committed in `d8386099`, 2026-12-22). **Not run against a real AEIV or Razorpay.** AEIV's own half (the added `change_payment` fields, the stored `checkout_request_id`, the purchase-basis snapshot, its acknowledgement handling) lives in the AEIV repository and is **not** implemented here; until it ships, a real AEIV confirmation is refused by BlissWork as a `conflict` (fail closed, a mismatch never grants seats). **Deployed: unknown**: the feature flag defaults off and the production applied-migration ledger was not read (see "Production prerequisites"). Implementation, acknowledgement contract, recovery and verification record: `aeiv-seat-final-remediation.md`.

## Ownership (unchanged)

| AEIV | BlissWork |
|---|---|
| hosted checkout, price, incremental payment, Razorpay verification, subscription quantity update, signed confirmation | subscription record, `member_limit`, invitations, entitlement, expiry/renewal |

BlissWork never sends or computes a price. It never handles a card. Existing seat enforcement is reused unchanged: `entitlement.reserve_seat` (organisation row `FOR UPDATE`; `active_members + reserved_invitations + n <= member_limit`; 403 if suspended, 402 if over limit) at invite creation, invite acceptance and member activation (`invites_service.py`, `members_service.py`), and `release_seat`; raising `member_limit` is therefore all a purchase has to do. Creating a new invite for an email that already has a pending invite releases the old reservation first.

## End-to-end flow

1. Admin presses **Add seats** (visible only when `GET /auth/billing/status` says `canAddSeats`; `packages/app/src/routes/Subscription.tsx`, `AddSeatsDialog`, strings under `subscription:addSeats.*`), enters how many seats to **add**, and confirms.
2. `POST /auth/billing/handover` `{purpose:"add_seats", requested_seats:N}` (`N` 1..1000). The server (admin re-verified in the DB; complimentary / trial / lapsed / cancelling subscriptions refused) records a **seat request** whose id is the token's `jti`, bound to the organisation and to its current `aeiv_subscription_id`, and returns AEIV's URL (`<AEIV_BILLING_PAGE_URL>/add-seats?session=<token>`; token claims and field rules: contract section 3.1). BlissWork's own browser API calls the number `requested_seats`; that name never leaves BlissWork.
3. Browser goes to AEIV's hosted checkout. AEIV prices and collects the incremental payment on Razorpay.
4. AEIV sends a signed `subscription.updated` webhook carrying `change_payment` (contract section 3.2, annotated example there).
5. BlissWork verifies signature + event identity, validates everything in the table below, and **only then** raises `member_limit`, in one transaction with the ledger row and the closing of the seat request.
6. Admin returns (`?billing=return`). The return changes nothing: the page polls status, and after 30 s (`FALLBACK_AFTER_MS` in `useSubscription.ts`) asks the server to pull AEIV's snapshot (`POST /auth/billing/refresh`). A pulled snapshot showing the new quantity without evidence is recorded as **pending** (`{applied:false, result:"seat_purchase_pending"}`), not applied. The UI shows "Seat purchase pending" (for 24 h after the request, `PENDING_WINDOW_HOURS`) until step 5 happens.
7. A delayed or failed webhook is recovered by the existing paths: AEIV retries; the worker retries `failed` events with back-off; `billing-sync` reads the event feed (forward walk + replay window). All go through the same idempotent apply.

**Seat ceilings:** 1000 total on a monthly and on an annual subscription (`AEIV_MAX_SEATS_MONTHLY`, `AEIV_MAX_SEATS_ANNUAL`, default 1000 each); `canAddSeats` / `maxAdditionalSeats` / `SEAT_LIMIT_EXCEEDED` use the subscription's own plan; a confirmation that would take it past the ceiling is refused. `AEIV_MAX_SEATS` (default 10000) is only the sanity bound for a quantity inside any snapshot.

## What BlissWork checks (any failure → event stored as `conflict`, HTTP 200 to AEIV, nothing applied, platform alert)

| rule | where |
|---|---|
| signature, key id, ±300 s, event id uniqueness (duplicate = no-op) | webhook receiver (unchanged) |
| `change_payment` only on `subscription.updated`; never together with `payment`; subscription not set to end (`cancel_at_period_end`) | `snapshot_rules.check` |
| reference is a Razorpay id (`AEIV_PAYMENT_REFERENCE_PATTERN`); `status == captured`; amount > 0; currency = snapshot currency | `snapshot_rules` |
| `operation_id`, `checkout_reference` well-formed AEIV ids; `paid_at` ISO UTC | `snapshot_rules` |
| `previous_quantity + additional_qty == new_quantity == snapshot.quantity` (all three required) | `snapshot_rules` |
| subscription already payment-verified, same id, status active & access-granting | `snapshot_rules` |
| paid period, plan and renewal date **unchanged** | `snapshot_rules` |
| organisation resolves; no live complimentary grant (never converted) | `events._apply` (unchanged) |
| stored seats == `previous_quantity`; stored + `additional_qty` == `new_quantity`; capacity rises; total within the plan ceiling | `events._seat_purchase_problem` |
| payment reference never seen before (any subscription; ledger or `last_payment_reference`); `operation_id` never applied before | same |
| `checkout_request_id` names a request BlissWork issued, for this organisation and this subscription, still pending, for exactly `additional_qty` (row locked `FOR UPDATE`) | same |
| currency equals the currency already billed on this subscription | same |
| version ordering / stale / other-organisation / deleted-subscription guards | `events._apply` (unchanged) |

Atomicity: the `member_limit` update, the `subscription_payments` row (unique per subscription+reference), the seat request's `pending → applied` (storing AEIV's `operation_id`, `checkout_reference`, `paid_at`) and the supersession of any other still-pending request for the subscription happen in one transaction under the organisation's subscription row lock. Unique indexes on `subscription_seat_requests.payment_reference` and `.operation_id` are a second barrier. Failure rolls everything back; the event is `failed` and retried.

## Behaviour changes to existing rules

* **The payment-reference-only seat increase is removed.** A quantity increase now needs EITHER a correlated `change_payment` OR a renewal (paid period extended **and** a new `payment` for the new amount, the way AEIV bills a scheduled quantity at its next renewal). A higher quantity with only a new `payment.reference`, no period extension and no `change_payment` is a `conflict` on a webhook and on a pulled snapshot alike, whether or not a seat request exists. The setting `AEIV_SEAT_INCREASE_REQUIRES_CHANGE_PAYMENT` no longer exists.
* A pulled snapshot (refresh / billing-sync) **never grants seats on its own**: AEIV's snapshot does not carry `change_payment`. With a seat request pending it is recorded `processed` ("seat purchase pending", the event version is not consumed); the confirming event, read from AEIV's **event feed**, supplies the evidence under its original id.
* The webhook reply is still `200 {"received": true}` (a 4xx would park the event dead) but carries `X-BlissWork-Event-Status`, always one of `applied` | `duplicate` | `received` | `conflict` | `orphaned` | `failed`, plus `X-BlissWork-Event-Outcome` (a reason code). For an event with `change_payment`, `applied` means the seats were granted by that very delivery. AEIV must read it and must never treat a missing, empty or unknown value as delivered (AEIV-side change; vocabulary and sender behaviour: final remediation doc, section 5).
* A refused (`conflict` / `orphaned` / `failed`) event is **not** final: it can be re-evaluated against its original stored payload, by an operator (below) or by AEIV re-delivering the same event id (final remediation doc, section 6).
* New seat purchases are behind the server-side flag `AEIV_ADD_SEATS_ENABLED` (default **false**); already-paid purchases are still reconciled.
* Quantity decreases, cancel toggles, renewals and other non-financial updates are unchanged; complimentary grants are never changed or converted.

## Data

auth-svc migration `0046_subscription_seat_requests.sql` (rollback `services/auth-svc/rollback/0046_subscription_seat_requests_down.sql`; **not applied to production as of 2026-12-22**; amended in place because it had never been applied outside disposable test databases): `billing_handover_tokens.purpose` also allows `add_seats`; new org-isolated table `subscription_seat_requests` (`request_id` = jti, `org_id`, `admin_id`, `aeiv_subscription_id`, `base_quantity`, `requested_seats`, status `pending|applied|superseded`, `payment_reference`, `applied_event_id`, AEIV's `operation_id`, `checkout_reference`, `paid_at`; check constraint ties `applied` to its evidence; unique partial indexes on `payment_reference` and `operation_id`). Retained when an organisation is purged, like the other billing tables. auth-svc migration `0047_billing_event_attempts.sql` (additive; rollback `…/rollback/0047_billing_event_attempts_down.sql`; not applied to production as of 2026-12-22): audit history of re-processing attempts. (The messaging service has unrelated migrations with the same numbers.) Existing billing tables the flow relies on: `organization_subscriptions`, `subscription_payments` (unique `(aeiv_subscription_id, payment_reference)`), `billing_events` (inbox, event id primary key), `billing_handover_tokens` (audit; `jti` is now read back by the seat-request correlation, resolving the earlier finding PAY-M1 "no checkout-to-payment correlation" for seats).

## Operational instructions

**Enable / disable (the kill switch).** **[AUTH][WRITE]** Set `AEIV_ADD_SEATS_ENABLED=true|false` in the host's `.env.prod`, then recreate auth-svc (env comes from `env_file`; no compose change). Off: `add_seats` handover returns **403 `ADD_SEATS_DISABLED`** (nothing minted or stored), `canAddSeats` is false so the UI action disappears; other hand-over purposes, `/refresh` and the receiver (which still reconciles an already-paid purchase) are unaffected. Keep it **false** until AEIV's half has passed Razorpay test-mode validation; then enable for one internal organisation first.

**Handover error codes (browser API).** `403 ADD_SEATS_DISABLED` (flag off); `409 SEAT_PURCHASE_UNAVAILABLE` (trial, lapsed, cancelling, or no AEIV subscription); `409 COMPLIMENTARY_ACTIVE`; `400 SEAT_LIMIT_EXCEEDED` (more than the plan ceiling allows); `503 BILLING_NOT_CONFIGURED` (`AEIV_API_SECRETS` missing).

**Inspect and re-process stuck events** (run inside an auth-svc container, e.g. `docker exec <auth-svc> python -m app.jobs.billing_event_recovery …`): `list [--status conflict,orphaned,failed] [--limit 50]` and `show EVENT_ID` are read-only; **[WRITE]** `reprocess EVENT_ID --actor NAME --reason "WHY"` re-evaluates one event once against its original stored payload (exit 0 applied/duplicate, 3 still refused, 2 nothing to do). Each attempt is recorded in `billing_event_attempts`. No HTTP endpoint exists. It cannot fix a conflict whose cause is outside BlissWork's state (a request BlissWork never issued; a stale-version conflict): those need a refund or a new correct AEIV event (final remediation doc, section 6).

**Missed webhook / "Seat purchase pending" does not clear.** Look at `billing_events` for the organisation's subscription; run `billing_sync` (below) to read AEIV's event feed; if the event is `conflict`, read the reason (`show`) and fix the cause before `reprocess`. A pending request has no expiry on BlissWork's side (a request of any age can be settled; the UI stops showing it as pending after 24 h).

**Install the billing-sync timer.** **[AUTH][WRITE]** `sudo infra/systemd/install-reconcile-timers.sh --apply` (a dry run without `--apply` changes nothing; it rewrites the `/home/ubuntu/BlissWork/Bliss-Work` path in the unit templates to this checkout; `--no-enable` installs the files only). The timer runs every 15 min and 2 min after boot (`scripts/billing-sync.sh` → `billing_sync` job: event retry, feed pull, per-organisation snapshot pull; advisory-locked, overlap-safe). Without it a missed webhook is not recovered and `failed`/`received` rows are not retried.

**Apply / roll back migrations.** **[AUTH][WRITE]** Check the production ledger first (`0046` must be applied before the receiver code that uses it; `0043`–`0045` precede it), apply `0046` then `0047` through the normal migration path; roll back by hand with the previous release (0047 loses only attempt history; 0046 drops pending requests, capacity already granted stays).

## Production prerequisites (checked 2026-12-22 unless dated; production not re-read since)

* BlissWork: `.env.prod` held the **names** `AEIV_API_SECRETS`, `AEIV_EVENT_SECRETS`, `AEIV_BILLING_ORIGIN`, `AEIV_BILLING_PAGE_URL`, `BLISSWORK_APP_URL` (values never read; they were absent on 2026-12-04); the billing-sync timer **not installed** (host check 2026-12-30: only `blisswork-vm-memory.timer`); running auth-svc image on 2026-12-22 `c5bc9849`, older than the seat code.
* AEIV: its finished implementation deployed to a test environment; Razorpay test-mode run (checklist in `aeiv-seat-final-remediation.md` section 12); `BLISSWORK_TO_AEIV_SECRETS`; its delivery timer `aeiv-platform-events.timer` (off at last check).
* Release hygiene: image from a **clean, reviewed commit**; `Prod-Sid` auto-deploys on push, so a blanket commit or push would ship unrelated uncommitted changes. Recommended order: AEIV test half → test-mode validation → BlissWork migrations + image with the flag **off** → timer → AEIV production half and delivery timer → enable for one internal organisation → widen (`aeiv-seat-final-remediation.md` section 15).

## Known limitations, not covered, owner decisions

* **AEIV's half** (contract doc section 7.1, A1–A9; spec `aeiv-seat-aeiv-handoff.md`): emit `additional_qty` and `checkout_request_id`, persist the jti on the seat change, build the event from the purchase's period, restrict bare quantity announcements to decreases, add `period_start`/`period_end` to `change_payment`, and act on `X-BlissWork-Event-Status`. Until then a real AEIV event is a BlissWork `conflict`.
* A request is correlated by the jti of the request that **created** the AEIV purchase. If the admin presses Add seats twice AEIV reuses the open checkout, so only one jti comes back; the other request is marked `superseded` when it settles.
* No notification (email / in-app) is sent when seats are added; the page shows the new count and clears "pending" (owner decision).
* Seat **decreases**, plan changes and proration are out of scope. A refund of a seat payment removes no seats (owner policy).
* `RENEWAL_DUE` subscriptions are offered "Add seats" although AEIV refuses inside 24 h of renewal (`renewal_imminent`): UX gap (contract doc B10).
* `/refresh` pulls only the snapshot, never the feed (contract doc B8).
* The Rust auth-svc is not active and was not changed (no `change_payment`/`add_seats` code in `rust-services/`, grepped 2026-12-30); it would need the same rules before it could be switched on.
* `docs/billing/AEIV_SUBSCRIPTION_INTEGRATION.md` still carries stale statements ("AEIV has no seat-change operation"; seat ceiling "1000/175": the archived AEIV source has 1000 on both plans; that document attributes 175 to an AEIV order-value cap, AEIV-reported); owned by another worker, not edited here.

## Related documentation and former documents

`aeiv-seat-contract-reconciliation-final.md` (wire contract, reconciliation, interop tests, Razorpay requirements) · `aeiv-seat-final-remediation.md` (implementation, acknowledgement, recovery, verification, rollback) · `aeiv-seat-aeiv-handoff.md` (AEIV-repository spec) · `billing/AEIV_SUBSCRIPTION_INTEGRATION.md` (general integration; snapshot schema, status enum, period validation, pull API, webhook contract).

`aeiv-seat-upgrade-audit.md` (2026-12-09, a read-only **pre-implementation** audit) is **retained, unchanged, as a historical document only**, because the security ledger under `docs/security/ledger/` cites its path and line 15. Its design sketch (section 6: `intent`/`requested_quantity` claims, `/auth/billing/handover/add-seats`) is **superseded and was not implemented**; its generic descriptions of the webhook, pull API, snapshot schema and tables are carried in `billing/AEIV_SUBSCRIPTION_INTEGRATION.md`, and its seat-accounting inventory is summarised under "Ownership" above. Its statement that no backend change was needed (a new `payment.reference` alone evidencing a seat increase) is superseded by the correlated `change_payment` rules in this document; its finding PAY-M1 is resolved for seats by the request correlation.

**Last verified:** 2026-12-30 against the working tree (`routes/billing.py`, `config.py`, `events.py`, `entitlement.py`, `billing_event_recovery.py`, migrations `0046`/`0047` and rollbacks, `infra/systemd/install-reconcile-timers.sh`, `useSubscription.ts`, `.env.prod.example`). Runtime behaviour and production state are as of 2026-12-22 and were not re-measured.
