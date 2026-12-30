# AEIV subscription integration

## Purpose

Single reference for how BlissWork sells and enforces subscriptions through AEIV Global: the wire contract BlissWork implements and expects AEIV to honour, what is built per component, the BlissWork-owned subscription lifecycle (expiry, grace, suspension, permanent deletion) and its safeguards, what is and is not verified, the payment-integration audit findings and their current status, blockers, readiness verdict, and the operator procedures (env vars, timers, reconciliation, deletion executor).

Status vocabulary: Implemented / verified, Implemented / unverified, Deployed, Proposed, Rejected, Deferred, plus **Blocked**, **Not implemented**, **Unknown**. "Tested" below always means "ran green against an in-repo fake (`services/auth-svc/tests/aeiv_sim.py`) in throwaway containers"; no test has ever run against a real AEIV.

## Scope

In scope: AEIV-sold subscriptions (checkout hand-over, signed webhook inbox, signed pull API, entitlement and seat enforcement) and the cross-cutting payment audit/remediation outcome for subscriptions. BlissWork has no donation feature (removed 2026-12-05; see [DONATIONS.md](DONATIONS.md)); only the boundary and the shared-infrastructure facts are repeated here.

## Ownership boundary (normative)

| AEIV owns | BlissWork owns |
|---|---|
| Checkout, plan selection, seat selection, billing interval, pricing (server-side), Razorpay payment processing, **the one registered Razorpay webhook**, payment verification, payment transaction records, delivery of subscription confirmations | Subscription records, organization subscription state, seat limits, entitlements, access enforcement, renewal/expiry/cancellation state, subscription history |

BlissWork never sends pricing. BlissWork does not support donations (see DONATIONS.md); an AEIV `donation.*` event is recorded as `stale` and never applied. The AEIV Razorpay webhook (`https://aeivinternational.com/billing/api/webhooks/razorpay`, inbound to AEIV) is recorded only as a comment in `.env.prod`/`.env.prod.example`; BlissWork never calls or depends on it. Side effect to confirm with AEIV: the shared Razorpay account means AEIV's webhook also receives events for BlissWork donation orders; AEIV's handler must acknowledge unknown orders with 2xx or Razorpay may retry/disable the webhook subscriptions depend on (**Unknown**, not verifiable from this VM).

## Current implementation state (2026-12-04)

**Headline: AEIV subscriptions are NOT operational in production, and have never carried traffic.** BlissWork-side code is Implemented / unverified against a real AEIV (simulator-tested only). The AEIV side is **Blocked / Not confirmed**.

How this was established (sources):
- Audit (2026-12-04 ~05:50-06:50 UTC), read-only checks: `AEIV_API_SECRETS`, `AEIV_EVENT_SECRETS`, `BLISSWORK_APP_URL` absent from `.env.prod` and from the running auth-svc containers (checked by name/presence, values masked); aggregate queries on prod `authdb`: `organization_subscriptions` 2 orgs (1 complimentary ACTIVE annual, 1 TRIAL_ACTIVE), `billing_events` 0 rows, `billing_handover_tokens` 0, `billing_sync_runs` 0, `subscription_transitions` 1 (the complimentary grant); `systemctl list-timers` showed only `blisswork-vm-memory.timer`; `docker ps` showed Python `auth-svc:3d28c0ce` and `billing-svc:3d28c0ce` (up 2 days).
- Remediation report (same day): nothing deployed/restarted/migrated; only 3 non-secret lines appended to local `.env.prod` (`BLISSWORK_APP_URL`, `AEIV_BILLING_ORIGIN`, `AEIV_BILLING_PAGE_URL`), not applied until containers are recreated.
- Continuation report: no code changes, no runtime execution; reconfirmed unconfigured secrets and open AEIV-side gaps by source/test review.
- Re-checked in the tree for this consolidation (file existence/grep only, nothing run): see Last verified.
- Not re-checked live: running containers, timers, DB, AEIV endpoints.

| Component | Status | Notes |
|---|---|---|
| auth-svc (Python): handover `POST /auth/billing/handover`, `GET /auth/billing/status`, `POST /auth/billing/refresh` (`app/routes/billing.py`) | Implemented / unverified (simulator only); not Deployed in its remediated form | Prod image `3d28c0ce` predates the evidence gate and migration 0041. Handover returns 503 `BILLING_NOT_CONFIGURED` in prod (no keys). |
| auth-svc webhook `POST /v1/integrations/aeiv/billing/webhook` (`app/routes/aeiv_webhook.py`) | Implemented / unverified; returns 503 `unavailable` in prod (no event secrets) | Caddy rewrites public `/api/v1/integrations/aeiv/billing/webhook`, 1 MB body cap. |
| auth-svc pull client `app/billing/aeiv_client.py` (`get_subscription`, `get_events`, `notify_deleted`) | Implemented / unverified; **Blocked** on AEIV routes | 8 s timeout, no redirects, non-JSON 2xx rejected. |
| Event inbox/apply `app/billing/events.py`; evidence gate `snapshot_rules.py`; resolver `state_machine.py`; seats `entitlement.py`; feed `reconcile.py`; tick `scheduler.py`/`lifecycle.py` | Implemented / unverified (tested vs simulator) | Source for the contract below. Evidence gate added by the 2026-12-04 remediation, **uncommitted**. |
| Lifecycle executor `app/billing/deletion.py`, job `app/jobs/billing_deletion.py`, `scripts/billing-deletion.sh`; `backup_verification.py`; `aeiv_deletion_notice.py` | Implemented / unverified (disposable Postgres/Redis only); not Deployed. **Dry run by default; no timer/unit/compose entry runs it** (grep of `infra/systemd`, compose, Makefile, 2026-12-05) | Never touched real data; every due deletion is blocked (no backup evidence). See "Subscription lifecycle state machine and deletion safety". |
| `infra/observability/prometheus/rules/billing_deletion.yml` (11 rules) + `infra/observability/tests/rules/billing_deletion_rules.test.yml` | Implemented / verified by promtool in the 2026-12-04 session; loading/routing in prod Unknown | Nothing fires: executor unscheduled. |
| Migration auth `0041_subscription_payment_verification` (+ `rollback/0041_..._down.sql`) | Implemented / unverified (throwaway Postgres only); not applied to prod | Prod `authdb` was at 0038. 0039, 0040 (other session, uncommitted) also unapplied. Re-check numbering before release. The tree also holds `0042_aeiv_deletion_notices` (additive; `services/auth-svc/rollback/0042_..._down.sql`, run by hand) and `0043_remove_donation_schema` (donation removal; refuses to run while unarchived donation rows exist, see [DONATIONS.md](DONATIONS.md)). The startup runner applies migrations, so they apply when a new auth-svc image boots. The lifecycle itself needed no migration. |
| Frontend: `packages/app/src/lib/billingHandover.ts`, `routes/Subscription.tsx`, `packages/shared/src/api/subscriptionClient.ts` | Implemented / unverified (109 app tests passed pre-edit); deployed web bundle not checked for this page | Origin validation client-side; return page calls `POST /auth/billing/refresh`, ignores query params. |
| Timer `blisswork-billing-sync.{service,timer}` + `scripts/billing-sync.sh` | **Not installed** (audit: only `blisswork-vm-memory.timer` listed); unit files hard-code `/home/ubuntu/BlissWork/...` (re-confirmed in tree) while host user is `blisswork` | See Operational instructions. |
| Rust `rust-services/auth-svc` (`billing.rs`, `billing_sync.rs`; the donation modules `billing_svc.rs`/`donation.rs` were removed 2026-12-05) | **Not updated**, not deployed | No payment-verification code (grep: 0 hits for `verified_payment`/`snapshot_rules`/`payment_verified`). Makefile pins billing/auth to Python (`Makefile` ~436-452) and now refuses to select Rust auth-svc without an approval record: [RUST_AUTH_SVC_GUARD.md](../migration/rust/RUST_AUTH_SVC_GUARD.md). Do not deploy for payment work. |
| rust-services/billing-svc | Not relevant to subscriptions (its donation code was removed 2026-12-05); pinned off | |
| billing-svc (Python) | Out of scope for subscriptions: AEIV subscriptions live entirely in auth-svc/`authdb`; billing-svc legacy INR credit-purchase gateway is separate (flag `RAZORPAY_PURCHASES_ENABLED`). **Decommissioned from deploy/edge/CI/client** (committed `b99459f9`, 2026-12-08); verdict, retained pieces and open decisions: [BILLING_SVC_DECOMMISSIONING_REPORT.md](BILLING_SVC_DECOMMISSIONING_REPORT.md) | |
| AEIV side | **Blocked / Not implemented** (as observable) | See "AEIV-side observations". |

### AEIV-side observations (public GETs from this VM, status codes/HTML only, 2026-12-04)

| URL | Result | Source |
|---|---|---|
| `https://aeivinternational.com/billing/blisswork` | 200, public pricing page (Next.js); **no organization binding** (`binding: undefined`); a bogus `?session=` is ignored | audit + remediation |
| Public checkout `/billing/blisswork/checkout?sku=...&qty=...&currency=...`; SKUs `BLISS_SEAT_MONTHLY`, `BLISS_SEAT_ANNUAL`; USD 4 / 36 per seat, tiers from 10; browser flow via `/billing/api/payments/razorpay/subscription` and `/.../subscription/verify` | exists, public | remediation (HTML/JS, `/billing/api/prices`) |
| `/billing/blisswork/manage` | **404** | remediation |
| `/billing/api/integrations/blisswork/events`, `/subscriptions/{org}` (the configured `AEIV_API_BASE`) | **framework HTML 404, identical to a random path** (suggestive, not conclusive: requests could not be signed) | audit + remediation |
| `POST /billing/api/webhooks/razorpay` | exists (GET -> 405); Razorpay -> AEIV inbound, not a BlissWork endpoint | remediation |

**Resolved contradiction:** the continuation report lists `/billing/blisswork` as 404 "per prior report" without re-checking. The audit and remediation reports observed it directly (200); `/manage` is 404. Direct observation wins. Both facts agree that the signed hand-over is not honoured by anything observable.

No AEIV source, OpenAPI spec or signed contract exists on this VM. The wire contract below was authored by BlissWork from its own implemented and simulator-tested code (it fills the role of the "Appendix A" the code comments cite); **AEIV has not agreed to it**. Its own sentence: AEIV "must implement exactly this contract; any deviation will cause integration failures".

## Technical details: the integration contract

Version 1.0, dated 2026-12-04, derived from Prod-Sid @ `736ed31b` plus the uncommitted evidence-gate work.

### Security model
- All BlissWork -> AEIV calls signed HMAC-SHA256 (Appendix A).
- Webhook signatures verified before any processing; events deduplicated by unique `event_id`.
- Fail-closed: missing/malformed secrets -> 503 (AEIV retries); invalid signature -> 401 (AEIV parks); never 4xx for semantic errors on a valid signature (they are stored as `conflict`/`failed` with 200).

### 1. Checkout hand-over (BlissWork -> AEIV, browser redirect)
BlissWork does **not** send a server-to-server checkout request (see PAY-M1). It mints a 600 s token and redirects the org admin.

**Token:** `v1.<urlsafe_b64(payload)>.<urlsafe_b64(signature)>`; signature = HMAC-SHA256 over `"aeiv-session-v1." + payload_b64` using the **first** key of `AEIV_API_SECRETS`.

| Claim | Meaning |
|---|---|
| `v` | `1` |
| `kid` | key id of the signing key (first `AEIV_API_SECRETS` entry) |
| `purpose` | `"checkout"` or `"manage"` |
| `org_id` | BlissWork organization id (UUID string) |
| `org_name` | organization name, <= 200 chars |
| `admin_user_id`, `admin_email` | admin identity |
| `jti` | unique token id (hex); stored in `billing_handover_tokens`, never read back (PAY-M1) |
| `iat`, `exp` | Unix seconds; `exp = iat + 600` |
| `return_url` | `<BLISSWORK_APP_URL>/app/settings/billing?billing=return` (only added when `BLISSWORK_APP_URL` is set) |

**Pages:** checkout `https://aeivinternational.com/billing/blisswork?session=<token>`; manage `.../billing/blisswork/manage?session=<token>`. The handover endpoint returns `{url, origin, expiresIn: 600}`; preconditions: org admin re-verified against the DB, live user/org, no live complimentary grant (else 409 `COMPLIMENTARY_ACTIVE`), keys configured (else 503 `BILLING_NOT_CONFIGURED`).

**AEIV must:** validate the signature with the shared secret (any key id); check `exp > now` and `iat` within tolerance; extract `org_id` and verify UUID format; offer plan selection (monthly/annual), seats 1-10000, interval; compute price server-side; create the Razorpay order/payment; on payment success create the AEIV subscription and emit `subscription.activated`; redirect to `return_url` (BlissWork ignores the redirect for activation). **Critical:** `org_id` from the token must be stored on the AEIV subscription as `organization_ref`; no user input may override it. AEIV must also validate `return_url` against `BLISSWORK_RETURN_URL_ALLOWLIST` (not verifiable here).

Examples in the sources use non-UUID refs like `org_abc123` while the schema says UUID format; the code treats `organization_ref` as the BlissWork org id. **Unresolved:** which form AEIV will echo (use the UUID).

### 2. Pull API (BlissWork -> AEIV)
Base `https://aeivinternational.com/billing/api/integrations/blisswork` (`AEIV_API_BASE`). Headers on every call: `X-BlissWork-Key-Id`, `X-BlissWork-Signature: t=<unix>,v1=<hex>`, `Accept: application/json` (`Content-Type: application/json` on POST).

**2.1 `GET /subscriptions/{org_ref}`** - current snapshot (used by `POST /auth/billing/refresh`, snapshot-on-return, reconciliation and the pre-suspension check). 200 body: `{"object":"subscription","as_of":<iso>,"subscription":<snapshot §4>}`. 404 `{"error":"not_found","message":"..."}` = no subscription (BlissWork treats as `None`). 401 invalid signature; 502/503 upstream.

**2.2 `GET /events?after=<evt_id>&organization_ref=<ref>&limit=<n>`**

| Param | Required | Description |
|---|---|---|
| `after` | no | event id cursor, exclusive (`id > after`) |
| `organization_ref` | no | filter to one org |
| `limit` | no | 1-200, default 100 (client clamps to 1-200) |

200: `{"events":[{"id","type","api_version":"1","created_at","data":<snapshot>}],"next_cursor":<id of last event in page>,"has_more":<bool>}`. Rules: ordered by `id` ascending (commit order); `has_more` true if more exist; `after` not found -> **400** with `error` `invalid_cursor` or `unknown_cursor`; **late-committed events (lower id than already-served) must appear in later pages** (BlissWork additionally re-reads a lookback window, default 120 min).

**2.3 `POST /organizations/{org_ref}/deleted`** - notify AEIV when BlissWork permanently deletes an organization. Body `{}`. 200 `{"organization_ref","cancelled":[],"announced_deleted":[]}`. Idempotent.

**Signing (all pull calls):** `body_hash = sha256(body).hexdigest()`; `message = "<METHOD upper>\n<path_and_query>\n<body_hash>"`; `header = "t=<t>,v1=" + HMAC-SHA256(secret, "<t>." + message).hexdigest()`. Secret: first `AEIV_API_SECRETS` key. Path includes the query string as sent.

### 3. Webhook (AEIV -> BlissWork)
`POST https://api.blisswork.com/v1/integrations/aeiv/billing/webhook` (Caddy rewrites public `/api/v1/integrations/aeiv/billing/webhook`, `max_size 1MB`).

| Header | Description |
|---|---|
| `X-AEIV-Key-Id` | key id from `AEIV_EVENT_SECRETS` |
| `X-AEIV-Signature` | `t=<unix_ts>,v1=<hmac_hex>` |
| `X-AEIV-Event-Id` | e.g. `evt_01J8Z3TESTVEC7R0000000000A` |
| `X-AEIV-Event-Type` | e.g. `subscription.activated` |
| `X-AEIV-Delivery-Attempt` | 1, 2, ... |

**Verification:** HMAC-SHA256 over `"<t>." + raw_body_bytes`; every key in `AEIV_EVENT_SECRETS` accepted (rotation); tolerance +/-300 s on `t`; constant-time compare; raw body read before JSON parsing; a malformed header cannot raise.

| Situation | HTTP | Body | AEIV action |
|---|---|---|---|
| Valid signature, stored | 200 | `{"received": true}` | mark delivered |
| Invalid signature | 401 | `{"error":"unauthorized"}` (nothing stored) | park as dead |
| Secrets missing/malformed | 503 | `{"error":"unavailable"}` | retry with backoff |
| Store failed (DB down) | 503 | `{"error":"unavailable"}` | retry with backoff |
| Processing failed after store | 200 | `{"received": true}` | BlissWork worker retries |

Never return 400/410/413/422 for a valid signature (AEIV would park as dead). **Caveat:** the Caddy edge cap of 1 MB answers 413 for oversize bodies (Caddyfile comment); real events are a few KB, so AEIV payloads must stay far below 1 MB. Inline processing has a 6 s budget; overruns are left to the worker.

**Envelope:** `{"id","type","api_version":"1","created_at","data":<snapshot>}`; `id` matches `^evt_[0-9A-HJKMNP-TV-Z]{26}$` (ULID-like, lexicographically sortable). Timestamps: `YYYY-MM-DDTHH:MM:SS.mmmZ` UTC (`...SSZ` also accepted; parsed via `fromisoformat(ts.replace("Z","+00:00"))`).

### 4. Subscription snapshot schema
**4.1 Required fields (all events except `subscription.deleted`)**

| Field | Type | Constraints |
|---|---|---|
| `organization_ref` | string | BlissWork org id (UUID) |
| `aeiv_customer_id` | string | non-empty |
| `aeiv_subscription_id` | string | non-empty, <= 200, stable |
| `status` | string | enum §4.3 |
| `grants_access` | boolean | AEIV attests access granted |
| `plan_type` | string | `monthly` or `annual` (BlissWork DB also allows `trial` for its own trials) |
| `sku` | string | `BLISS_SEAT_MONTHLY` or `BLISS_SEAT_ANNUAL`, must match `plan_type` |
| `quantity` | integer | 1-`AEIV_MAX_SEATS` (10000); DB `CHECK (member_limit <= 100000)` |
| `currency` | string | 3-letter ISO uppercase |
| `amount_minor` | integer | >= 0 |
| `period_start`, `period_end` | string | ISO 8601 UTC |
| `next_billing_date` | string or null | ISO 8601 UTC |
| `cancel_at_period_end` | boolean | |
| `version` | integer | >= 1, monotonic per `aeiv_subscription_id` |

**4.2 `payment` object** - `reference` (string, **required**, <= 200; Razorpay payment_id); optional `amount_minor` (must equal subscription), `currency` (must equal subscription), `invoice_number`, `paid_at` (ISO). BlissWork requires `payment.reference` on `subscription.activated` and `subscription.renewed` (`AEIV_REQUIRE_PAYMENT_EVIDENCE`, default true); without it the event is recorded and confers **no** entitlement. **Reference shape (approved rule, in the tree):** `payment.reference` must be a Razorpay payment id matching `AEIV_PAYMENT_REFERENCE_PATTERN` (default `^pay_[A-Za-z0-9]{1,60}$`, `config.py`/`snapshot_rules.py`). An AEIV order id, checkout-session id, invoice id or free text is not evidence; a snapshot carrying one is refused (`conflict`, "payment.reference is not a Razorpay payment id"). AEIV should send such identifiers in separate fields (e.g. `invoice_number`). AEIV states (handoff, unverified here) that it only ever sends a `pay_` + alphanumerics id it fetched from Razorpay, saw captured and matched to the order on amount, currency and Razorpay order.

**4.3 Status enum**

| Status | Category | Grants access? |
|---|---|---|
| `active` | PAID | yes |
| `cancelled` | ENDED | yes, until `period_end` (time already paid) |
| `past_due`, `halted` | FAILING | no (recovery window applies) |
| `expired`, `deleted` | ENDED | no |
| `pending`, `created`, `incomplete`, `incomplete_expired`, `unpaid`, `authenticated` (3DS, not captured), `payment_pending`, `payment_failed`, `failed`, `awaiting_payment`, `initiated`, `draft` | UNPAID | no |

First verification is allowed only for `active` or `cancelled` (with payment evidence). Unknown statuses are refused (`conflict`).

**4.4 Period validation:** `period_end > period_start`; monthly 25-35 days, annual 350-380 days inclusive (generous; AEIV may prorate or align). **Expiry is BlissWork's calculation (approved rule, `snapshot_rules.add_interval`):** stored expiry = `period_start` + 1 calendar month (monthly) or 12 months (annual), clamped to the last day of a shorter month, UTC; AEIV's `period_end` is informational and must be within 3 days (`EXPIRY_TOLERANCE`) of that value or the snapshot is refused (`conflict`). A state-only change on an already-verified subscription with the same `period_start` keeps the stored expiry. `sku` is cross-checked against `plan_type` only when present.

**4.5 Cross-field validation (violation -> `conflict`, platform notified, nothing applied, still HTTP 200)**

| Check | Error if |
|---|---|
| `sku` vs `plan_type` | mismatch |
| `payment.currency` vs `currency` | mismatch |
| `payment.amount_minor` vs `amount_minor` | mismatch |
| `grants_access=true` with an UNPAID status | contradiction |
| `version` per `aeiv_subscription_id` | regression (`stale`) |

### 5. Event types
| Event | Trigger | Required payload | BlissWork effect |
|---|---|---|---|
| `subscription.activated` | first payment captured | full snapshot + `payment.reference` | creates paid period, writes `subscription_payments` ledger row, sets `payment_verified_subscription_id`; duplicate `event_id` = no-op |
| `subscription.renewed` | renewal captured | full snapshot + **new** `payment.reference` | extends `period_end`, new ledger row; `period_end` moves forward only with fresh reference |
| `subscription.updated` | plan/seat change, cancel toggle | full snapshot (no payment if already verified) | updates `plan_type`, `quantity`, `cancel_at_period_end`; cannot extend `period_end` without new evidence |
| `subscription.payment_failed` | renewal failed | snapshot `status=past_due`, `grants_access=false`, no payment object | PAST_DUE; access kept to `period_end` + 48 h |
| `subscription.expired` | period ended, no renewal | snapshot `status=expired`, `grants_access=false` | access ends after 48 h recovery window |
| `subscription.cancelled` | cancellation requested | snapshot `cancel_at_period_end=true`, `status` `active` or `cancelled` | end scheduled at period boundary; paid time kept |
| `subscription.reactivated` | payment recovered | snapshot `status=active`, `grants_access=true` | restores ACTIVE, cancels deletion job |
| `subscription.refunded` | refund (full/partial) | snapshot + `refund{refunded_minor, currency, refunded_at, reason}` | recorded only; platform owner alerted; **a human decides** access impact |
| `subscription.deleted` | permanently removed | only `aeiv_subscription_id`, `version` (no `organization_ref`) | **Records AEIV's state only** (`events._apply_deleted`, tree-checked 2026-12-05): org resolved from the stored `aeiv_subscription_id` mapping; row set `aeiv_status=deleted`, `grants_access=false`, terminal; stored paid period **not** cut, nothing suspended or scheduled; BlissWork's own expiry/grace/deletion clock governs. Never entitles. The original contract text "immediately ends access" is superseded by the approved lifecycle (see "AEIV-side implementation and contract reconciliation") |

Non-`subscription.*` events are stored; `donation.*` -> `stale` (BlissWork does not support donations), anything else -> `conflict`; no network call, nothing forwarded to billing-svc.

### 6. Processing outcomes and entitlement model
Apply order in `events.py`: store first (unique `event_id`, `ON CONFLICT DO NOTHING`) -> complimentary-grant check -> snapshot validation (`snapshot_rules.check`) -> evidence gate -> cross-organization claim check -> version check -> apply under org row lock. Outcomes: `processed`, `stale` (version <= last or out-of-order older), `conflict` (invalid snapshot, live complimentary grant wins, a second org claiming a live `aeiv_subscription_id`, unknown event type), `orphaned` (unknown org, alert), `failed` (exception; retried).

**Entitled (may create/extend paid access):** `grants_access=true` **and** status `active` (or `cancelled` for time already paid) **and** `payment.reference`. Otherwise the event is recorded `processed` with a note and **does not touch the subscription row**, so pending/unpaid/failed/incomplete/evidence-less snapshots grant nothing regardless of `period_end`. Once verified, later state changes apply; `period_end` moves forward only with a fresh reference, and a **seat increase** (`quantity` above stored `member_limit`) likewise needs a not-yet-used reference (else `conflict`, platform alert; seat decreases need none). Reused references are refused (`events.py`, tree-checked).

**Resolver (`state_machine.resolve`)**: status derived on read from stored facts + clock (never "last event"), so delayed/duplicated/out-of-order events converge. A paid period requires the verified marker (`payment_verified_subscription_id == aeiv_subscription_id`); `grants_access=false` is the failing-payment path (time already paid + recovery window, never new access). States: TRIAL_ACTIVE, TRIAL_EXPIRED, ACTIVE, RENEWAL_DUE, PAYMENT_PENDING, PAST_DUE, SUSPENDED, CANCELLED, DELETION_PENDING, DELETED. Access states: TRIAL_ACTIVE, TRIAL_EXPIRED, ACTIVE, RENEWAL_DUE, PAYMENT_PENDING, PAST_DUE, CANCELLED. Blocked: SUSPENDED, DELETION_PENDING, DELETED (terminal; set only by the deletion job after pre-checks).

**The approved lifecycle (BlissWork owns expiry, grace, suspension and deletion; AEIV only confirms payment) is specified in "Subscription lifecycle state machine and deletion safety" below; it supersedes anything in this contract section that disagrees.**

Policy defaults (config): trial 7 days, trial member limit 9, renewal reminder 3 days (approved lifecycle; was 7), recovery 48 h (`billing_recovery_hours`), deletion grace 7 days, deletion warning 24 h. Past paid period + 48 h -> SUSPENDED; DELETION_PENDING from expiry + 6 days (deletion warning 24 h before), deletion-eligible at expiry + 7 days (all anchored on the stored expiry, **not** "suspended + 7 days" as an earlier version of this line said; tree: `state_machine.resolve`); renewal during suspension restores and cancels the deletion job.

**Seats:** `member_limit` comes only from signed events/pulls (`quantity`). `entitlement.reserve_seat()` under `FOR UPDATE` on the org row: active members + pending invites + n <= `member_limit`; 402 over limit, 403 when suspended. Seat decrease below current members -> OVER_LIMIT notice, no auto-removal. Complimentary grants take precedence over AEIV events (grant wins; paid takes over after the grant ends). One AEIV subscription -> one organization.

**Plan/price mapping:** `SKU_PLAN = {BLISS_SEAT_MONTHLY: monthly, BLISS_SEAT_ANNUAL: annual}`; BlissWork never computes durations or prices; period dates, amount, currency come from AEIV. Public AEIV list price (observed): USD 4 per seat monthly, 36 per seat annual, tiers from 10 seats.

### 7. Idempotency and retries
- **Event dedup:** `billing_events.event_id` PK; duplicate -> 200, no reprocessing, no second forward.
- **Payment dedup:** `subscription_payments` UNIQUE `(aeiv_subscription_id, payment_reference)`; recorded once.
- **Version ordering:** strictly increasing per `aeiv_subscription_id`; `version <= last_event_version` -> `stale`.
- **AEIV retry policy:** 200 delivered; 401 park dead; 503 and timeout/network errors retry with exponential backoff.
- **BlissWork retry:** processing failure -> `failed`, `retry_count++`; worker backoff `min(3600, 30 * 2^min(retry_count,7))` s (the first-failure path in `events.py` schedules a fixed `min(3600, 30*2^3)` = 240 s; this differs slightly from the "30*2^retry_count" in the original spec text); at `retry_count >= 5` log `billing_event_stuck` (alert). Retries run only from the billing-sync job (timer not installed).

### 8. Failure handling
**Pull API errors (BlissWork side):** 401 -> `AeivError(503,"unreachable")`; 404 -> `None`; 400 `invalid_cursor`/`unknown_cursor` -> restart feed from the beginning (safe because of dedup); other 400 -> `AeivError(502,"bad_response")`; >=500 -> `AeivError(503,"unreachable")`; 200 non-JSON or malformed -> `AeivError(502,"bad_response")`.
**Checkout errors:** invalid/expired token -> AEIV error page, user returns to BlissWork; payment failure -> AEIV retry page, no event; only successful payment -> `subscription.activated`. An unverified browser redirect (`?paid=true`) changes nothing.
**Safety rule:** before moving an org into SUSPENDED the tick asks AEIV for its snapshot; if AEIV cannot be asked, no suspension that tick (the stored state is recorded as of the last instant before suspension, access intact). **Tree correction (`scheduler._one`, read 2026-12-05):** the pre-suspension pull is skipped for complimentary grants and **when BlissWork holds no AEIV credentials** (no hand-over can have been minted then), so the suspension proceeds; this is deliberately the opposite of the deletion executor, which blocks on missing credentials.

### 9. Lifecycle sequences
1. **Initial purchase:** checkout -> Razorpay captured -> AEIV creates subscription (`active`, `grants_access=true`, `version=1`) -> `subscription.activated` with `payment.reference` -> BlissWork verifies, stores, validates, records payment, ACTIVE.
2. **Renewal:** captured -> `version++`, period advanced -> `subscription.renewed` with NEW reference -> `period_end` extended, new ledger row.
3. **Failed renewal:** `past_due`, `grants_access=false`, `version++` -> `subscription.payment_failed` -> PAST_DUE, access to `period_end` + 48 h; later `subscription.reactivated` restores ACTIVE.
4. **Cancellation:** `cancel_at_period_end=true` -> `subscription.updated` (or `.cancelled`) -> stays ACTIVE until `period_end`.
5. **Expiry:** `status=expired`, `grants_access=false` -> `subscription.expired` -> access ends after 48 h -> SUSPENDED -> DELETION_PENDING.
6. **Plan change / seat change:** `subscription.updated` with new `plan_type`/`sku`/`quantity`/`amount_minor`, `version++` -> `member_limit` updated.
7. **Refund/chargeback:** `subscription.refunded` with `refund` object -> recorded, platform owner alerted.
8. **Missed webhook:** feed walk recovers; **snapshot-on-return:** admin returns, `POST /auth/billing/refresh` pulls the signed snapshot through the same path.

### 10. Reconciliation (feed)
Forward walk resumes from `billing_feed_checkpoints` cursor (page budget 20); replay pass re-reads the lookback window (`AEIV_FEED_LOOKBACK_MINUTES`, default 120, from `billing_feed_replay`; page budget 10); a pass that cannot finish reports `incomplete`. Only well-formed envelopes (`evt_` id regex) are accepted. A page of events with none well-formed, or a cursor refusal, restarts from the beginning. Dedup via `billing_events.event_id`.

### 11. Authentication appendix (A)
- A.1 Webhook: `message = "<t>." + raw_body`; `v1 = HMAC-SHA256(secret, message).hexdigest()`; header `t=<t>,v1=<v1>`.
- A.2 Pull: as §2 signing.
- A.3 Handover: `payload_b64 = base64url(JSON{v:1, kid, claims})`; `sig_b64 = base64url(HMAC-SHA256(secret, "aeiv-session-v1." + payload_b64))`; `token = "v1." + payload_b64 + "." + sig_b64`.
- Secrets format `kid:secret,kid2:secret2` (>= 32 chars each). Naming at AEIV: `AEIV_TO_BLISSWORK_SECRETS` = `AEIV_EVENT_SECRETS`; `BLISSWORK_TO_AEIV_SECRETS` = `AEIV_API_SECRETS`. Both secret sets are exchanged out of band.

### 12. Required AEIV-side tests (BlissWork's expectation)
Contract tests BlissWork "will run against real AEIV": `test_aeiv_checkout_creates_subscription`, `..._webhook_signature_verification`, `..._pull_subscription_snapshot`, `..._events_feed_pagination`, `..._late_event_commit`, `..._organization_binding` (token `org_id` = `organization_ref`), `..._payment_reference_in_activated`, `..._payment_reference_in_renewed`, `..._renewal_extends_period`, `..._cancellation_schedules_end`, `..._failed_renewal_past_due`, `..._idempotent_webhook_delivery`, `..._cross_org_isolation`. **These do not exist in the BlissWork repo** (grep found none); they are a requirement list, not existing tests. Integration scenarios: happy path; renewal; failed renewal -> PAST_DUE -> reactivated; cancel -> expired; upgrade (monthly -> annual, seats 5 -> 10); refund; missed webhook; snapshot-on-return.

## AEIV-side implementation and contract reconciliation

Two AEIV-authored reports (an implementation "handoff" and a second-pass "contract remediation report", both 2026-12-04) describe what AEIV says it implements, and BlissWork reconciled them against its own receiver the same day. Sub-sections: provenance, what AEIV reports, deviations and who must change, the `subscription.deleted` incompatibility, proposed contract amendments, ambiguity decisions, receiver gaps (with tree status), interoperability test status. Lifecycle/deletion/readiness detail is in the lifecycle sections of this document.

### Provenance and trust level
- Written in AEIV's workspace (`/home/Sid/AE4-WEB`, branch `feat/blisswork-billing-donations` @ `71a7736`): **uncommitted and not deployed**; AEIV production runs `0d49d21`; no AEIV staging environment; AEIV's `deploy.sh` ships the working tree. None of that is verifiable from this VM (`/home/Sid` does not exist). Every AEIV-side statement below is **AEIV-reported, not verified here**.
- AEIV's own `contract.md` was never available; the contract in this document is BlissWork's derivation (it was byte-identical to the former `AEIV_SUBSCRIPTION_INTEGRATION_CONTRACT_SPEC.md`, SHA-256 `233454d3...94299328`, whose content is carried above; its worked JSON examples are not repeated). The section numbers AEIV cites (§1.1, 2.1/2.2, 4.1-4.5, 5.3/5.6/5.8/5.9, 9.5/9.6, 11.2, A.3) match this contract, but that is an inference, not a hash comparison. Handoff SHA-256 `46deff49...efbfeef`, remediation `2dc1628a...a5c7` (the untracked repo-root copies were removed in the 2026-12-05 cleanup; the hashes identify the backed-up copies).
- Companion AEIV files cited but never supplied: `docs/blisswork-integration/test-vectors.json` (declared authoritative by AEIV: 7 signatures and 2 tokens, recomputed by AEIV with independent Python HMAC code from Appendix A; org id in the vectors `00000000-0000-4000-8000-000000000123`), `AEIV_CONTRACT_MD_FINAL_RECONCILIATION.md`, `AEIV_SHARED_RAZORPAY_WEBHOOK_AUDIT.md`, `MASTER_PROMPT.md` (its Appendix B sample payloads are stale per AEIV). BlissWork's vector tests (`test_aeiv_signing.py`) pass; AEIV's vectors have not been run here.
- AEIV's own evidence (AEIV-reported, 2026-12-04): `tsc` 0 errors; Vitest 791 passed / 0 failed / 61 skipped (the real-Postgres suites skip without `TEST_DATABASE_URL`); `scripts/test-pg.sh` 73 passed (PG 16, 8 suites); 55 snapshot-contract tests; 17 new checkout HTTP tests with a fake Razorpay (a mutation check disabling the seat cap and sales-limit checks failed exactly the 1001- and 176-seat tests). **Not run by AEIV:** Playwright e2e, a browser run of seat/interval selection and the cancel/success pages, any real Razorpay test-card checkout, BlissWork's receiver tests. AEIV's verdict: **not fully compliant**, 33 of 42 requirements implemented and tested (2 implemented but not integration-tested: fail-closed receiver behaviour, event-signature tolerance; 3 partial: checkout browser UI, refund fields, config names; 3 blocked by contract/product decisions: `updated`/plan-seat changes, immediate cancel, lifecycle operations; 1 needs a BlissWork change: `subscription.deleted`, since made, see below).

### What AEIV reports it does (AEIV-reported)
- **Handover validation.** AEIV accepts a token only if: signature (any configured inbound key, `kid` selects), `exp` in the future, `iat` within 60 s of its clock, `org_id` a UUID, `jti` 8-64 hex characters, `exp - iat <= 600`, and `purpose` (`manage` opens checkout and manage; `checkout` opens checkout only). Refusals: `400 session_invalid` at the pricing-page check, `401 session_invalid` at checkout and cancel. A token is **not** single-use and `jti` is not stored; `return_url` is optional. The same rule applies in every AEIV consumer (pricing-page check, order, subscription, cancel, checkout page, manage page). BlissWork's issuer matches (tree: `uuid4().hex` jti, 600 s TTL, UUID org; a probe decoded a real `/auth/billing/handover` token and recomputed the HMAC independently: valid).
- **Checkout (browser).** Pricing page calls `POST /billing/api/integrations/blisswork/session` (display check only) and forwards the token. Browser posts `POST /billing/api/payments/razorpay/subscription` `{platform, sku, qty, currency, buyer, checkoutSession}` -> `{subscriptionId, razorpaySubscriptionId, amount, currency, keyId, ...}`; errors `401 session_invalid|session_required`, `400` bad seats/sku/sales limit, `409` organisation already has a live subscription or a complimentary plan or was deleted. `organization_ref` is always the token's `org_id`. AEIV prices server-side and ignores `amount`, `amountMinor`, `unitPriceMinor`, `price`, `interval`, `period`, `planId` in the body. Price: monthly USD 4.00/seat (3.00 from 10 seats), annual USD 36.00 (24.00 from 10), **GST 18% added; `amount` and `amount_minor` include GST** (10 monthly seats = 3540; checked: 1 seat 472, 9 seats 4248; annual 3 seats 12744, 10 seats 28320). Razorpay mapping: monthly -> `monthly`, annual -> `yearly`, `interval: 1`. The browser callback `POST .../subscription/verify` never activates anything (forged signature or someone else's subscription id -> 400; an uncaptured payment announces nothing); an abandoned or unpaid checkout emits no event.
- **Seat limits.** AEIV accepts 1-1000 seats; orders above USD 4,200 before GST go to "Talk to sales", so annual stops at **175 seats** (176 x USD 24.00 > 4,200), monthly at 1000. Inside the contract's 1-10000 range, so compatible.
- **Pull API.** `GET /subscriptions/{ref}` -> `200 {"object":"subscription","as_of","subscription":{...},"entitlements":{...},"grace_period":{...},"payment_status"}` (the three extra keys are additive; BlissWork reads only `.subscription`, `aeiv_client.py`); `Cache-Control: no-store`; the newest *paid* subscription outranks a newer unpaid checkout. `404 {"error":"not_found"}` for an unknown organisation **or a checkout started and never paid/announced** (version 0 is not a subscription; contract §4.1 forbids a version-0 snapshot). `503 {"error":"snapshot_unavailable"}` when the snapshot would break the contract (AEIV validates every field before serving: UUID org, ids, 18-value status enum, `grants_access` true only for `active`/`cancelled` and only with a verified Razorpay payment, sku/plan, seats 1-10000, currency, `amount_minor`, `version >= 1`, ISO periods with the 25-35/350-380 windows, `next_billing_date` ISO or null, `payment`/`refund` when present); the body carries nothing of the subscription; AEIV logs `[ALERT]` and an audit row `blisswork_snapshot_contract_violation`; it recovers on its own. `subscription.payment` is present only if the latest verified payment still equals `amount_minor` and `currency` and status is not `past_due`; **after a seat or price change it is absent, which does not mean unpaid**. `entitlements.seat_limit` is 0 whenever `grants_access` is false (including `past_due`); `grace_period.active` is informational. Optional/null on purpose: `next_billing_date` (null once cancelled/ended), `payment`, `payment.invoice_number`, `payment.paid_at`. A complimentary grant is served with `source: "complimentary"`, no payment, term exempt from the period windows. Signature failure is a bare `401 {"error":"unauthorized"}`; clock tolerance +/-300 s.
- **Feed.** Commit order, not raw id order (a late commit with a lower id arrives on a later page; keep `next_cursor` only after applying the page); `400 invalid_cursor` (malformed `after`) / `400 unknown_cursor` (well-formed unknown id) -> restart; dead-parked events are still returned; replaying a cursor returns identical bytes.
- **`POST /organizations/{ref}/deleted`.** Cancels the organisation's subscriptions at once (no refund), ends complimentary grants, announces `subscription.deleted` once; idempotent.
- **Webhook delivery.** AEIV signs with the **first** key of its list, never follows redirects. 2xx = delivered. `400, 401, 410, 413, 422` = parked dead (`[ALERT]` + audit row, never retried). Anything else (403, 404, 408, 409, 425, 429, 5xx, timeout, network) is retried after 1 min, 5 min, 15 min, 1 h, 3 h, 6 h, 12 h, then daily; 11 attempts (about four days), then parked. **A 401 therefore parks the event: a wrong or rotated secret on BlissWork's side loses delivery until someone replays from the feed.** Events of one organisation are sent in order within their family (a failing event holds back later ones of that family); BlissWork must dedupe on `X-AEIV-Event-Id`. AEIV validates each event (snapshot rules plus per-type rules) before writing it; an invalid event is **not written**, the sync is held, `[ALERT]` plus audit row `blisswork_event_contract_violation`, retried on the next sync, so BlissWork never receives a contract-invalid event and receives nothing for it. Held-back, contract-invalid and version-0 states are silent on the wire (signal is AEIV's log/audit table, or 503/404 on the pull).
- **Event shape.** `payment` `{reference, amount_minor, currency, invoice_number, paid_at}` on `activated` and `renewed` **only** (keep the reference from those); `refund` `{refunded_minor, currency, refunded_at, reason}` on `refunded` only (`refunded_minor` is this refund, not a running total; `refunded_at` is the order's last-update time, not Razorpay's refund time; `reason` is always `"refund"`); complimentary grants add `source: "complimentary"` and `complimentary` (their *events* are not run through AEIV's event validator; their snapshots are). A live complimentary grant blocks a paid purchase and a paid activation that raced it is held back.
- **Status mapping (AEIV internal -> `status` sent, `grants_access`).**

| AEIV internal | Sent | `grants_access` |
|---|---|---|
| `created`, `authenticated` | same | false |
| `active` | `active` | **true** |
| `pending` (Razorpay retrying a failed renewal) | `past_due` | false |
| `halted` (retries exhausted) | `halted` | false |
| `cancelled` (provider has ended it) | `cancelled` | false |
| `completed`, `expired` | `expired` | false |
| complimentary scheduled / running / expired / revoked | `pending` / `active` / `expired` / `cancelled` | false / true / false / false |

A scheduled cancellation stays `status: "active"` with `cancel_at_period_end: true` until the provider ends it. `grants_access` is AEIV's attestation; the recovery window after `past_due` (period_end + 48 h) is BlissWork's.

- **What AEIV emits when.**

| Moment | Event(s) |
|---|---|
| First charge confirmed **and** provider calls the subscription running | `subscription.activated` (+`payment`); never while `created`/`authenticated` |
| Each later confirmed charge | one `subscription.renewed` per cycle, in order, each with its own new `payment.reference` |
| A charge with no verified Razorpay payment id | nothing: held back, no longer period announced, announced once the evidence exists (`[ALERT]` logged) |
| Renewal fails (Razorpay starts retrying) | `subscription.payment_failed` (`past_due`, `grants_access=false`, no `payment`), **only on entering `past_due`** |
| Retries exhausted | `subscription.updated` with status `halted`, `grants_access=false` (not a `payment_failed`: the contract has no `halted` event) |
| Paid after `halted` | `subscription.reactivated` |
| Paid after `past_due` | `subscription.renewed` (new payment); a recovery with no new settled charge emits nothing |
| Admin cancels an active subscription | `subscription.updated` with `cancel_at_period_end=true`, then `subscription.cancelled` at the period boundary |
| Admin cancels a failing one (`past_due`/`halted`/`authenticated`) | `subscription.cancelled` at once with `cancel_at_period_end=false` |
| All cycles run / ends | `subscription.expired` |
| Seats or cancel flag change without payment | `subscription.updated` (no `payment`, no longer `period_end`) |
| Refund, partial refund, lost dispute | `subscription.refunded`; AEIV does not touch access |
| Organisation deleted (BlissWork's `/deleted` call) or operator removal | `subscription.cancelled` then `subscription.deleted`, once |

- **Unsupported on AEIV (nothing speculative implemented):** upgrade, downgrade, seat increase/decrease, monthly <-> annual. AEIV has no manage-page action or API for any; a customer cancels and buys again. Undefined and needing a product decision: effective date, proration, immediate vs next cycle, Razorpay representation (update vs cancel-and-recreate), whether a mid-cycle upgrade charges now and needs a `payment.reference`, refund/credit for unused time, which event type when money moves (`updated` vs `renewed`), how `payment.amount_minor` equals the new amount afterwards (§4.5), `period_end` handling on an interval change. Defined by the contract only: §9.5/9.6 (`updated`, `version++`, BlissWork updates `plan_type`/`quantity`/`member_limit`, OVER_LIMIT notice with no removal on seat decrease), §5.3 (no `period_end` extension without new evidence), §4.4 windows.

### Deviations from the contract and who must change
AEIV numbers its own ambiguities A-1..A-16 and lists nine deviations; "BW-A-n" below is BlissWork's separate ambiguity register (next section).

| Item (AEIV id) | AEIV behaviour | BlissWork receiver (tree-checked unless noted) | Outcome / who changes |
|---|---|---|---|
| `subscription.deleted` routing (A-1, A-12) | exactly `{aeiv_subscription_id, version}`; no `organization_ref` ("none will be invented") | resolved from stored mapping (`events._apply_deleted`) | **BlissWork changed (done)**; AEIV needs nothing |
| `halted` has no contract event (A-2, A-9) | sent as `subscription.updated` status `halted` | state is status-driven; `halted` is treated like `past_due` (BW-A-6), so access does **not** stop at once (AEIV's test 8 expects "access off"); the `PAYMENT_FAILED` notice keys on event type (`_event_notices`) and does not fire for `halted` | divergence accepted pending product decision; minor notice gap open |
| Immediate cancel of a failing subscription (A-3) | `subscription.cancelled` with `cancel_at_period_end=false` (§5.6 expects true) | status-driven; no immediate-termination concept | **Open**: contract/product decision |
| `cancelled` status (A-4) | means the provider ended it; `grants_access=false` (§4.3 says access until `period_end`) | `cancelled` -> paid time kept to `period_end`, then CANCELLED with access to +48 h (BW-A-7) | open; BlissWork reading differs from AEIV's |
| Refund (A-6) | per-refund amount, `reason="refund"`, `refunded_at` approximate | recorded, owner alerted, access unchanged | accepted |
| Pull omits `payment` after seat/price change (A-7) | see above | extra keys ignored; verified subscription without `payment` is not "unpaid"; **a seat increase without a new reference is a `conflict`** (intentional, approved seat rule); a seat decrease applies | AEIV says it cannot raise seats, so none expected |
| Never-paid checkout is 404 (A-14) | not a version-0 snapshot | 404 -> `None` ("no subscription") | compatible |
| Seat ceiling 1000/175 (A-8) | vs contract 1-10000 | accepts 1-`AEIV_MAX_SEATS` | compatible (superset) |
| Commit-order feed (A-10) | not id order | walks by `next_cursor`; late-commit tests exist | compatible |
| Env names (A-11) | `BLISSWORK_TO_AEIV_SECRETS` (= our `AEIV_API_SECRETS`), `AEIV_TO_BLISSWORK_SECRETS` (= `AEIV_EVENT_SECRETS`), `BLISSWORK_WEBHOOK_URL`, `BLISSWORK_APP_URL`, `BLISSWORK_INTEGRATION_ENABLED`; no aliases | names unchanged | deployment must use matching key ids; no code change |
| Recovery from `past_due` (A-15) | arrives as `renewed` with a new payment; `reactivated` only after `halted` | `renewed` needs a new reference; `reactivated` can flip state but never add time (BW-A-10) | late-payment `period_start` rule open (U-1) |
| Complimentary snapshots/events (A-16) | `source:"complimentary"`, windows/payment exempt, events unvalidated | `source` ignored; such a snapshot fails period validation -> `conflict` (probe P2; still true in tree) | by approved rule complimentary only via BlissWork's owner process; U-5 open |
| `completed`/`expired` both -> `expired`; `pending` -> `past_due` (A-9) | as stated | status-driven | accepted |
| Invalid events never sent; 401 parks | see delivery | rotated/wrong secret parks events | operational hazard: coordinate secret rotation with AEIV |

### `subscription.deleted`: original incompatibility, fix, current meaning
- **Defect (found by AEIV, confirmed by BlissWork):** `events._apply` took the organisation from `data.organization_ref` before reading the type, so AEIV's contract-shaped deletion was `ORPHANED` ("unknown organization"), alerted, and ended nothing; `store_event` also stored null `org_id`/`organization_ref`. Fixed 2026-12-04: dispatch to `_apply_deleted` before any organisation lookup; `SELECT org_id FROM organization_subscriptions WHERE aeiv_subscription_id=:s ORDER BY org_id FOR UPDATE` (column indexed `idx_org_subs_aeiv_sub`, migration 0033, **not unique**, so 0 and >1 rows must be handled): 0 rows -> `orphaned` (durable; re-queued automatically if the subscription is attached later: `_requeue_orphaned_deletions`); >1 -> `conflict` + alert, nobody guessed; 1 -> that org, written into `billing_events.org_id` from the stored mapping only (a request-supplied `organization_ref` is ignored); `version <= last_event_version` -> `stale` silently (BW-A-5); already `deleted` -> `processed` "already deleted"; live complimentary grant -> `conflict`. After deletion a later non-deleting snapshot of the id is `conflict` (terminal; refunds still recorded). A full snapshot with `status=deleted` is handled like a deletion. One transaction, no network I/O inside it. Invalid identity (id missing/oversize, version missing/0/string/bool) -> `conflict` "invalid snapshot".
- **Meaning changed after the lifecycle approval (current tree):** the first fix cut the stored period and suspended at once; the approved lifecycle replaced that. Now a deletion only **records** AEIV's state; BlissWork's stored expiry/grace/suspension/deletion clock governs access. AEIV is told nothing about this; if AEIV ever needs a deletion meaning *immediate* termination (refund, fraud) it must be a separately named event or explicit field (U-3).
- **Expected echo after BlissWork deletes an org (was gap G-04, fixed in tree):** `events._expected_after_deletion` records `subscription.cancelled` / `subscription.deleted` for an organisation with `orgs.deleted_at` set whose **recorded** AEIV subscription id equals the event's, quietly (`processed`, no alert; older version -> `stale`); anything else for a deleted/unknown organisation (money arriving, unknown id, non-matching id) stays loud.
- **Manual recovery of a `conflict` (several holders) once the data is fixed [WRITE], not run anywhere:** `UPDATE billing_events SET processing_status='received', error=NULL, next_retry_at=NULL, processed_at=NULL WHERE event_id='<id>';` the worker then applies it.
- **Rust `rust-services/auth-svc/src/aeiv.rs` is NOT fixed:** it still resolves the organisation from `organization_ref` first (~line 894; the deletion branch ~1065 is unreachable for a contract-shaped event), and its header says it was written without a compiler and never compiled or executed. Do not roll auth-svc to Rust before this and the evidence gate are ported (the Makefile guard, below, enforces that for `make`-driven deploys).
- Two other receiver defects were found while writing the interoperability tests and fixed in Python. **F-1:** a renewal reusing an already-recorded `payment.reference` with a later `period_end` extended access a month (now `conflict` + alert). **F-2:** `reconcile.pull_snapshot` applied a pull for organisation A that answered with B's snapshot (now `AeivError(502,"bad_response")`, applied to nobody; tree confirms the check).

### Proposed contract amendments (BlissWork-prepared, 2026-12-04)
**Status: PROPOSAL, not applied to any contract and not agreed by AEIV** (AEIV's `contract.md` is absent; whoever holds it must merge; silence is not agreement). Business rules A1-A8 were user-approved; U-1..U-7 are not. "Tree" = implemented in the current source (grep-checked, not run).

| ID | Kind | Rule | Tree |
|---|---|---|---|
| A1 | ADD | BlissWork owns subscription data, expiry, grace, suspension, reactivation and organisation/data deletion; AEIV owns payment processing and verified purchase information and must **not** manage any of those | design |
| A2 | ADD | For each successful payment AEIV sends `organization_ref` (the handover id), `aeiv_subscription_id`, `aeiv_customer_id`, `quantity`, `plan_type` + matching `sku`, `currency`, `amount_minor`, `period_start`, strictly increasing `version`, and `payment.reference` = the verified Razorpay payment id of **that** payment | validated by `snapshot_rules` |
| A3 | CHANGE (§4.1/4.4/5) | Expiry is calculated by BlissWork (start + 1 calendar month / 12 months, clamped, UTC); AEIV `period_end` informational, within 3 days or the snapshot is rejected; 25-35 / 350-380 bounds remain | yes (`add_interval`, `EXPIRY_TOLERANCE`) |
| A4 | CHANGE (§4.2) | `payment.reference` must be the Razorpay payment id (`pay_...`); order/checkout-session/invoice ids are not evidence; shape set by `AEIV_PAYMENT_REFERENCE_PATTERN`; AEIV to confirm format (U-2) | yes (default pattern alphanumeric only; an earlier probe showed underscores accepted, no longer true) |
| A5 | CHANGE (§5.2/5.3) | Increasing `quantity` or moving `period_end` forward needs a payment reference not previously sent for that subscription; reuse rejected; decreasing seats needs no payment | yes (`events.py`) |
| A6 | ADD (informational) | Reminder to the org administrator exactly 3 days before stored expiry; at expiry a 7-day grace starts; access continues the first 2 days; suspended days 3-7; org and data deleted permanently at the end of day 7 unless a verified payment arrives first; a verified payment before deletion reinstates the **existing** organisation, restores access immediately and cancels the pending deletion | see lifecycle sections |
| A7 | CLARIFY (§5) | A verified payment during grace/suspension is sent as a normal `subscription.renewed` (new reference, `period_start`, `quantity`, higher `version`); no special event | open item U-1 |
| A8 | CHANGE (§5.9) | `deleted` payload stays `{aeiv_subscription_id, version}`; meaning "AEIV no longer holds this subscription; terminal"; it does **not** end BlissWork access immediately, start grace or trigger org deletion | yes (`_apply_deleted`) |
| A9 | ADD | Complimentary entitlement only via BlissWork's owner-authorised process; AEIV has no way to mark one; free paid seats cannot be created from AEIV snapshots | yes (U-5 open) |
| A10 | CLARIFY (§7) | `event_id` unique; `version` strictly increasing per subscription; `version <=` last applied is `stale` **including a deletion** (AEIV must bump `version` for a deletion; AEIV says it allocates last+1); `(aeiv_subscription_id, payment.reference)` unique | yes |
| A11 | CLARIFY (§2.1/8.2) | A pull answer must carry the **requested** `organization_ref`, otherwise `bad_response`, applied to nobody; 404 = no subscription, any other error = unavailable, never an activation | yes (F-2) |
| A12 | CLARIFY | `organization_ref` is a UUID; fix the `org_abc123` examples in §2.1/3.5 | doc only |
| A13 | CLARIFY (§2.2) | A deletion has no `organization_ref`, so an organisation-filtered feed never returns it; BlissWork reads the unfiltered feed | yes |

**Open commercial/product items (not approved, not implemented):** **U-1** `period_start` for a late renewal during grace (BlissWork stores AEIV's verified `period_start`; expiry = start + interval); **U-2** exact `payment.reference` format and length (alphanumeric is AEIV's stated shape; verification is AEIV's attestation, BlissWork makes no Razorpay call and trusts the authenticated channel); **U-3** immediate-termination signal (AEIV cannot distinguish "org deleted" from "operator removal" on the wire; both are `cancelled` then `deleted`); **U-4** erasure of never-paid trial organisations (AEIV knows nothing of them; the executor never deletes trial-only orgs); **U-5** how AEIV may mark a complimentary grant and who authorises it; **U-6** upgrade/downgrade/proration/interval conversion (above); **U-7** a mechanism guaranteeing a backup before permanent deletion (see lifecycle sections; `app/billing/backup_verification.py` now exists in the tree and is fail-closed, production wiring Unknown).

**Behaviour while undecided (all still open, 2026-12-05):** U-1 BlissWork stores AEIV's verified `period_start`; U-2 the pattern is configurable, default alphanumeric; U-3 an AEIV deletion is never read as immediate termination (BlissWork's dates govern); U-4 the executor skips never-paid trial organisations; U-5 complimentary snapshots from AEIV are refused (`conflict`), only BlissWork's owner-authorised grants count; U-6 unsupported, only seat decreases and same-period state changes apply without payment; U-7 the backup gate is fail-closed and nothing is deletable until its evidence exists. The sources assign these to "product + AEIV" (U-1, U-3, U-5) or to the owner; none is decided. Deletion readiness requires U-1, U-3, U-4, U-5, U-6 and U-7 decided (see Blockers).

### BlissWork's ambiguity decisions (register BW-A-1..A-11, outcome as of 2026-12-05)
Nobody authorised "current behaviour" as a business rule unless stated.

| ID | Question | Outcome |
|---|---|---|
| BW-A-1 | `payment.reference` format undefined; any non-empty string unlocked access | **Closed** by A4 pattern (pinned by `IOP_03d`, formerly strict xfail; the test file has no xfail now, not re-run) |
| BW-A-2 | What does `deleted` do to the organisation (first implementation: cut period, `SUSPENDED` at once, schedule deletion) | **Superseded** by A8: records state only |
| BW-A-3 | Deletion payload has no `organization_ref`, so a per-org feed read never returns it | BlissWork walks the unfiltered feed; AEIV to be told (A13) |
| BW-A-4 | After deletion does pull return 404 or `status=deleted`? | Both safe: 404 -> no subscription, never revokes; `status=deleted` ends AEIV-attested access |
| BW-A-5 | Is a deletion guaranteed a higher `version`? | Not by contract; `version <=` stored = `stale`, silent, revokes nothing; AEIV says `last + 1` |
| BW-A-6 | `halted` vs `past_due` (no `halted` event) | `halted` treated as `past_due` (stored paid period + 48 h, then suspension); owner decision pending |
| BW-A-7 | Does `cancelled` get the 48 h window? | Yes: ends at `period_end` then CANCELLED (access) until +48 h; owner decision pending |
| BW-A-8 | Event type contradicting status | Status drives state; event type used only for `deleted`, `refunded` and notices |
| BW-A-9 | Non-UUID `organization_ref` (examples use `org_abc123`) | Event `orphaned` (webhook/feed) or `bad_response` (pull) |
| BW-A-10 | Fresh evidence needed on `reactivated`? | State may flip for a verified subscription; time only with a new reference |
| BW-A-11 | Refund | Recorded, owner alerted, access unchanged (as contract) |

### Receiver gaps found by the reconciliation (probes in a scratch copy, 2026-12-04) and tree status
Reconciliation verdict was **PARTIALLY COMPLETE** (AEIV's `contract.md` absent, 0 of 11 handoff tests run against AEIV, open decisions). Gaps G-01..G-04 were reported as production blockers; tree status 2026-12-05 (source present, not re-run, nothing deployed):

| Gap | Reported finding | Tree status |
|---|---|---|
| G-01 | no verified backup before permanent organisation deletion | `app/billing/backup_verification.py` (fail-closed Ed25519-signed manifest + restore evidence) is wired into `deletion.py`; production wiring and backup-host keys Unknown |
| G-02 | deletion pre-check against AEIV skipped when AEIV credentials unset (fail-open) | `deletion.py` now blocks with `aeiv_credentials_<state>` ("missing configuration is not verification") |
| G-03 | user-requested purge never called AEIV's `/organizations/{ref}/deleted`; executor call best-effort without retry | `app/billing/aeiv_deletion_notice.py`: intent enqueued inside the purge transaction (`jobs/purge_orgs.py`, both paths), delivered by billing-sync with a 5 min lease, backoff 60 s doubling capped at 6 h, `BILLING_AEIV_NOTICE_MAX_ATTEMPTS` default 12 then `failed_permanent`; only for orgs AEIV can know |
| G-04 | events after BlissWork deleted an org raised loud `PLATFORM_ORPHAN` alerts | fixed: `_expected_after_deletion` (above) |
| G-05 | AEIV's authoritative `contract.md` absent | **Open** |
| G-06 | accepted `pay_` ids with underscores | closed by alphanumeric default; configurable |
| G-07 | MED: AEIV complimentary snapshots refused as `conflict` (noise per pull; U-5) | **Open**; proposed: quiet-reject `source:"complimentary"` with a distinct non-alerting status |
| G-08 | MED: AEIV (handoff test 9) expects `deleted` to end access; BlissWork records only | **Open**: A8 is a proposal, AEIV not told; U-3. Tree: `_apply_deleted`; test `an_aeiv_deletion_neither_deletes_nor_suspends...` |
| G-09 | MED: `halted` keeps access to stored period + 48 h, no halted-specific notice | **Open**, owner decision (BW-A-6) |
| G-10 | MED: late renewal `period_start` (U-1) | **Open**; ask AEIV what a late `renewed` carries |
| G-11 | LOW: no dedicated `updated` -> `cancelled` two-event test | Open |
| G-12 | MED: `test-vectors.json` not supplied | Open (AEIV + BlissWork) |
| G-13 | MED: AEIV parks a 401, so a wrong/rotated `AEIV_EVENT_SECRETS` silently loses delivery | Open runbook item: rotate by **adding the new key first** (all listed keys accepted), alert on `events_attention`, replay from the feed after any outage |
| G-14 / G-15 | LOW: seat-increase snapshot without a new payment is `conflict` (AEIV has no seat-change operation, U-6); AEIV caps (1000 / 175) below BlissWork's 10000 | Open (product: align copy, optionally lower `AEIV_MAX_SEATS`) |
| C-1 | deletion metrics and alerts | **Closed in source** (11 rules); prod routing Unknown |
| C-2 / N-4 | Go gateway, web/desktop, Rust tests never run against suspension/recovery | **Open** |
| C-3 | Rust auth-svc unaligned | Guarded; parity not implemented |
| C-4 | owner decisions U-4..U-7 | **Open** |
| C-5 | AEIV `paid_at` not stored | Open, accepted |
| C-6 | changes uncommitted, mixed with other sessions' work; curated commit (`git add -p`/explicit paths, never `git add -A`), build on a non-production host | **Open** |
| N-1/N-3 | manifest and restore-result hooks in `backup-db.sh`/`restore-test.sh` | **Closed in source** (signed schema 2); provisioning and a first real run open |
| N-2 | migration 0042 reviewed/applied with the deploy | Open (deploy step) |
| N-5 | backup signing key, `BACKUP_READ_GID`, compose review, restore-test timer, Prometheus rule loading | **Open, none performed** |

This is the single gap register (G-05 and G-06 above). AEIV-side gaps are AEIV-reported (see the deviations table).

Probes (scratch, not in the repo): P1 orphan alerts (now fixed); P2 complimentary snapshot -> `conflict`; P3 `active -> payment_failed(past_due) -> updated(halted) -> reactivated` = `PAST_DUE -> PAST_DUE -> ACTIVE`, access still true after `halted`; P4 seat increase without payment `conflict`, decrease `processed`; P5 token valid; P6 reference shapes; P7 503 `snapshot_unavailable` -> `AeivError(503)` and extra keys ignored. Re-check of Python/Rust pinning: `Makefile` pins `auth-svc`/`billing-svc` to Python; `scripts/billing-sync.sh` runs `python -m app.jobs.billing_sync`; `.deploy/rust-disabled` does not exist. The reconciliation reported that a Rust opt-in was not blocked and would lack the evidence gate, deleted-terminal, org binding, deletion executor and reminder; **since then** the `Makefile` has a "Rust auth-svc GUARD" (`RUST_BLOCKED_SERVICES := auth-svc`, parse-time `$(error ...)` unless `docs/migration/rust/RUST_AUTH_SVC_PARITY_APPROVAL.txt` has non-empty `Approved-By:` and `Parity-Report:` lines; also enforced in `rust_apply_args` and `scripts/ci/check-rust-first.sh`); the approval file does not exist (checked 2026-12-05), so auth-svc cannot be selected as Rust via `make`.

### Interoperability test status
**Cross-system (against a real or staging AEIV with Razorpay test mode): 0 of 11 handoff tests run; none can run until AEIV provides a non-production environment, `contract.md` and `test-vectors.json`.** Nothing is claimed compatible until they pass. AEIV's required 11 tests and the BlissWork-side evidence (all against the in-repo simulator `tests/aeiv_sim.py` and disposable infrastructure only):

| # | Handoff test | BlissWork side (2026-12-04) | Note |
|---|---|---|---|
| 1 | Handover -> checkout accepted/refused by AEIV (UUID org, hex jti, 600 s; non-UUID/non-hex/601 s refused) | PASS (token is exactly what AEIV requires; probe P5) | acceptance is AEIV's behaviour |
| 2 | `test_aeiv_checkout_creates_subscription` (test card; browser return alone activates nothing; `activated` with `pay_` reference) | PASS (receiver half; `IOP_01`, `IOP_03c`) | needs AEIV + Razorpay test mode + browser |
| 3 | `test_aeiv_organization_binding` / cross-org | PASS (receiver half; `IOP_11`, `IOP_05b`, second-org-claim test) | |
| 4 | Snapshot parsing (active, past_due, halted, cancelled-at-period-end with null `next_billing_date`, complimentary; 404 unpaid; 503 unreachable; extra keys; absent `payment`) | PASS* | **complimentary refused as `conflict`** by approved rule |
| 5 | Webhook authentication (200/401/503/duplicate no-op) | PASS | AEIV's parking/retry is its side |
| 6 | Event ordering, feed `after`/`has_more`/late commit/cursor restart | PASS (feed recovery + replay suites) | |
| 7 | Payment evidence (none -> no entitlement; non-`pay_` refused; `renewed` needs new reference; `payment_failed` carries none) | PASS* | now alphanumeric after pattern tightening |
| 8 | Status transitions incl. `halted` -> access off | PASS* | **divergence:** BlissWork keeps access through stored period + 48 h; no dedicated test of the exact `updated` -> `cancelled` two-event sequence (minor gap) |
| 9 | `subscription.deleted` (ends access; orphan without loud alert; conflict; stale; mapping only) | PASS* | "ends access" intentionally not implemented (approved rule); orphan-alert expectation closed by G-04 fix |
| 10 | Refund records and alerts, access unchanged, per-refund amount | PASS | per-refund amount recorded as sent, not asserted separately |
| 11 | Org deletion: `POST /deleted` idempotent; later `cancelled`/`deleted` resolve without spurious alert | was FAIL/GAP | both halves now in source (G-03, G-04); no test run since |

Results recorded 2026-12-04 via `tools/dev/python-svc-sandbox.sh auth-svc <args> -o addopts=` (Docker `--internal` network, throwaway Postgres 17 + Redis 7.4, repo read-only; no production reachable): mapped subset of 19 files **402 passed** (130 s); receiver remediation run **63 passed, 1 xfailed** (interop + deletion + resolver, 26.6 s), all unit **693 passed**, all integration **679 passed, 1 xfailed, 1 error** (testcontainers needs a Docker socket the sandbox lacks: `test_admin_success_paths.py::test_platform_breakdown_marks_android_unavailable_never_fabricates_zero`, unrelated); scratch probes 9 passed, 1 failed (P1, since fixed). The regression proof ran `test_aeiv_deletion.py` against a scratch tree with the new dispatch removed: 23 failed, 4 passed. **These numbers predate the lifecycle rewrite**: today `test_aeiv_interop.py`, `test_aeiv_deletion.py`, `test_aeiv_deleted_resolution.py` define 19, 19 and 4 test functions (parametrised cases not counted) and `test_aeiv_deletion_notice.py` 13; nothing was re-run for this document.

BlissWork-side `IOP-01..IOP-11` (`tests/integration/test_aeiv_interop.py`; the module docstring still cites the former file `BLISSWORK_AEIV_INTEROPERABILITY_TEST_MATRIX.md`, deleted on 2026-12-05 and merged into this section; repoint that comment when the test module is next edited) were written from the task brief **before** the handoff was available, so they are **provisional and not the handoff's definitions**: 01 valid activation (paid period, ledger row), 02 renewal with a NEW reference (+02b reused reference refused), 03 missing/invalid evidence grants nothing (03b unpaid statuses, 03c browser return cannot activate, 03d non-`pay_` ids), 04 bad authentication (9 signature variants, +/-400 s, unknown kid, secrets missing/malformed, rotation) -> 401/503 with nothing stored, 05 invalid snapshots/AEIV down/other org's snapshot never applied, 06 valid snapshot applied once and older ignored, 07 minimal `deleted`, 08 deletion resolved via stored mapping (unknown -> `orphaned`, duplicated -> `conflict`), 09 duplicate and replayed events change nothing, 10 version ordering, 11 cross-org isolation under RLS. Rows IOP-08/10/11 and the DEL-* access assertions were rewritten for the approved lifecycle; current statuses are in "Lifecycle and deletion test evidence" (Verification matrix).

## Subscription lifecycle state machine and deletion safety

**Normative.** Owner-approved rules (2026-12-04): BlissWork owns subscription records, expiry, grace, suspension, reactivation and organisation/data deletion; AEIV only processes and confirms payment. Implemented by Python `services/auth-svc` (authoritative). Status: **Implemented / unverified** (green against disposable Postgres/Redis and the simulator with frozen clocks), uncommitted, **not deployed**; the deletion executor has never touched real data and cannot delete anything in production today. Citations into this section (do not rename the sub-headings): `state_machine.py` and `events._apply_deleted` ("lifecycle specification", spec section 6 = "`subscription.deleted` semantics"), `tests/integration/test_subscription_lifecycle.py` ("section 4" = "States and exact time boundaries"), `billing_deletion.yml` (= "Deletion observability").

### States and exact time boundaries
`E` = stored expiry (`organization_subscriptions.current_period_end`, UTC; trials use `trial_ends_at`). All comparisons are timezone-aware UTC. State is derived on read by `state_machine.resolve(Facts, now, Policy)` and persisted by `lifecycle.recompute` (the only writer of `subscription_status`/`suspend_at`/`delete_at`; audits to `subscription_transitions`).

| Interval | State(s) | Access | Enforced by |
|---|---|---|---|
| `t < E-3d` | ACTIVE | yes | resolver |
| `E-3d <= t < E` | RENEWAL_DUE; **one** reminder to the organisation administrators | yes | resolver; `scheduler.expiry_notice` |
| `E <= t < E+48h` | grace days 1-2: PAYMENT_PENDING (PAST_DUE if AEIV failing; CANCELLED if set to stop, ended, or complimentary) | **yes** | resolver |
| `E+48h <= t < E+6d` | SUSPENDED | no | resolver, Redis flag, login guard, seat gate |
| `E+6d <= t < E+7d` | DELETION_PENDING (the 24 h warning, `billing_deletion_warning_hours`) | no | same |
| `t >= E+7d` | deletion **eligible**; done only by the executor after all gates | no | `app/billing/deletion.py` |

Path: TRIAL_ACTIVE -> (verified purchase) ACTIVE -> RENEWAL_DUE -> grace -> SUSPENDED -> DELETION_PENDING -> DELETED; a verified payment before the deletion commits returns the organisation to ACTIVE.
- **Boundaries are inclusive of the later state** (exactly `E` = expired, `E+48h` = suspended, `E+7d` = deletion-eligible). Values are configuration: `BILLING_RENEWAL_REMINDER_DAYS=3`, `BILLING_RECOVERY_HOURS=48`, `BILLING_DELETION_DAYS=7`, `BILLING_DELETION_WARNING_HOURS=24`, trial 7 days / 9 members.
- **Resolver rules** (tree-read): a paid period needs the verified marker (`payment_verified_subscription_id`); AEIV `halted`/`past_due`, or `grants_access=false` (unless `deleted`), is "failing" (PAST_DUE, never new access); `cancel_at_period_end` or AEIV `cancelled`/`expired`/`deleted` removes the RENEWAL_DUE state; complimentary grants skip reminder/payment states and end like a cancelled plan; no trial recorded fails safe to TRIAL_ACTIVE; an expired trial cannot end a live period; `DELETED` only via the executor. Grace start/end and the 2-day window are **derived** from `current_period_end` (stored only as `suspend_at` = E+48 h, `delete_at` = E+7 d, `grace_ends_at` = legacy mirror of `suspend_at`).
- **Reminder** (was 7 days): sent to every administrator for a verified non-complimentary paid organisation (also one set to stop or deleted on AEIV's side) only inside `[E-3d, E)`, once per expiry (ledger `billing_notifications`, key `RENEWAL_REMINDER` + expiry timestamp), re-armed when the expiry changes, never late or after a renewal. The job's `scheduled_at` is only a hint: a delayed scheduler cannot delete early.
- **Payment at a boundary** counts from when BlissWork *applies* it under the subscription row lock: before the deletion commits (even at exactly `E+7d`) it recovers the organisation; after, it is recorded `orphaned` and nothing is resurrected.
- Evidence, seat and expiry-calculation rules are contract sections 4.2-4.4 and 6; the stored expiry is always BlissWork's. Open U-1: a late payment's `period_start` decides how much time the customer loses (BlissWork stores AEIV's verified `period_start`).

### Where the lifecycle facts live
No lifecycle-specific column or migration was needed (all in 0033/0041): `organization_subscriptions` (`aeiv_subscription_id`, `aeiv_customer_id`, `subscription_status` vs `aeiv_status`, `member_limit`, `plan_type`, `current_period_start|end`, `suspend_at`, `delete_at`, `grace_ends_at`, `last_event_version|id`); `subscription_payments` (verified payments; `verified_at` is BlissWork's time, AEIV's `paid_at` is **not** stored); `subscription_transitions` (audit; triggers `schedule`, `payment_recovery`, `billing_deletion`); `billing_events` (inbox); `billing_notifications` (notice ledger); `organization_deletion_jobs` (`scheduled`/`running`/`failed`/`completed`/`cancelled`, `attempts`, `last_error`, `steps` incl. `steps.block` and `steps.backup_evidence`); `deleted_orgs` tombstone; `aeiv_deletion_notices` (0042).

### `subscription.deleted` semantics (spec section 6)
Fully described in "`subscription.deleted`: original incompatibility, fix, current meaning": it only records AEIV's state (terminal, `grants_access=false`); it does not suspend, cut the paid period, or schedule/run any deletion. The first iteration did all three and was removed after the lifecycle approval.

### Payment recovery and the deletion race
A verified payment before the deletion commits: authenticate -> validate evidence -> confirm organisation/subscription and that the organisation is not deleted -> update the **existing** subscription record (seats, period, payment) -> recompute (ACTIVE, access at once) -> cancel the pending deletion job -> Redis flag cleared by the next publish -> audit row (`payment_recovery`) plus ledger row. No organisation is created. Payment application and the deletion job take the **subscription row lock first, then the job row** (same order everywhere); inside the lock the job re-derives state from facts and the clock, so a renewed organisation cancels the job. No transaction spans network I/O. **Accepted residual risk:** a payment AEIV took before the deadline but delivered after the deletion committed cannot be restored (mitigated by the pre-deletion pull and the hold on unapplied events).

### Jobs (idempotent, restart-safe, state re-read from the database)
- **Lifecycle tick** (`billing_sync` -> `scheduler.tick`; timer **not installed**): applies due transitions via `recompute`; before SUSPENDED it pulls AEIV's snapshot and holds back if AEIV cannot be asked (skipped without AEIV credentials, see Failure handling); sends the reminder.
- **Suspension flags**: ~every 20 s, after each `/v1/integrations/aeiv/` request and each sync, Redis `orgsusp:*` follows the **clock-derived** state (union with the stored status), so suspension does not wait for the tick (`authz_publish.sync_org_suspensions`).
- **Deletion executor** (`python -m app.jobs.billing_deletion`, `scripts/billing-deletion.sh`): no timer exists; intended nightly 05:00 UTC after the 02:30 backup; dry run unless `--execute`/`BILLING_DELETION_EXECUTE=1`.
- **billing-sync** also delivers AEIV deletion notices, walks the feed, re-queues orphans and emits `events_attention`.

### Access enforcement paths
| Path | Basis | Evidence |
|---|---|---|
| API (`SuspendedOrgMiddleware`, shared `authz_version` guard) | Redis `orgsusp:*` flag, clock-derived | tested (real Redis) |
| New sessions / login | `org_subscription_blocks` (`service.py`) resolver at request time; members refused, admins may sign in to pay | tested |
| Seats | `entitlement.reserve_seat` (403 when suspended) | tested |
| `/auth/billing/status`, `/v1/orgs/{id}/entitlement` | resolver at request time | tested |
| WebSocket gateway | closes the organisation's sockets on `orgsusp:changed` (`WatchOrgs`) | **read only; Go tests not run** |
| Web / desktop clients | read `status` and 403 `ORG_SUSPENDED` | **unchanged, not run** |

### Permanent deletion: the four fail-closed gates
`lifecycle.recompute` only **schedules** an `organization_deletion_jobs` row; the row is a hint, never an authorisation, and a gate that cannot be evaluated has failed. Dry run (default) runs gates 1-3 and reports `would_delete` only if all pass.
1. **Eligibility** (database; subscription row, then job and org rows locked): job pending/failed; organisation not deleted; no live complimentary grant; resolver DELETION_PENDING with `now >= delete_at` (an early job is re-aimed at the true deadline, a restored organisation cancels the job); a payment-verified history (**trial-only organisations skipped**, U-4); no unapplied AEIV event (`aeiv_pending_events`).
2. **AEIV verification** (network, no transaction): credentials present and well formed; AEIV answers authenticated; the snapshot is valid, belongs to this organisation, not older than stored. Reasons: `aeiv_credentials_missing|malformed`, `aeiv_unavailable` (unreachable/5xx/408/429), `aeiv_auth_failed` (401/403), `aeiv_invalid_response`, `aeiv_snapshot_missing` (404), `aeiv_invalid_snapshot`, `aeiv_snapshot_conflict|orphaned|failed`, `aeiv_snapshot_older_than_stored`, `aeiv_verification_error`. A renewal applied by the pull sends the job back through gate 1. **Missing configuration is not verification** (G-02: the original executor skipped the pull when unconfigured).
3. **Backup verification** (I/O, 600 s timeout, no transaction) via `BackupVerifier`, next section.
4. **Destructive transaction**: locks re-taken, gate 1 re-run, evidence younger than `BILLING_BACKUP_EVIDENCE_TTL_SECONDS` (300 s; a lock wait cannot stretch it), completed after the suspension, `revalidate`d (15 s). Then `purge_one` (tombstone, crypto-shred, auth-side purge, `org.deleted` event, durable AEIV notice) + job `completed` + `DELETED` + audit rows in **one transaction**; an exception rolls all back and the job becomes `failed`, retried next run (`billing_deletion_failed`; `..._stuck` from 3 attempts). `_purge` first records `delete_requested_at`/`purge_after` because the database `orgs_deleted_guard` only allows a requested deletion whose grace elapsed.

A block is written to the job (`steps.block`: reason, detail <= 200 chars, consecutive count, time; `last_error`), logged `billing_deletion_blocked` (`..._repeated` from the 3rd) and cleared by the next passing run. The process exits non-zero on any block or failure; there is no bypass flag.

### Backup-verification gate (G-01)
`app/billing/backup_verification.py`: `BackupVerifier.verify(org_id, suspended_at, now) -> BackupEvidence | raises BackupVerificationError(reason)` plus a cheap local `revalidate`; the executor holds no backup-provider logic. **The default `UnconfiguredBackupVerifier` refuses everything** (`backup_verification_not_configured`, selected when `BILLING_BACKUP_MANIFEST_DIR` is empty or not absolute); there is no "assume a backup exists" mode (vouching doubles exist only in tests). `ManifestBackupVerifier` requires validly signed (Ed25519; auth-svc holds only the public key) manifest and restore evidence; a backup completed within `BILLING_BACKUP_MAX_AGE_HOURS` (26: one missed night blocks) and **after** the organisation's suspension; all nine databases, globals and media; artifact sizes and SHA-256 recomputed; an isolated restore within 192 h in which **this organisation** was extracted and merge-rehearsed. **Tree vs the 2026-12-04 verification report** (unsigned schema-1 manifest, 13 reasons): the tree is schema 2, signed, 20 reasons, with compose wiring (read-only `/backups`, public key, `BACKUP_READ_GID`) in `docker-compose.prod.yml` (~l.845-865). Evidence comes only from disposable infrastructure. **Not done on production:** signing key, manifests, restore evidence, mount, restore-test timer, backup alerts, so every due deletion is blocked (test `test_with_no_backup_verification_facility_configured_permanent_deletion_is_blocked`). Provisioning, field reference, reasons and recovery: [BACKUPS.md](../BACKUPS.md#backup-and-restore-verification-runbook-subscription-deletion-gate). Open U-7: only full-cluster dumps exist; per-organisation recovery (restore the cluster, then extract) is unrehearsed on production data.

### Durable AEIV deletion notice (G-03)
`deleted_at` is set in exactly one place, `jobs/purge_orgs.purge_one`, used by the user-requested purge and by the executor (structural test `tests/test_org_deletion_entry_points.py` fails on a second writer). `aeiv_deletion_notice.enqueue` inserts one `aeiv_deletion_notices` row **inside the purge transaction** (crash-safe), only for organisations AEIV can know (subscription id on record, a handover token ever issued, or an AEIV event). billing-sync's `deliver_due` claims rows (`FOR UPDATE SKIP LOCKED`, 5 min lease, so a killed sender is retried), then sends the signed `POST .../organizations/{org}/deleted` `{}` **outside any transaction**; success requires the reply's `organization_ref` to equal ours. Failures back off 60 s doubling, capped 6 h, up to `BILLING_AEIV_NOTICE_MAX_ATTEMPTS` (12), then `failed_permanent` with log, metric and alert. A delivered row is never resent. Without AEIV credentials rows stay pending (billing-sync `degraded`). The notice is an announcement: BlissWork never waits for it. Expected `cancelled`/`deleted` echoes afterwards are quiet (G-04 paragraph above); unknown organisations or ids, other event types (payments above all), invalid versions and cross-tenant claims stay loud.

### Deletion observability
Pushgateway lines plus tested rule files. `blisswork_billing_deletion_*` (job `blisswork_billing_deletion`, pushed after **every** run, dry runs included): `last_run_timestamp_seconds`, `last_run_ok`, `executor_enabled`, `jobs_pending|stuck|retrying|failed|overdue` (stuck = blocked 3+ runs or 3+ failed attempts; overdue = due > 24 h), `backup_verification_failures`, `aeiv_verification_failures`, `blocked_this_run`, `failed_this_run`, `backup_verification_seconds_max`, and `jobs_blocked{reason}` (bounded code enum, the only label). `blisswork_billing_sync_deletion_notices_{delivered,retried,pending,failed_permanent,oldest_pending_seconds}` (job `blisswork_billing_sync`). No organisation id or user appears in any series (asserted by tests). `billing_deletion.yml` holds **11** alerts (the 2026-12-04 report said 10; `BillingDeletionBackupVerificationSlow`, > 300 s for 10 m, was added later) with 5 promtool test groups: `BillingDeletionBackupVerificationFailing`, `...AeivVerificationFailing` (warning, 30 m), `...JobsStuck` (critical, 30 m), `...Failed` (critical, immediate), `...RetriesPersist` (warning, 1 h), `...Overdue` (critical, 1 h) and `...NotRunning` (warning, > 36 h) only when the executor is enabled, `...QueuedWhileDisabled` (info, 48 h), `AeivDeletionNoticeFailed` (critical), `AeivDeletionNoticeBacklog` (warning, > 1 h pending). Logs: `billing_deletion_run|blocked|blocked_repeated|failed|stuck|would_delete`, `billing_organization_deleted`, `billing_payment_recovery`. **Nothing fires today** (executor unscheduled); rule loading/routing in production is Unknown.

### Python / Rust
Python is authoritative. Rust `rust-services/auth-svc` ("written without a compiler; never compiled or executed", `aeiv.rs:24`) has no `snapshot_rules`, payment ledger, reused-reference/other-organisation/deleted-terminal checks, pull-snapshot binding, 3-day reminder (its config still says 7), deletion executor, notice or post-deletion handling; its resolver lacks `verified_payment`/`aeiv_grants_access` and its `subscription.deleted` likely wipes `period_end`, so a Rust deploy would **grant access Python denies**. The pinning convention is now enforced by the three-layer guard described in the Receiver-gaps paragraph and in [RUST_AUTH_SVC_GUARD.md](../migration/rust/RUST_AUTH_SVC_GUARD.md) (Makefile parse-time `$(error)`, deploy-time `die` in `rust_apply_args`, CI `scripts/ci/check-rust-first.sh`), lifted only by `docs/migration/rust/RUST_AUTH_SVC_PARITY_APPROVAL.txt` with non-empty `Approved-By:` and `Parity-Report:` (absent, 2026-12-05). No Rust code was changed; the earlier idea of a `.deploy/rust-disabled` file is superseded (file does not exist).

## Audit findings and status

Source: payment-integration audit of 2026-12-04 (analysis only), remediation report and continuation report of the same day. Status column reflects the end state across all three plus a tree re-check; nothing is **Deployed** or production-verified.

### Findings register (subscription-relevant plus the cross-cutting ones)

| ID | Sev. | Finding | Status |
|---|---|---|---|
| PAY-C1 | Critical | Donations not deployed/enabled (image, migration 0011, web CSP, `RAZORPAY_ENABLED` false) | **Closed by removal (2026-12-05):** the donation feature no longer exists |
| PAY-C2 | Critical | No BlissWork-owned Razorpay webhook path for donations; reconciliation unscheduled | Source changed after the audit: remediation chose "no webhook dependency" (browser verify + scheduled reconciliation); a later session added BlissWork's own donation receiver, which was removed with the whole donation feature on 2026-12-05 (migration 0014 deleted unreleased). **Closed by removal.** |
| PAY-C3 | Critical | AEIV subscription integration unconfigured, contract absent, routes appear missing, zero traffic | **Open / Blocked** (AEIV + secrets). A BlissWork-authored contract now exists (this doc) but is unagreed |
| PAY-H1 | High | Entitlement resolver ignored `grants_access` and payment status: with a future `period_end`, `active, pending, incomplete, created, unpaid, payment_failed, cancelled, none` all resolved ACTIVE with access (executed probe); only `past_due`/`halted` differed (PAST_DUE, access true) | **Remediated in source, tested vs simulator** (evidence gate `snapshot_rules.py`, resolver needs `verified_payment`, `grants_access=false` = failing path; probe result reversed). Grep-confirmed in tree: `FIRST_VERIFICATION_STATUSES`, `UNPAID_STATUSES`, `PERIOD_DAYS`. Uncommitted, not deployed. Depends on AEIV actually sending `payment.reference` |
| PAY-H3 | High | billing-sync / donation reconciliation timers not installed; unit files point at `/home/ubuntu/BlissWork/...`; donation job defaulted to staging | **Open** for billing-sync (unit still `/home/ubuntu`; re-confirmed). The donation reconciliation units and installer were removed 2026-12-05 |
| PAY-H4 | High | Working-tree auth-svc `import app.main` failed (`drain_lock` not re-exported by `app/events/outbox_dlq.py`); stale root-owned `services/shared/outbox_dlq/build/` can shadow source | `drain_lock` is now re-exported in `outbox_dlq.py` (tree grep) - **remediated in source, unverified**; stale `build/` directory **still present** (ls). Continuation report's "import fails because host lacks dependencies, not a code defect" is a separate host-level explanation; both can hold. Build only from a clean `git archive` |
| PAY-M1 | Medium | No server-side checkout session; `jti` stored never read; payments not correlated to a checkout (events carry only `organization_ref`) | **Open**; needs AEIV decision: server-to-server "create checkout session" returning `checkout_id` echoed in events (preferred), or echo `jti`/`checkout_ref` |
| PAY-M2 | Medium | `.env.prod` attached to every service via `x-svc-defaults`; auth-svc holds the live-prefix Razorpay key secret; `.env.prod` mode 664 | **Open**. Plan: split env per service (`.env.prod.auth-svc` AEIV secrets/JWT/auth DB; `.env.prod.billing-svc` Razorpay/billing DB; shared non-secret), compose mounts only required files, mode 600, rotate secrets after split, audit logs for env leakage. Only auth-svc needs AEIV secrets |
| PAY-M3 | Medium | AEIV donation-relay contract was a guess | Superseded: relay removed in remediation (see DONATIONS.md for the later owner reconciliation) |
| PAY-M4 | Medium | Enabling Razorpay also enabled legacy INR credit purchases | Remediated in source: new `RAZORPAY_PURCHASES_ENABLED` (default false), tested; not deployed |
| PAY-M5 | Medium | `platform_operators` empty; refunds/admin unusable | **Open** (provision after deploy; needed only for purchase/pricing administration now) |
| PAY-M6 | Medium | Thin subscription data model: no payment ledger, non-unique `aeiv_subscription_id`, no `aeiv_status` CHECK, `member_limit` 0/unbounded, no FK on `org_id` | **Partially remediated in source**: 0041 adds `subscription_payments` (UNIQUE ref), `payment_verified_subscription_id`, `CHECK (member_limit <= 100000) NOT VALID`; cross-org claim blocked in application code. **Not remediated** (per sources): UNIQUE on `aeiv_subscription_id`, `aeiv_status` CHECK, `member_limit` >= 1 lower bound, FK on `org_id`, invoice/checkout reference storage |
| PAY-M7 | Medium | Razorpay behaviours unverified live (capture params, receipt lookup, `GET /v1/disputes`) | **Open** (needs test-mode run); applies to the INR credit-purchase flow only (the donation scope was removed) |
| PAY-M8 | Medium | Deployed web CSP blocks Razorpay Checkout (nginx `index.html` `script-src 'self'`) | Source fixed (`apps/web/index.html`, Caddy CSP), **superseded 2026-12-05:** the donation checkout that needed the Razorpay script is gone, so the CSP was reverted to `script-src 'self'` |
| PAY-L1 | Low | Soft donation abuse guards, no edge rate limit | Closed by removal (2026-12-05) |
| PAY-L2 | Low | Handover token in URL query (`?session=`, carries admin email, 10 min TTL; single-use is AEIV's job, unverifiable) | Open; consider POST/fragment hand-over |
| PAY-L3 | Low | AEIV pull responses authenticated only by TLS (requests signed, responses not); same snapshot can overwrite entitlement via `/auth/billing/refresh` | Open / accepted pending AEIV agreement |
| PAY-L4 | Low | Donation receipt number derivation; not a tax receipt | Closed by removal (2026-12-05) |
| PAY-I1 | Info | Concurrent session edited billing code during the audit | Coordination note; line numbers in the audit were approximate |
| PAY-I2 | Info | Rust billing/auth ports implement the retired hosted flow and are pinned off | Still true (Rust auth-svc has no evidence gate) |
| PAY-I3 | Info | `subscription.refunded` intentionally does not change access | By design |
| PAY-I4 | Info | Designs to preserve: store-first inbox, version-checked snapshots, complimentary-grant protection, suspension held back when AEIV unreachable | By design |

### Remediation outcomes (2026-12-04, all uncommitted, none deployed)
- auth-svc: new `app/billing/snapshot_rules.py` (pure validation + entitlement rules); `events.py` runs snapshot validation, evidence gate, cross-org claim check, payment ledger; `_apply_other` rewritten (no forwarding); `state_machine.py`/`entitlement.py` require the verified marker; config adds `AEIV_REQUIRE_PAYMENT_EVIDENCE`, `AEIV_MAX_SEATS`; deleted `billing_svc_client.py`, `donation_hints.py` and the donation-flow/relay tests; new tests `test_aeiv_non_subscription_events.py`, `test_aeiv_payment_verification.py` (26), `test_snapshot_rules.py`, `integration/feed_support.py`; `aeiv_sim.py` now sends `payment` and the right SKU; feed replay/recovery tests ported to a subscription-event vehicle.
- Migration `0041_subscription_payment_verification` (additive, rollback provided): column `organization_subscriptions.payment_verified_subscription_id` (backfilled only where `last_payment_reference` existed), `CHECK (member_limit <= 100000) NOT VALID`, table `subscription_payments` (UNIQUE `(aeiv_subscription_id, payment_reference)`, RLS via `apply_org_isolation`). Tested on a throwaway Postgres only.
- Tests executed (throwaway `python:3.13-slim` + `postgres:17-alpine`, fakes only): auth-svc AEIV/billing/complimentary/RLS/suspension/feed/state-machine/signing/rules (16 files) **293 passed, 1 failed, 4 errors** (all 5 are Redis-testcontainer refusals at `127.0.0.1:55445`, environment only; the same set as the audit). The run used a copy patched to export `drain_lock` and with stale `build/` removed. The audit's own earlier run: HEAD `736ed31b` 219 passed, 2 skipped, 1 failed, 4 errors; working tree then had 197 import errors (PAY-H4).
- The continuation report ran nothing (no deps on host); it cites the 293/283 figures as historical and "verified in source" means source/test-file review only.
- Verified-in-source behaviours (tests named in the sources): bad signatures -> 401 and nothing stored; duplicate event no-op 200; out-of-order convergence with stale old event; second org claiming one subscription -> conflict; unverified row confers no paid period even with future end; renewal with new payment extends and adds ledger row; access ends after paid period + recovery window; renewal during suspension restores; refund recorded without state change; deleted event needs only identity; missed webhooks recovered via feed; snapshot-on-return applies through the same path.

### Lifecycle and deletion remediation outcomes (2026-12-04, Prod-Sid @ `736ed31b` + uncommitted work; **PARTIALLY COMPLETE**)
Found: nothing executed `organization_deletion_jobs` (only user-requested deletion was purged); the 48 h / 7 d windows already matched the rules; the reminder was 7 days. Changed in `services/auth-svc`: 3-day reminder; BlissWork-calculated expiry and Razorpay-payment-id evidence, seat/extension needing an unused reference (closes xfail A-1 and F-1); `subscription.deleted` records only; the **permanent-deletion executor** (new) and, later that day, its gates (G-01 interface, G-02, G-03, G-04, G-06), deletion metrics, 11 alert rules and the Rust guard; a `payment_recovery` audit row; clock-derived Redis flags and entitlement. Signed-manifest backup infrastructure came from a later session ([BACKUPS.md](../BACKUPS.md)). Each reported gap was verified against code first (G-02 skipped the pull; G-03 `notify_deleted` used only by the executor; G-04 reproduced by probe P1; G-06 underscore accepted; Rust opt-in selectable).

Not COMPLETE because: Go gateway, web and desktop were read but not run; Rust not ported (guarded); backup integration not provisioned; no agreed AEIV contract; U-1, U-3..U-7 undecided; executor unscheduled and never run on real data. Operator-visible changes after a deploy: reminder 4 days later; `conflict` (alert) for a non-`pay_...` reference, `period_end` more than 3 days from the calculated expiry, seats/time raised without a new reference, or a change to a deleted subscription; `subscription.deleted` no longer suspends; Redis flag/entitlement follow the clock (up to ~20 s after a boundary); user-requested deletions start notifying AEIV; billing-sync reports `degraded` while notices are pending without AEIV credentials.

## Connectivity audit, credential setup and verification request (2026-12-08)

Audience: whoever activates AEIV delivery and whoever answers for AEIV. This section is newer than "Current implementation state (2026-12-04)" and **supersedes its statements that the AEIV secrets are absent and that the webhook answers 503 because no secrets exist**. Evidence labels follow the sources: **VERIFIED** = observed on the stated VM on 2026-12-08; **UNVERIFIED** = not checked or not checkable from there; **AEIV-reported** = stated by the AEIV VM session (its source and host were not inspected from BlissWork); **derived** = from code, no live request. Three sessions contributed: a read-only BlissWork audit (~12:00-12:25 UTC), an AEIV-VM configuration session (its env edit and restart at 12:26 UTC), and a BlissWork implementation/verification session (report time ~13:10 UTC). Their verdicts, in order: **PARTIALLY CONFIGURED** (BlissWork, audit), **AEIV SIDE READY FOR BLISSWORK CONFIGURATION** (AEIV; it claims no end-to-end readiness and Razorpay is open), **PARTIALLY VERIFIED** (BlissWork, latest). **Latest overall state: BlissWork -> AEIV authentication works live on both replicas; AEIV -> BlissWork has never been exercised by AEIV's own sender; delivery is still disabled on AEIV; both timers are off; no AEIV event has ever been stored.**

### Initial audit findings (BlissWork, ~12:00 UTC, before the fix)

Context VERIFIED: branch `Prod-Sid`, HEAD `e280d680`, clean tree; running auth-svc image `task-board/auth-svc:e280d680` (replicas `task-board-prod-auth-svc-1/-2`, created 11:59:49 UTC) matched the checkout by SHA-256 prefix for `events.py`, `signing.py`, `aeiv_client.py`, `aeiv_webhook.py`, `config.py`. Rust auth-svc is not running (its compose fragment is not in the project's file list). billing-svc is not running (decommissioned). The live Caddyfile was byte-identical to `infra/caddy/Caddyfile.internal`. `GET` on the webhook returned 405, which confirms Caddy -> auth-svc routing. `.env.prod` had been edited at 11:51 and both replicas had been recreated after it.

| ID | Finding (VERIFIED unless noted) | Status at ~13:10 UTC |
|---|---|---|
| B1 | `AEIV_API_SECRETS` absent from `.env.prod` and both replicas; the value was under AEIV's name `BLISSWORK_TO_AEIV_SECRETS`, which nothing in BlissWork reads (the contract says no aliases). `aeiv_client.is_configured()` was False, so hand-over returned 503 `billing is not configured` and no authenticated request could be built. | Resolved |
| B2 | `AEIV_EVENT_SECRETS` was a bare 64-char hex string with no `kid:` prefix, so `signing.parse_secrets` failed and the webhook returned 503 (`aeiv_event_secrets_misconfigured` instead of `..._missing`; derived, no POST was sent). | Resolved |
| B3 | The key ids to use were unknown on the BlissWork side (receiver looks the secret up by the exact `X-AEIV-Key-Id`). | Resolved: `aeiv1` (inbound), `bw1` (outbound) |
| B4 | Cross-VM secret equality UNVERIFIED (presence/length cannot show a match). | Outbound proven by live authenticated calls; inbound still open |
| B5 | The 15-minute `billing_sync` timer is not installed; `billing_sync_runs` has 0 rows, so no feed pull, no retry of stuck events, no lifecycle tick. | Open (see "Billing sync" below) |
| B6 | AEIV integration API unconfirmed: unsigned probes returned 404 JSON `{"error":"not_found"}` (ambiguous: hidden unauthenticated routes or absent routes). | Resolved for the routes tested: AEIV reports it set `BLISSWORK_INTEGRATION_ENABLED=true` at 12:26 and the routes now answer 401 unsigned and 200/404 signed. The audit does not say whether the flag explained the earlier 404; that inference is not verified. |

Other audit facts. Values in `.env.prod` then: `AEIV_BILLING_ORIGIN`, `AEIV_BILLING_PAGE_URL`, `BLISSWORK_APP_URL` correct; `AEIV_API_BASE` unset, **not a blocker** because the code default equals the expected `https://aeivinternational.com/billing/api/integrations/blisswork`. The two secrets differed from each other (correct: directions must differ). The comment at `.env.prod` lines 314-316 ("deliberately NOT set") was stale; whether it was corrected is not stated in the sources. Migrations: `authdb` 0039-0044 applied (0039-0043 on 2026-12-05 07:20 UTC, 0044 on 2026-12-08 05:41 UTC), AEIV tables present, so no schema blocker; `billingdb` latest applied is 0011 (0012-0014 not applied, billing-svc decommissioned, 0014 deliberately deferred while 2 donation rows exist; unrelated to this integration). Row counts: `billing_events` 0, `billing_feed_checkpoints` 0, `billing_feed_replay` 0, `billing_handover_tokens` 0, `subscription_payments` 0, `aeiv_deletion_notices` 0, `organization_subscriptions` 2, `subscription_transitions` 1; neither subscription row is AEIV-backed. Lifecycle policy in the running container unchanged: `billing_renewal_reminder_days=3`, `billing_recovery_hours=48`, `billing_deletion_days=7`. Webhook-hit history cannot be confirmed: Caddy's access log is not enabled and `docker logs` only reach back to the last recreate; no Prometheus/Loki/Grafana run on the host. Caddy blocks `/metrics`, `/docs`, `*/internal/*` and `*/webhooks/razorpay` with 404 at the edge.

### Credentials as configured (2026-12-08)

AEIV side (AEIV-reported): five variables appended to `/srv/aeiv-web/.env` (backup `.env.bak-20261208122623`, mode 600): `BLISSWORK_INTEGRATION_ENABLED=true`, `BLISSWORK_TO_AEIV_SECRETS` (kid `bw1`), `AEIV_TO_BLISSWORK_SECRETS` (kid `aeiv1`), `BLISSWORK_WEBHOOK_URL=https://app.blissworknetwork.com/api/v1/integrations/aeiv/billing/webhook`, `BLISSWORK_APP_URL=https://app.blissworknetwork.com`. Secrets are independent 64-hex values (`openssl rand -hex 32`), different from each other and from any Razorpay/SMTP value; AEIV's own validator reports no problems. Root cause on AEIV: the earlier values sat in the repo `.env`, which `scripts/deploy.sh` excludes, and one lacked the `kid:` prefix. AEIV restarted `aeiv-web` only (12:26). The two secret sets were then moved out of band to BlissWork; mapping is as in "Operational instructions" (`AEIV_API_SECRETS` = AEIV `BLISSWORK_TO_AEIV_SECRETS`, kid `bw1`; `AEIV_EVENT_SECRETS` = AEIV `AEIV_TO_BLISSWORK_SECRETS`, kid `aeiv1`). The AEIV session reported the handoff file as `/home/Sid/aeiv-blisswork-handoff/blisswork-credentials.env`; the BlissWork session reports shredding `blisswork-credential.env` (singular). The sources do not reconcile the two names, and nothing says the AEIV-side copy was deleted: **UNVERIFIED, confirm it was shredded on the AEIV VM.**

BlissWork side VERIFIED (~13:10 UTC): both replicas (image `e280d680`, healthy, uid 10001, up 23+ minutes) have `AEIV_API_SECRETS` kid `bw1` and `AEIV_EVENT_SECRETS` kid `aeiv1`, 64-char secrets, parser OK, `is_configured()` True, `BLISSWORK_TO_AEIV_SECRETS` unset; their environment equals `.env.prod` (compared programmatically). `.env.prod` is now mode 0600, owner `blisswork` (was 0664; checked first that no container mounts it and that `docker compose config` still reads it as `blisswork` and as root; `.env` 0664 untouched). Copies of the secrets: one found outside the repo, `/home/blisswork/.vscode-server/data/User/History/-2a223927/tbBH.env` (VS Code Local History); **not deleted, owner action: `shred -u` that path.** The repo holds them only in git-ignored `.env.prod`. A pre-change backup of `.env.prod` is in `/home/blisswork/backups/aeiv-integration-2026-12-08/` (`env.prod.pre-aeiv-<timestamp>`). No source, compose or DB change was made in these sessions; HEAD stayed `e280d680`.

### Signing contract comparison and live results

BlissWork code against the AEIV report (AEIV's source and `test-vectors.json` were not available to BlissWork): algorithm (HMAC-SHA256, lowercase hex), header form `t=<unix seconds>,v1=<hex>`, inbound message `"<t>." + raw body bytes`, outbound message `"<t>." + METHOD + "\n" + path?query + "\n" + sha256hex(body)` (path includes the base path `/billing/api/integrations/blisswork`), header names, +/-300 s tolerance with no nonce store, constant-time compare, key lookup by id (inbound accepts all configured keys, outbound signs with the first) all **match**. No signing code was changed on either side and no incompatibility has been shown. Not provable from BlissWork: AEIV's real inbound signer; the signature of a POST with a body on the outbound side (`/organizations/{ref}/deleted`, body `{}`, mutating, not exercised); AEIV's `test-vectors.json`.

| Probe (VERIFIED, from a BlissWork container unless stated) | Result |
|---|---|
| Inbound via the public URL and via `http://caddy:8088`, BlissWork's own signer: missing headers; kid `aeiv1` wrong signature; correct secret with timestamp 400 s old; unknown kid | 401 each |
| Same, correct `aeiv1` signature, body without an `id` | 200 `{"received":true}`, not stored (`aeiv_webhook_unidentifiable_event`); `billing_events` stayed 0 before/after |
| Outbound, both replicas, read-only: unsigned; wrong secret; unknown kid; timestamp 400 s old | 401 each |
| Outbound correctly signed `GET /subscriptions/<nonexistent>` | 404 "AEIV has no subscription for that organization" (authenticated) |
| Outbound correctly signed `GET /events?limit=1` | 200 `events:[]` |
| AEIV self-test through its public edge (AEIV-reported), credential A | unsigned 401, wrong secret 401, correct signature on a nonexistent org 404 "no subscription" |

A request signed by BlissWork's own code does **not** prove AEIV's sender; that proof is still required (next section). Raw body and `X-AEIV-*` headers survive nginx and Caddy (the signature still verifies); the `x-request-id` in the response equals `request_id` in the auth-svc log line, so either side can correlate a delivery.

### Public DNS and network path (open, owner action outside this VM)

VERIFIED 2026-12-08 from BlissWork: this VM is 192.168.30.200 (private); public IPv4 `183.82.156.92` is a shared edge (nginx/1.24 Ubuntu, `via: 1.1 Caddy`) that also serves `aeivinternational.com`. Public URL from host and both containers: `GET .../webhook` -> 405, `allow: POST`, identical over forced IPv4 and over the internal listener. IPv6 is unreachable from this VM. TLS: Let's Encrypt, SAN includes `app.blissworknetwork.com`, valid 2026-11-12 to 2027-02-10, verified with the system trust store; nothing was weakened. TCP from a container to `183.82.156.92:443`, `192.168.30.2:443`, `192.168.30.200:443/8088` connects. The audit's observation that `aeivinternational.com` resolves to the same address was not investigated further. The earlier "containers cannot reach the public hostname (hairpin)" explanation is **withdrawn**: it could not be reproduced and its cause is unproven.

**Defect found:** `app.blissworknetwork.com` is a CNAME to `rnrtechs.com`, a parked Hostinger name that resolves differently by nameserver/resolver:

| Source (queried 2026-12-08) | `rnrtechs.com` | Reaches BlissWork |
|---|---|---|
| ns2.dns-parking.com; BlissWork LAN resolver 192.168.68.1 | A `183.82.156.92` (TTL ~2969) | yes (IPv4) |
| ns1.dns-parking.com | A `88.222.243.2`, `147.79.69.27` (TTL 60) | no (Hostinger) |
| 1.1.1.1 | A `2.57.91.154`, `84.32.84.29` | no: TLS alert "internal error" for our hostname |
| any resolver, AAAA | rotating `2a02:4780:...` | no, and unreachable from this VM |

Consequence: a sender resolving a Hostinger address gets a TLS/connection error. AEIV classifies those as transient and retries (bounded, about four days), so the risk is delayed or failed delivery, not loss; recovery paths are AEIV `platform-events:requeue` and BlissWork's feed pull once its timer runs. AEIV's earlier 405 shows its VM resolved correctly at that moment; stability is unproven. **Recommended owner action (DNS, nothing changed; zone is at Hostinger):** in the `blissworknetwork.com` zone replace the CNAME with an explicit A record `183.82.156.92` for `app` and remove any AAAA for it. Step 1 of the verification request decides how real the risk is.

### Verification request to AEIV (send this; it needs no secret and must never receive one)

*From the BlissWork VM session, 2026-12-08. Do not paste secret values back. **Do NOT enable `aeiv-platform-events.timer` and do not run `platform-events:*` dispatch commands.** Everything below is run by hand, once, from the AEIV VM.*

BlissWork is ready: both `auth-svc` replicas parse `aeiv1:<secret>` (inbound) and `bw1:<secret>` (outbound); the production receiver answers 401 to bad, missing, replayed and unknown-key signatures and 200 to a correctly signed message. Not yet proven: that AEIV's own code produces a signature BlissWork accepts, and that the AEIV VM's own DNS/network path reaches BlissWork's receiver (see the DNS table above, which should be included when sending).

**Step 1. DNS and path, from the AEIV VM (no secrets).**
```bash
date -u +%FT%TZ
getent ahosts app.blissworknetwork.com
dig +noall +answer CNAME app.blissworknetwork.com A app.blissworknetwork.com AAAA app.blissworknetwork.com
cat /etc/resolv.conf | grep -E '^(nameserver|search)'; resolvectl status 2>/dev/null | grep -E 'Current DNS|DNS Servers'
node -e "require('dns').lookup('app.blissworknetwork.com',{all:true},(e,a)=>console.log(e||JSON.stringify(a)))"
curl -4 -sS -i -m 15 https://app.blissworknetwork.com/api/v1/integrations/aeiv/billing/webhook | head -14
curl -6 -sS -i -m 15 https://app.blissworknetwork.com/api/v1/integrations/aeiv/billing/webhook 2>&1 | head -5
```
Expected: the first address Node returns is `183.82.156.92`; the IPv4 curl returns `HTTP/2 405`, `allow: POST`, `server: nginx/1.24.0 (Ubuntu)`, `via: 1.1 Caddy`, a 32-hex `x-request-id`, body `{"detail":"Method Not Allowed"}`. Return the full output. If Node returns an IPv6 address first or any other IPv4, that is a DNS defect to fix before activation.

**Step 2. Genuine AEIV-signed, non-storing probe, using AEIV's real signing code.**
1. In `lib/integrations/dispatch.ts` find how the headers are built and which `lib/integrations/signing.ts` function signs the body. Use that function and the same HTTP call, with the first key of `AEIV_TO_BLISSWORK_SECRETS` from `/srv/aeiv-web/.env` (kid must be `aeiv1`). Do not re-implement the HMAC.
2. Raw body, exactly these bytes, with one fresh `probe_id`: `{"type":"aeiv.connectivity_probe","test":true,"probe_id":"<fresh uuid>"}`. **No `id` field.**
3. Headers: `Content-Type: application/json`, `User-Agent: AEIV-Billing-Webhooks/1`, `X-AEIV-Key-Id: aeiv1`, `X-AEIV-Signature: t=<unix seconds>,v1=<hex>` (as `dispatch.ts` formats it). **Do NOT send `X-AEIV-Event-Id`**: its absence is what keeps the probe from being stored.
4. `POST https://app.blissworknetwork.com/api/v1/integrations/aeiv/billing/webhook`, once, not via the outbox.

Expected: HTTP 200, body `{"received":true}`, headers `server: nginx/1.24.0 (Ubuntu)`, `via: 1.1 Caddy`, `x-request-id: <32 hex>`. Nothing is stored and no subscription or organisation is touched (BlissWork logs `aeiv_webhook_unidentifiable_event` with that request id). Return: HTTP status, body, `x-request-id`, UTC time, and the `t=` value (not the hex). BlissWork matches the request id in `docker logs task-board-prod-auth-svc-{1,2}` and confirms `billing_events` is unchanged. Interpretation: 401 = signature or kid differs from `aeiv1` (check the kid, that raw bytes were signed, and `t` in seconds); 503 = BlissWork fault, report it; connection/TLS error = DNS/path (Step 1).

**Step 3. Negative controls with the same real signer (two requests).** (a) same body signed with `X-AEIV-Key-Id: aeiv2`: expect `401 {"error":"unauthorized"}`; (b) same body with no signature headers: expect 401. Both count toward BlissWork's `aeiv_webhook_rejected_total`.

**Step 4. Only after BlissWork reports Step 2 accepted AND the owner approves: one marked event through the real dispatcher.** This is the only proof of AEIV's full envelope and headers, and it **writes one row** to `billing_events` (status `conflict`, "unsupported event type"; never applied, no subscription or organisation touched; alert-visible). Event id `test-<uuid>`, type `aeiv.connectivity_test`, `data: {"test": true}`, sent once, then re-sent with the same id. Expected: both 200, exactly one row on BlissWork, AEIV marks it delivered. Not requested yet because Step 2 gives a non-writing proof.

Evidence to send back: outputs of Steps 1, 2 and 3 and `date -u`.

### Event handling, retries and dead letters (code review; no code changed)

Evidence: code review plus the 210 sandbox tests from an earlier run (isolated Postgres/Redis, in-repo AEIV simulator, not the real AEIV). **Not tested:** real 503/network-failure retries across the two systems (would need a deliberate production fault).

- Ingestion: raw body -> kid lookup -> HMAC -> `INSERT ... ON CONFLICT (event_id) DO NOTHING` -> inline processing within 6 s; a duplicate id is a 200 no-op; outcomes `processed`/`stale`/`conflict`/`orphaned`/`failed` are never a 4xx; a subscription change, its transition and notice are one transaction. Invalid signature = 401, nothing stored. BlissWork returns 503 only if it could not store. A processing failure after a successful store answers 200 and the row is retried with back-off up to 1 h (`billing_event_stuck` logged from the 5th retry).
- AEIV side (AEIV-reported, source read): `dispatch.ts` treats 400, 401, 410, 413, 422 as permanent (parked dead) and 403/404/408/409/425/429/5xx/network as retryable (1 m, 5 m, 15 m, 1 h, 3 h, 6 h, 12 h, 24 h; 11 attempts, about four days; +/-10 % jitter). 401-as-dead was added 2026-12-04 to follow contract 3.4/7.4 and tests pin it. A failure is never marked delivered. Dead events produce a `[billing][ALERT]` log, an `audit_log` `platform_event_dead` row and a degraded `/ready`, and stay readable from the pull feed. Recovery: `pnpm platform-events:requeue --destination blisswork --actor <you> --reason "<why>"` (same event id; BlissWork deduplicates). AEIV changed only a stale comment in `lib/integrations/dispatch.ts` (uncommitted; running build is `6834b84` on branch `feat/blisswork-billing-donations`, so no rebuild).
- BlissWork has no separate dead state: a `failed` row keeps retrying and stays queryable; alert rules `BillingEventsNeedAttention` and `AeivWebhookUnavailable` exist (no Prometheus on this VM).
- **Dependency:** BlissWork retries stored-but-unprocessed events only inside `billing_sync`. Until that timer runs, an event that exceeds the 6 s inline budget stays `received`. Resolve the sync timer before activating delivery.
- Consequence of AEIV's flag being `true` (AEIV-reported): the hand-over, checkout, manage routes and the signed pull API are live on AEIV; events from any BlissWork purchase go to the outbox and are not sent while `aeiv-platform-events.timer` is disabled; they go out in order once it is enabled. AEIV `/ready` was 200 with `blisswork: ok` after the restart; `aeiv-entitlements.timer` is also disabled; migrations 13/13.

### Billing sync and organisation lifecycle (timer not enabled; nothing executed)

Organisation state VERIFIED read-only (~13:10 UTC): only 2 organisations exist. The non-complimentary one is `TRIAL_ACTIVE`, trial 2026-11-27 to **2026-12-04 10:30 UTC (already ended)**, no paid period, `grants_access` false, 9 seats, 1 member, 0 notifications, 0 deletion jobs. The other is a complimentary `ACTIVE` annual grant (12 members) until 2027-11-23, unaffected.

Computed with the app's own `resolve()` (no writes): the first sync run would set it `SUSPENDED` immediately (its `suspend_at` was 2026-12-06 10:30), `DELETION_PENDING` from **2026-12-10 10:30 UTC**, `delete_at` **2026-12-11 10:30 UTC**, and queue admin notices. That follows the approved rules but is a visible change to a real organisation. Permanent deletion is a separate job (`blisswork-org-purge`), also not installed here.

Shipped unit versus this host (VERIFIED by the BlissWork session; the `snap.docker.dockerd.service` count re-checked in the tree on 2026-12-09: `After=`/`Requires=` appear in 12 `.service` files under `infra/systemd/`, plus `README.md` and `install-reconcile-timers.sh`):

| Item | Shipped | This VM | Action |
|---|---|---|---|
| Checkout path | `/home/ubuntu/BlissWork/Bliss-Work` (exists here, root-owned, not the live checkout) | `/home/blisswork/projects/Bliss-Work/Bliss-Work` | `infra/systemd/install-reconcile-timers.sh` rewrites it (dry run verified) |
| `After=`/`Requires=` | `snap.docker.dockerd.service` | `LoadState=not-found`; the service is `docker.service` | **Not handled by the installer; `Requires=` would make the unit fail.** Fix before installing. |
| `PATH` | `/snap/bin:...` | `/usr/bin/docker` | harmless |
| User | none (root) | root can run docker; `blisswork` is in the `docker` group | fine |
| Script | `scripts/billing-sync.sh` finds a healthy auth-svc by label and runs `python -m app.jobs.billing_sync` | works | the advisory lock makes overlap harmless |

Rollback if enabled: the lifecycle only writes status and notices. To undo that suspension extend the trial through the supported admin path (owner decision) and let the next run recompute; stop with `systemctl disable --now blisswork-billing-sync.timer`; database backup procedure in [BACKUPS.md](../BACKUPS.md) (no scheduled backups run on this host). Recommendation in the source: decide the fate of that trial organisation first; fix the `Requires=` line; run `python -m app.jobs.billing_sync` once under supervision only after approval; then enable the timer.

### Razorpay on the AEIV side (AEIV-reported, 2026-12-08)

`GET /v1/orders?count=1` and `/v1/payments?count=1` with AEIV's live key return **401** `BAD_REQUEST_ERROR "Authentication failed"`. Checked: key id has the `rzp_live_` + 14-char shape, secret has the 24-char length, no quotes/whitespace/CR, the official SDK and curl Basic auth give the same 401, so it is not an implementation or header problem and not a test/live mismatch. Most likely (assumption): the key secret was regenerated or revoked, id and secret belong to different keys/accounts, or live mode is not activated. Only the Razorpay dashboard (Account -> API Keys, Live mode) can settle it: generate a new key pair, replace `RAZORPAY_KEY_ID`/`RAZORPAY_KEY_SECRET` in `/srv/aeiv-web/.env`, restart, repeat the read-only GET (expect 200). Whether the dashboard webhook points at `https://aeivinternational.com/billing/api/webhooks/razorpay` is unverifiable from there. **Payment processing is not operational until fixed.** No order or payment was created.

### Open items and owner decisions (2026-12-08)

1. AEIV-originated proof: Steps 1-3 above (Step 4 needs owner approval).
2. Public DNS: replace the `app` CNAME to `rnrtechs.com` with an A record (owner, at the DNS provider).
3. Billing-sync timer: decide the trial organisation, fix `Requires=snap.docker.dockerd.service` (12 units), install and enable; `blisswork-org-purge` timer also absent.
4. Delete the VS Code history copy of the credentials; confirm the AEIV-side handoff file is shredded; AEIV may delete the stray unused non-`kid:secret` `AEIV_TO_BLISSWORK_SECRETS` line in its repo `.env` (not read by any service; left in place to preserve existing work).
5. AEIV `test-vectors.json` not received; the outbound POST-with-body signature is unverified.
6. Razorpay live-key 401 on AEIV.
7. Owner decision (AEIV): treat 401 as retryable instead of dead? A one-line change in `PERMANENT_REFUSALS` plus 2 test lines, but it departs from the contract BlissWork implements; AEIV would do it only with BlissWork's agreement. The practical protection is the activation order below.
8. Retain Caddy/auth-svc logs so webhook history survives container recreation (Caddy access log is off); update the stale `.env.prod` comment (lines 314-316) if not already done.
9. AEIV's own earlier `AEIV_BLISSWORK_CONNECTIVITY_AUDIT.md` is referenced by its report but is not on this VM, so it was not folded here.

### Activation procedure (do not run until approved)

1. AEIV runs Steps 1-3 and returns the output; BlissWork matches the request ids in `docker logs task-board-prod-auth-svc-1` / `-2` (filter `aeiv_webhook`) and confirms `billing_events` unchanged.
2. DNS fixed (or Step 1 shows stable correct resolution and the owner accepts the risk).
3. Trial organisation and billing-sync fix decided; optionally approve Step 4. AEIV confirms before enabling that BlissWork verifies its signature (ideally via `test-vectors.json`) and that a signed `GET` to the pull API gets a non-401 (already true from BlissWork's side).
4. **[AUTH]** On the AEIV VM: `sudo systemctl enable --now aeiv-platform-events.timer`; watch `pnpm platform-events:status` and `journalctl -u aeiv-platform-events`; on BlissWork watch the auth-svc logs for `aeiv_webhook` and run `select processing_status, count(*) from billing_events group by 1`. On any 401 **stop the timer** (`systemctl disable --now aeiv-platform-events.timer`), fix the key, then `pnpm platform-events:requeue`.
5. After the first real events apply cleanly, install and enable the billing-sync timer.

### Rollback

- Delivery (AEIV): `sudo systemctl disable --now aeiv-platform-events.timer`, or set `BLISSWORK_INTEGRATION_ENABLED=false` and restart `aeiv-web`.
- AEIV env: `sudo cp -p /srv/aeiv-web/.env.bak-20261208122623 /srv/aeiv-web/.env && sudo chown aeiv:aeiv /srv/aeiv-web/.env && sudo systemctl restart aeiv-web` (returns BlissWork to `skipped`). The comment edit: `git checkout lib/integrations/dispatch.ts`.
- BlissWork credentials **[WRITE]**: restore `/home/blisswork/backups/aeiv-integration-2026-12-08/env.prod.pre-aeiv-<timestamp>` over `.env.prod`, `chmod 600` it, then recreate only auth-svc: `IMAGE_TAG=$(cat .deploy/last-good) REGISTRY_PREFIX=task-board docker compose -p task-board-prod --env-file .env --env-file .env.prod -f docker-compose.prod.yml $(for s in $(cat .deploy/rust-active); do echo -f docker-compose.rust.d/$s.yml; done) up -d --no-build --no-deps auth-svc`. This returns the earlier non-working state (webhook 503). `chmod 664 .env.prod` would restore the old mode (not recommended).

### Last verified (this section)

2026-12-08 ~12:00-13:10 UTC by the three sessions named above (BlissWork items VERIFIED on the BlissWork VM; AEIV items AEIV-reported); 2026-12-09 the shipped `infra/systemd` units' `snap.docker.dockerd.service` references were re-counted by grep. Nothing was run for the 2026-12-09 consolidation.

## Production-state record, 2026-12-07: subscription operability audit

**Audience:** whoever activates subscriptions or answers for their state. **What this is:** a dated record of one read-only audit (2026-12-07 ~04:50 UTC, host `Blisswork-prod`, repo `aa98ba6f`), kept for the facts it established and how they were established. It is **not** the current state: where "Connectivity audit ... (2026-12-08)" above disagrees (AEIV secrets now configured, running image now `e280d680`, AEIV routes now live), the 2026-12-08 section wins. Everything below that no later section re-checked is **Unknown today** (this record was not re-verified on 2026-12-30). Labels: **FACT** observed in production or source on 2026-12-07; **INFER** reasoned; **UNVERIFIED** not established.

**Method (read-only):** SELECT-only SQL (`default_transaction_read_only=on`); `docker exec` of read-only Python/`env` **name** listings; `docker cp` of the running image's code to a scratch directory; `docker logs`; `systemctl list-*`. Tests ran only in the disposable network-isolated sandbox (`tools/dev/python-svc-sandbox.sh`). No secret value was printed or stored; no timer, container, migration, subscription state, commit, push or deploy was touched.

### Running image versus source (2026-12-07, image `3d28c0ce` built 2026-11-25)

FACT (files extracted from the running container and compared with `git diff 3d28c0ce HEAD`): production ran **older code on a newer schema** (authdb already at 0040-0043 from the rolled-back 2026-12-05 deploy).

| Capability | Running image `3d28c0ce` | Repo HEAD then |
|---|---|---|
| Payment-evidence rule (`snapshot_rules.py`, migration 0041 logic) | absent | present |
| Deletion executor (`billing/deletion.py`, `jobs/billing_deletion.py`) | absent | present |
| Backup verification gate (`backup_verification.py`) | absent | present |
| AEIV deletion notice (`aeiv_deletion_notice.py`) | absent | present |
| Redis suspension flag follows the clock | no: stored status only (`authz_publish.py`) | yes: stored status OR clock |
| Renewal reminder | 7 days | 3 days (approved rule) |
| Donation hand-over code | present (`billing_donation.py`) | removed |
| Expiry (48 h), deletion (7 d), trial (7 d) values | same | same |

Superseded: by 2026-12-08 the running image `e280d680` matched the checkout by file hash (above).

### AEIV credentials: every source searched (2026-12-07; superseded by the 2026-12-08 configuration)

The only mechanism is the environment variables `AEIV_EVENT_SECRETS` (events AEIV signs) and `AEIV_API_SECRETS` (hand-over tokens and pull calls): `config.py` `aeiv_event_secrets`/`aeiv_api_secrets`, `env_file=None`, no `_FILE` variant, no Docker secrets (the node is not a swarm manager), no `/run/secrets`. Searched: running container environment (names), `.env.prod` (names only; `AEIV_BILLING_ORIGIN` and `AEIV_BILLING_PAGE_URL` present, the two secret variables not in the file at all), `docker-compose.prod.yml`, auth-svc mounts (`./keys` read-only holds the JWT pair only, plus the DB CA), other compose files, host `/etc/blisswork`, `/run/secrets`, `/opt/blisswork` (absent). Inside both replicas the application's own parser reported `event secrets parsed: 0`, `api secrets parsed: 0`, `aeiv_client.is_configured(): False`. **Consequences then:** webhook `POST /v1/integrations/aeiv/billing/webhook` (Caddy `@aeivwebhook` route present) logged `aeiv_event_secrets_missing` and answered **503** `unavailable`, nothing stored; `POST /auth/billing/handover` answered **503** `BILLING_NOT_CONFIGURED`; pull/refresh `not_configured`; deletion gate 2 would block with `aeiv_credentials_missing`. Evidence of past activity: 0 rows in `billing_events`, `subscription_payments`, `billing_handover_tokens`, `billing_feed_checkpoints`, `billing_feed_replay`; 0 AEIV log lines in either replica; 0 edge hits on the webhook path in 7 days. **No AEIV event, payment or hand-over had ever reached this production.**

### Contract-behaviour checks (HEAD code, sandbox, 2026-12-07)

About 350 tests across 16 files (pytest printed progress dots only, no totals line); all passed except 2: `test_org_lifecycle_purge_race.py::test_request_delete_still_works_when_nothing_races_it` and `::test_cancel_delete_still_works_when_nothing_races_it` (`CryptoError: cryptor not initialized` in test setup; later shown to fail only when run alone: pass in the full run; INFER harness initialisation, UNVERIFIED whether sandbox-only).

| Question | Result | Test evidence |
|---|---|---|
| Event signature verified correctly | yes: HMAC-SHA256 over `t.raw_body`, `kid` lookup, +/-300 s, constant-time compare, malformed headers cannot raise | `test_bad_signatures_get_401_and_store_nothing` |
| Payment confirmations persisted | yes: stored first (`INSERT ... ON CONFLICT DO NOTHING`), then processed; store failure 503 so AEIV retries; processing failure 200 and the worker retries | `test_store_failure_answers_503_but_processing_failure_answers_200` |
| Failed events retried | yes, by `billing_sync` step 2 with back-off | `test_missed_webhooks_are_recovered_through_the_event_feed` |
| Duplicates idempotent | yes: event id, `(subscription, payment_reference)` unique key, version ordering | `test_duplicate_event_is_a_noop_200`, `test_the_same_payment_delivered_under_a_new_event_id_is_recorded_once` |
| Activation after confirmation | yes (monthly/annual; seats from the verified snapshot) | `test_a_valid_signed_payment_confirmation_activates_and_records_the_payment`, `test_annual_confirmation_sets_a_year_and_the_seat_count` |
| Unpaid/unverified grants nothing | yes, HEAD only | `test_grants_access_without_payment_evidence_grants_nothing` |

HEAD passed its own contract tests but had never run against a real AEIV delivery in this production, and the running image then lacked the payment-evidence rule.

### Lifecycle automation: what runs, what is installed (2026-12-07; install state Unknown today)

| Job | Designed as | Installed then? |
|---|---|---|
| billing-sync (15 min: inbox retry, AEIV pull, lifecycle tick, flags) | host timer `blisswork-billing-sync.timer` -> `scripts/billing-sync.sh` -> `docker exec <auth-svc> python -m app.jobs.billing_sync` | **No** |
| billing-deletion | script only (`scripts/billing-deletion.sh`, "NOT installed by anything"); **no systemd unit exists for it** (`ls infra/systemd`, re-confirmed 2026-12-30) | **No** (and the code was absent from the running image) |
| org-purge (daily 05:00 UTC) | `blisswork-org-purge.timer` -> `scripts/purge-orgs.sh` | **No** |
| nightly backup 02:30, restore-test 03:30, offsite | `blisswork-backup.timer`, `blisswork-restore-test.timer` | **No** |

FACT for "no": `systemctl list-unit-files` showed only `blisswork-vm-memory.{service,timer}`; `systemctl list-timers --all` (21 timers) had no billing, purge or backup entry; user crontab empty; `/etc/cron.d`, `cron.daily`, `cron.hourly` only OS entries; no scheduler container among 31; `journalctl -u 'blisswork-*'` only vm-memory. UNVERIFIED: root's crontab (permission denied; sudo not used). **No in-app scheduler:** `app/main.py` starts exactly two background tasks (`authz_publisher.run`, `audit_archive.run`; re-confirmed 2026-12-30); the publisher runs about every 20 s but in the then-live image republished only the *stored* status, which nothing updated. Properties verified in the sandbox (not exercised in production because nothing ran): failures logged and the unit turns red (`test_a_failing_tick_is_recorded_and_exits_nonzero`); missed runs recovered (`Persistent=true`, status derived from facts + clock; `test_a_run_that_was_missed_is_fully_recovered_by_the_next_one`); concurrent runs refused by `pg_try_advisory_lock` and a crashed run marked `abandoned`; idempotent repeat; health `python -m app.jobs.billing_sync --check` (exit 0 iff a tick completed within 45 min).

**Host defects that would break the documented install on this host (FACT 2026-12-07; the shipped units are unchanged on 2026-12-30):** all unit templates hard-code `/home/ubuntu/BlissWork/Bliss-Work`, `/home/ubuntu/bliss-backup-key.txt` and `Requires=snap.docker.dockerd.service`; this host's user is `blisswork`, the repo is `/home/blisswork/projects/Bliss-Work/Bliss-Work`, Docker is the apt `docker.service`. Following the README (`sudo cp infra/systemd/blisswork-billing-sync.*`) would install units that fail. Only the backup timers have a renderer (`infra/systemd/install-backup-timers.sh`, which states this problem); `install-reconcile-timers.sh` rewrites the checkout path but not the `snap` dependency. `scripts/billing-sync.sh` finds auth-svc by compose labels and works here; `compose ps` in `compose-job.sh` (used by `purge-orgs.sh`, `billing-deletion.sh`) also works. The units also expect `BACKUP_DIR=/var/backups/blisswork`, `/etc/blisswork/backup-signing/manifest-ed25519.pem`, `/etc/blisswork/backup.key` (all missing then).

### The expired-trial organisation (2026-12-07; current state Unknown, re-check before any action)

Facts: org `01a21c8e...` stored `TRIAL_ACTIVE`, plan `trial`, `trial_ends_at` 2026-12-04 10:30:08 UTC, no subscription, no complimentary grant, 1 user (the `org_admin`, no members). The live resolver computed `SUSPENDED`, `access=False` since 2026-12-06 10:30:08, `delete_at` 2026-12-11 10:30:08 (the 2026-12-08 section recomputed the same dates). No Redis `orgsusp:*` keys (scanned through auth-svc's own connection; `authz:ready` present); no `subscription_transitions`; 0 `billing_notifications`, 0 `billing.notice` events ever (the outbox had 86,310 rows, none billing notices). The other org: `ACTIVE`, complimentary annual grant to 2027-11-23, 8 active users, computed `ACTIVE`, consistent.

| Layer | Said (2026-12-07) | Why |
|---|---|---|
| Stored status | TRIAL_ACTIVE | nothing writes it (no billing-sync) |
| Calculated entitlement / `GET /auth/billing/status` | SUSPENDED / no access | pure resolver over facts + clock, per request |
| Redis flag, hence the shared guard in every service, ws-gateway and the suspended-org middleware | **not blocked** | the then-live publisher flagged only stored `SUSPENDED/DELETION_PENDING/DELETED` |
| New sessions / refresh | blocked for non-admins by a clock check (`service.org_subscription_blocks`), but this org has no non-admin; **admins are exempt by design** (they must reach the subscription page) | design |
| Actual access (INFER; no authenticated request was made) | full access for its admin on every service | flag absent, admin exempt, no confinement middleware |
| Can the admin pay? | **No** | hand-over 503 (no AEIV secrets) |
| Expiry notices | none sent (trial-final-day, trial-expired) | notices fire only inside `lifecycle.recompute`, called only by billing-sync and event application |

Enforcement notes: per-request enforcement beyond the two session-creation checks and the `/auth/billing/status` read is the Redis flag. The infra README's claim "entitlement is still correct (it is derived on read)" was **inaccurate for enforcement** in the live image. Access tokens live 300 s, flags have a 10 min TTL, and the guard **fails open** if Redis is unavailable (`authz_version.org_suspended`), so a flagged org can keep a valid token for up to 5 minutes; client caches (`useSubscription`) are display only. Desktop, mobile and web share `packages/app`/`packages/shared`; enforcement is entirely server-side (no client `ORG_SUSPENDED` interceptor), so there is no client-specific bypass (UNVERIFIED by a live client). **What happens when anything first starts the lifecycle** (INFER from `scheduler._one`, `lifecycle.recompute`): with AEIV unconfigured the scheduler skips its "ask AEIV first" safety (`ask_aeiv=False`), so the first billing-sync tick moves the org to `SUSPENDED`, sends the trial-expired and suspended notices and creates a deletion job (which the then-live image could not execute); the same happens within about 20 s of deploying HEAD's auth-svc. Notification delivery after generation (auth.events -> notification-svc/email-worker) was not tested.

### Deletion safety in production (2026-12-07)

* The running image had **no billing-driven deletion code**; `organization_deletion_jobs` was written by `lifecycle._sync_deletion_job` but nothing there read it; `jobs/purge_orgs.py` handles only user-requested deletions (`orgs.delete_requested_at`) and was unscheduled; 0 deletion requests, 0 deleted orgs, 0 jobs. **Premature or unverified deletion could not occur then (safe by absence).** The four gates in "Permanent deletion: the four fail-closed gates" were verified by reading `deletion.py` and by the sandbox tests (all `test_aeiv_deletion*`, `test_deletion_safety*`, about 30 tests covering each block reason). The never-paid expired trial org is excluded from that path altogether (`SKIPPED:trial_only_organisation`).
* **`billingdb` in the deletion backup set** (`REQUIRED_DATABASES`) is analysed as an obsolete coupling (nothing in it is destroyed or needed to recover an organisation; a failed billingdb dump would block every deletion): see [BILLING_SVC_DECOMMISSIONING_REPORT.md](BILLING_SVC_DECOMMISSIONING_REPORT.md) section 16.1; not changed.
* **Backup status (FACT 2026-12-07):** no backup timer, restore-test timer, signing key (`/etc/blisswork/backup-signing` absent), encryption key (`/etc/blisswork/backup.key`, `/home/ubuntu/bliss-backup-key.txt` absent), no `BACKUP_DIR` in `.env.prod`, no `/backups` mount in the running auth-svc. `/var/backups/blisswork` existed (root:root 0700, created 2026-10-27, directory mtime unchanged; contents unreadable without sudo, UNVERIFIED). The only database dumps found: a one-off `~/rnr-backups/dst-20261125T094737Z/*.dump` (2026-11-25, all nine DBs), not in the signed-manifest format and unable to satisfy the verifier. `./keys/backup-manifest-ed25519.pub.pem` (referenced by compose) did not exist. INFER (UNVERIFIED if another mechanism exists off-host, e.g. hypervisor snapshots): **production had no scheduled backups at all**, a platform-wide gap beyond subscriptions.

### Recovery order (plan recorded 2026-12-07; nothing executed; see also "Activation procedure")

Steps 1-2 must precede any timer: the first tick suspends the expired trial org, whose admin then cannot pay.

| # | Component | Required |
|---|---|---|
| 0 | **Owner decisions** | (a) the expired trial organisation: allow time/convert, grant a complimentary period, or accept suspension (policy suspension had already been exceeded by a day); (b) the code that must run is HEAD or newer, not `3d28c0ce` |
| 1 | **AEIV credentials** | from AEIV: event-signing secrets (`kid:secret`, >= 32 chars each) and API secrets; register `https://app.blissworknetwork.com/api/v1/integrations/aeiv/billing/webhook` at AEIV; set `BLISSWORK_APP_URL`; put them in `.env.prod` as `AEIV_EVENT_SECRETS`, `AEIV_API_SECRETS` (the only supported mechanism); recreate auth-svc; verify `aeiv_client.is_configured()` and a signed test event from AEIV. Never log values. *(done 2026-12-08 on the BlissWork side; AEIV-originated proof still open)* |
| 2 | **Deploy HEAD auth-svc** (the pending release, after approval) | brings payment evidence, clock-aware flags, 3-day reminder, deletion code; consequence: the expired org is flagged within about 20 s; do after 0(a) |
| 3 | **billing-sync timer** | rendered unit with this host's paths: `User/WorkingDirectory=/home/blisswork/projects/Bliss-Work/Bliss-Work`, `Requires=docker.service` (not snap), `ExecStart=.../scripts/billing-sync.sh`, `OnCalendar=*:00/15 UTC`, `Persistent=true`, `TimeoutStartSec=600`; needs the docker group (blisswork is a member), healthy auth-svc, the DB advisory lock; first run: check `billing_sync_runs` |
| 4 | **Monitoring** | Prometheus, Alertmanager and Pushgateway were **not running** (no containers); `billing_sync.yml`, `billing_deletion.yml`, `backup.yml` cannot fire; interim: `--check` plus `journalctl -u blisswork-billing-sync` from a cron/uptime check |
| 5 | **Backups** (also needed for 6-7) | `/etc/blisswork/backup.key` (root 0600, copy off-host), Ed25519 manifest signing key (private, root) and its public half at `./keys/backup-manifest-ed25519.pub.pem`, `BACKUP_DIR`, `BACKUP_READ_GID` group for auth-svc, off-site target; install via `infra/systemd/install-backup-timers.sh` (dry run first); the compose bind mount of `/backups` into auth-svc; run one backup and one restore-test manually and verify evidence before 6 |
| 6 | **org-purge timer** | rendered like 3 with `ExecStart=.../scripts/purge-orgs.sh`, 05:00 UTC, strictly after the 02:30 backup (user-requested deletions never complete without it; 0 pending then) |
| 7 | **billing-deletion** | a rendered unit does not exist; write one only after 1, 2, 5 are proven; keep `BILLING_DELETION_EXECUTE` off until dry runs report `would_delete` only for intended orgs, for several nights |
| 8 | **Related timers listed as not installed** | `blisswork-redact-expired-secrets` (billing notices carry recipient emails), `prune-event-tables`, `refresh-token-prune`, `restore-test` (per `infra/systemd/README.md`) |

Rollback of any timer: `systemctl disable --now <timer>`; stored status goes stale and nothing is lost.

### Risks and verdict at 2026-12-07

| Severity | Risk |
|---|---|
| Critical | No automated backups or restore tests (platform-wide) |
| High | No customer could subscribe or pay: AEIV not configured (revenue and the only route out of a lapsed trial) |
| High | Lifecycle never ran: the expired trial org kept full access, no notices; a policy bypass that grows with every org whose trial ends |
| High | Deploying HEAD auth-svc would instantly flag the expired trial org with no way to pay (needs recovery step 0 first) |
| Medium | Running code older than the schema and than the audited source (the "derived on read" claim false for enforcement) |
| Medium | Repo systemd templates cannot be installed as written on this host (paths, snap Docker) |
| Medium | No monitoring stack: all billing/backup alert rules inert |
| Medium | org-purge unscheduled |
| Low | `billingdb` backup requirement is an obsolete coupling that can falsely block deletion |
| Low | 2 sandbox tests fail on cryptor initialisation (harness) |

Verdicts then: AEIV integration **NOT OPERATIONAL**; lifecycle scheduler **NOT RUNNING** (`billing_sync_runs` 0); expiry notifications **none sent**; suspension designed and tested but **not enforced in production**; deletion pipeline not running (safe by absence); backup verification **NOT OPERATIONAL**; **release-readiness NOT READY** for the subscription system as an operating production feature (promoting HEAD alone would change behaviour, suspension taking effect, without giving users a way to pay). The billing 0014 fix (`aa98ba6f`) is independent and does not activate subscriptions. **Not verified:** an authenticated end-to-end request as the expired org's admin (would create a session); AEIV-side registration; notice delivery after generation; root crontab and `/var/backups/blisswork` contents; Rust auth-svc (blocked from deployment by the Makefile guard); live `.env.prod` values (names and set/empty presence only).

## Production-state record, 2026-12-07: AEIV and Razorpay configuration reconciliation

**Audience:** whoever must explain why subscriptions did not work on 2026-12-07 and which credentials exist where. **What this is:** a dated read-only reconciliation of the "Friday 2026-12-04" configuration work against production. Secret values were never printed or stored: variables were compared by **name, set/empty state and value equality (hash compare, nothing shown)**; transcripts were scanned with masking; public AEIV URLs were probed with unauthenticated GETs (status code and content type only). Superseded in part by "Connectivity audit, credential setup and verification request (2026-12-08)" (AEIV secrets then configured; AEIV routes then live).

**Bottom line (2026-12-07).** (1) Friday did configure things and part of it reached production: the non-secret settings `BLISSWORK_APP_URL`, `AEIV_BILLING_ORIGIN`, `AEIV_BILLING_PAGE_URL` were written to `.env.prod` on 2026-12-04 at 07:56:56 UTC and were inside the running auth-svc containers; BlissWork's own Razorpay key id/secret/webhook secret were in `.env.prod` that day (at least from 05:52 UTC) but were **deleted again on 2026-12-05 at about 07:00 UTC** and in no running container. (2) The two AEIV authentication secrets were never configured anywhere on the VM: the Friday edit's own comment says they were deliberately not set because the AEIV contract/base URL was unconfirmed. (3) Even with the secrets the flow could not complete: AEIV's *production* site did not serve the integration endpoints (HTML 404 on the pull API, no hand-over/`manage` route); AEIV's implementation sat on an uncommitted feature branch. (4) The flow stopped at its very first BlissWork hop, the Subscribe button (`POST /auth/billing/handover` 503, `AEIV_API_SECRETS` empty).

### What was configured on Friday and whether it reached production

Reconstructed from dated `.env.prod` backups left by the sessions (file mtimes, `cp -p` preserved) and masked transcripts.

| Time (UTC) | Event | Evidence |
|---|---|---|
| Fri 12-04 <= 05:52:48 | `.env.prod` already held `RAZORPAY_KEY_ID` (a `rzp_live_` key), `RAZORPAY_KEY_SECRET`, `RAZORPAY_WEBHOOK_SECRET`, plus a pasted block (`DATABASE_URL` empty, `PUBLIC_BASE_URL` pointing at a localhost billing path, `PAYMENTS_ENABLED=true`, `ENABLE_HSTS` stored as `NABLE_HSTS`); its comments read like another application's env (`/payments/*`, "Standard Checkout") | backup `~/backups/payment-config-2026-12-04/env.prod.before` (mtime 05:52:48) |
| Fri 12-04 05:56-07:07 | audits recorded: Razorpay keys present, webhook secret in the file but **absent from the containers** (added after they started), `AEIV_EVENT_SECRETS` unset | session `3dfc85b7` |
| **Fri 12-04 07:56:56** | the "payment-config" session appended exactly three lines (`BLISSWORK_APP_URL=https://app.blissworknetwork.com`, `AEIV_BILLING_ORIGIN=https://aeivinternational.com`, `AEIV_BILLING_PAGE_URL=https://aeivinternational.com/billing/blisswork`) with a comment that `AEIV_API_SECRETS`, `AEIV_EVENT_SECRETS` and `AEIV_API_BASE` are deliberately NOT set (contract/base URL unconfirmed) | transcript `1709f210`; name-diff of two snapshots: +3 names, no value changes |
| Fri 12-04 | no git commit on Friday; no deploy or restart (containers were created 12-05) | `git log`; `docker inspect` |
| **Sat 12-05 ~07:00:20** | one contiguous 19-line block (lines 58-76) **deleted** from `.env.prod`: Razorpay comments, the three `RAZORPAY_*` entries, `DATABASE_URL`, the localhost `PUBLIC_BASE_URL`, `PAYMENTS_ENABLED`, the mistyped HSTS line. No session transcript performs that deletion (only a `sed` at 06:59 changed `PUBLIC_BASE_URL`), so INFER: a manual editor change in the same minutes as the donation-removal work | snapshot diff |
| Sat 12-05 07:01/07:04 | `PUBLIC_BASE_URL=https://app.blissworknetwork.com` and `DEPLOY_PUBLIC_IPS` re-added; last write 07:04:25 | transcripts |
| Sat 12-05 07:21 | `make prod-deploy` recreated auth-svc, billing-svc and the rest **after** the last `.env.prod` write; the deploy then rolled back to `3d28c0ce` with the same `.env.prod` | container `Created` 07:21:10 |

Reached production: the three non-secret AEIV settings **yes** (both replicas; `AEIV_API_BASE` unset, so the code default `https://aeivinternational.com/billing/api/integrations/blisswork` applied); the Razorpay credentials **no** (removed before the recreate; billing-svc had no `RAZORPAY_*` variable); AEIV event/API secrets **never**.

### The four credentials, separated (2026-12-07)

| | Credential | Needed for | Stored then | In running containers? |
|---|---|---|---|---|
| A | Razorpay **Key ID + Key Secret** (BlissWork's own; `rzp_live_`) | only the removed donation flow; **not used by subscriptions** (AEIV owns Razorpay there) | not in the live `.env.prod`; in plaintext in three owner-only (0600) backup copies: `~/backups/payment-config-2026-12-04/env.prod.before`, `~/backups/capacity-limits-2026-12-05/env.prod.before`, `~/env-backups/.env.prod.bak-pre-publicbaseurl-20261205` (same values in all three); an older different pair in `~/rnr-backups/env.prod.before-extmail.101833` (2026-11-12) | no |
| B | Razorpay **Webhook Secret** (BlissWork's own) | only for BlissWork verifying a Razorpay webhook it receives directly; by design BlissWork has **no** Razorpay webhook receiver (the account's single registered webhook is AEIV's `https://aeivinternational.com/billing/api/webhooks/razorpay`; the legacy direct receiver is off and Caddy 404s it) | same three backups | no |
| C | **AEIV -> BlissWork event secret** (`AEIV_EVENT_SECRETS`, `kid:secret`, >= 32 chars; AEIV name `AEIV_TO_BLISSWORK_SECRETS`) | HMAC verification of the webhook | nowhere on the VM | no (parsed 0 in both replicas) |
| D | **BlissWork -> AEIV API secret** (`AEIV_API_SECRETS`; AEIV name `BLISSWORK_TO_AEIV_SECRETS`) | signs the hand-over token and every pull call | nowhere on the VM | no (parsed 0) |

A and B authenticate BlissWork *to Razorpay* and are unrelated to subscriptions; C and D are the AEIV<->BlissWork pair with different signing schemes. Having A and B on Friday supplied neither C nor D. C and D searches that came up empty (so the answer was not "stored elsewhere on the VM"): all five dated `.env.prod` snapshots, running containers' environment (both replicas and `docker inspect` Config.Env), `docker-compose.prod.yml` (only `env_file` is `.env.prod`; no `secrets:`; no `*_FILE`), auth-svc mounts, host `/etc`, `/opt`, `/srv`, `/run/secrets`, every dotenv under `/home/blisswork`, shell history. The application reads the AEIV secrets **only** from environment variables, so a mounted file would not be read anyway.

**Why auth-svc reported zero secrets (hypotheses answered):** not another service (only auth-svc consumes them; no container had either variable); not stale containers (auth-svc was recreated 12-05 07:21 after the last write 07:04, and the Friday non-secret values were inside it); not the wrong env file (compose labels name this checkout's `.env`/`.env.prod`); not mounted files; names matched for the variables set on Friday (AEIV's names map 1:1 to ours); the audit's assumption of an HMAC `kid:secret` pair per direction matched code and the AEIV-reported contract. **A second `.env.prod` in `~/projects/Bliss-Work-remediation/Bliss-Work/` with non-empty AEIV secret entries was NOT production and not real credentials** (an agent created it on 12-05 07:37 with `cp .env.prod.example .env.prod` for an isolated compose validation: `PUBLIC_BASE_URL=https://app.example.com`, different DB passwords and internal token); another session deleted it on 12-07 04:31. Do not treat any such file as a source of real secrets.

### The payment flow hop by hop on 2026-12-07 (where it stopped)

`Razorpay -> AEIV webhook -> AEIV payment verification -> authenticated AEIV notification -> BlissWork auth-svc -> activation`, preceded by the BlissWork hand-over.

| # | Hop | State on 2026-12-07 |
|---|---|---|
| 0 | BlissWork hand-over (`POST /auth/billing/handover`) | **STOPPED HERE:** 503 `billing is not configured on this server` (`AEIV_API_SECRETS` empty) *(resolved 2026-12-08)* |
| 1 | AEIV honours the signed hand-over (pricing page binding, `manage`, checkout) | **not implemented on AEIV production** then: `/billing/blisswork` 200 but "binding: undefined"; `/billing/blisswork/manage` 404; `/billing/api/integrations/blisswork/session` 404 (HTML) *(AEIV reported the routes live on 2026-12-08 after enabling `BLISSWORK_INTEGRATION_ENABLED`)* |
| 2 | Razorpay -> AEIV shared webhook `/billing/api/webhooks/razorpay` | route exists (GET 405; AEIV `/billing/api/payments/razorpay/subscription` and `/verify` also 405). Whether Razorpay has it registered, and with which secret: **UNVERIFIED** (dashboard only) |
| 3 | AEIV payment verification | AEIV's code; **UNVERIFIED** from here |
| 4 | AEIV signs and sends a notification | **could not happen** then: AEIV production ran commit `0d49d21`; the BlissWork integration lived on branch `feat/blisswork-billing-donations` @ `71a7736` in `/home/Sid/AE4-WEB`, uncommitted and not deployed, no staging; the pull routes returned HTML 404. AEIV also needs `BLISSWORK_WEBHOOK_URL`, its signing secret and `BLISSWORK_INTEGRATION_ENABLED`: UNVERIFIED then |
| 5 | Reverse proxy -> BlissWork | **works:** live Caddy had `@aeivwebhook` with the 1 MB cap, rewritten to auth-svc; no hit had ever arrived (0 in 7 days; no AEIV log line) |
| 6 | auth-svc authenticates the event | would answer **503** (`aeiv_event_secrets_missing`, fail-closed); AEIV retries 11 times over about 4 days then parks; a wrong secret gives 401, which AEIV **parks immediately** |
| 7-8 | Persist/retry/idempotency; activation | correct in code and tests; never exercised in production; the then-running image lacked the payment-evidence rule |

**Exact point of failure then:** hop 0 on the BlissWork side, with independent blockers at hops 1 and 4 on the AEIV side: fixing only BlissWork's secrets would have moved the failure to AEIV's missing endpoints.

### Items still relevant and open (carried; see "Open items and owner decisions (2026-12-08)" for the later state)

* **AEIV webhook registration active?** UNVERIFIED. Two registrations matter and neither is visible from BlissWork: Razorpay's registration of AEIV's shared webhook URL (dashboard) and AEIV's registration of BlissWork's URL (`BLISSWORK_WEBHOOK_URL`). BlissWork's own receiver route is live and reachable at the edge.
* **Minimum corrective action recorded 2026-12-07:** requesting Razorpay credentials again is **not needed** (A and B exist but are irrelevant to subscriptions). Owner + AEIV: (a) AEIV deploys the integration branch (or confirms the live URL contract and environment); (b) the two secret sets (C, D) generated and exchanged out of band as `kid:secret`, >= 32 chars, matching key ids both sides; (c) AEIV registers `https://app.blissworknetwork.com/api/v1/integrations/aeiv/billing/webhook` as `BLISSWORK_WEBHOOK_URL`, enables the integration, and its return-URL allow-list includes `https://app.blissworknetwork.com/app/settings/billing?billing=return`. BlissWork, after the owner's go-ahead: add `AEIV_EVENT_SECRETS` and `AEIV_API_SECRETS` to `.env.prod` (names exactly as in code), recreate auth-svc only, check `aeiv_client.is_configured()` and a signed test event from AEIV in a non-production environment first; install the billing-sync timer **after** these exist (the first tick suspends the expired trial org); set `AEIV_API_BASE` only if AEIV's real base differs from the default.
* **Side finding, owner decision open: a live Razorpay secret sits in three plaintext backups** (paths in credential A; 0600, owner only). Nothing needs them since the donation feature was removed. The owner decides whether to keep or destroy those copies and whether to rotate the key (no sign it was printed anywhere; the audit sessions masked it). Not touched. The 12-05 deletion removed the only copy from the live file; if the donation flow were ever wanted again, the values are recoverable from those backups.
* Unreachable from BlissWork's VM: the AEIV VM and environment (no SSH alias; `/home/Sid` absent), Razorpay's dashboard, AEIV's feature-branch code.

## Blockers and open items

**Credentials / secrets (Blocked on owner + AEIV; state as of 2026-12-04/07. Both secret sets were configured in `.env.prod` and parsed by both replicas on 2026-12-08: see "Connectivity audit, credential setup and verification request (2026-12-08)"; AEIV-originated proof is still open):** `AEIV_EVENT_SECRETS`, `AEIV_API_SECRETS` not in prod then; exchange both secret sets out of band; set in auth-svc only; `AEIV_API_BASE` deliberately not set (unconfirmed live); register the webhook URL (`${BLISSWORK_APP_URL}/api/v1/integrations/aeiv/billing/webhook`) with AEIV.
**AEIV-side (Blocked, nothing BlissWork can fix):**
1. Honour the signed `?session=` hand-over and **bind the purchase to `org_id`** (public checkout shows no binding, so AEIV cannot know which organization paid). Critical.
2. Implement `/billing/blisswork/manage` (404 today).
3. Implement `GET /subscriptions/{org_ref}`, `GET /events`, `POST /organizations/{org_ref}/deleted` under `AEIV_API_BASE` (observed 404).
4. Confirm payloads: `status` vocabulary, `grants_access`, `payment.reference` on activated/renewed, SKU/plan/period fields. If `payment.reference` is absent, subscriptions never activate; do not set `AEIV_REQUIRE_PAYMENT_EVIDENCE=false` (weaker: relies on `grants_access`+status) without AEIV confirmation and an owner decision.
5. Acknowledge unknown Razorpay orders with 2xx on the shared webhook (done: `ignored / unknown order`).
6. Validate `return_url` against its allowlist.
7. Supply `contract.md`, `test-vectors.json` and a non-production environment (Razorpay test mode), then run AEIV's 11 handoff tests (0 of 11 run) and decide the open contract items U-1..U-7 and the deviations in "AEIV-side implementation and contract reconciliation" (halted event, immediate cancel flag, complimentary representation, plan/seat changes).
**Hosts/release:** no non-prod build host; working tree not release-clean; images `3d28c0ce` must be replaced by one clean-tree build; containers must be recreated to read `.env.prod`; migrations in the tree and unapplied per the audit: auth 0041 (+0039/0040), **0042** (deletion notices) and 0043 (donation-schema removal; refuses while unarchived donation rows exist), billing 0012/0013 (historical donation tables) and **0014_remove_donation_schema** (present in the tree 2026-12-05; the earlier statement "no further billing migration, 0014 was deleted unreleased" is stale: see [DONATIONS.md](DONATIONS.md) and the donation archival tooling before applying); auth-svc and billing-svc are not rebuildable from the dirty tree (memory note: no build host).

**Deployment readiness verdict (2026-12-04, latest source update): NOT READY for production; eligible for staging verification only with the deletion executor disabled.** Nothing was deployed, installed, enabled, committed or restarted. **Permanent deletion stays disabled and unscheduled until all of these are true (none is today):** (1) `backup-db.sh`/`restore-test.sh` publish signed manifests and restore evidence on the real host ([BACKUPS.md](../BACKUPS.md) "One-time provisioning", **[AUTH]**); (2) the backup directory is mounted read-only into auth-svc with `BILLING_BACKUP_MANIFEST_DIR`/`BILLING_BACKUP_MANIFEST_PUBKEY_FILE` set; (3) that wiring has been exercised against real backup artifacts in a non-production environment and a dry run reports `would_delete` for a restored copy of production data, every line reviewed by hand; (4) AEIV credentials are configured and the AEIV gate exercised against a real AEIV test environment (none exists); (5) owner decisions U-1, U-3, U-4, U-5, U-6, U-7; (6) an authorised, reviewed timer in the post-backup slot, dry-run first; (7) `billing_deletion.yml` and `backup.yml` loaded and routed by the production Prometheus. Also required: AEIV confirms `payment.reference` is the `pay_...` id, a deletion carries an incremented `version`, and period dates agree with `start + 1 calendar month/year` within 3 days (else valid purchases become `conflict`: safe, but nobody gets access); a curated commit and an image built on a non-production host; Go gateway tests and a browser/desktop check of the suspended/recovered states against staging.

**Owner decisions:** whether to require the evidence rule as read; whether the 25-35 / 350-380 day period bounds hold for AEIV; fate of the legacy INR purchase gateway; checkout-correlation approach (PAY-M1); who runs timers on this host.

### Continuation plan items still open (from the continuation report and audit sequence)
1. Obtain AEIV's signed contract/vectors and staging access; run a **non-production** end-to-end first.
2. Fix AEIV-side items above; configure secrets and webhook.
3. Split `.env.prod` per service, `chmod 600`, rotate all secrets afterwards (continuation §9.2).
4. Install the billing-sync timer with host-correct paths; start before enabling payments.
5. Apply migrations through the deployment pipeline only after AEIV is ready.
6. Add checkout correlation and the remaining data-model constraints (PAY-M1, PAY-M6).
7. Not-covered tests: `qty=0`/huge `qty`, handover `jti` correlation, real-provider contract tests; Rust ports not updated.
8. Monitor `billing_sync.yml` alert rules (present under `infra/observability`) once live.

## Verification matrix

| Claim | Method | Result |
|---|---|---|
| Signing/verification (webhook, pull, handover) | `test_aeiv_signing`, `test_aeiv_billing` | Tested vs simulator |
| Idempotency, version ordering, org isolation | integration tests above | Tested vs simulator |
| Evidence gate / pending-unpaid never grant | `test_aeiv_payment_verification` (26), `test_snapshot_rules` | Tested vs simulator |
| Resolver, seats, lifecycle, recovery window | `test_billing_state_machine`, `test_billing_seats`, `test_billing_lifecycle` | Tested vs simulator |
| Feed replay/recovery, snapshot-on-return | `test_aeiv_feed_replay`, `test_aeiv_feed_recovery`, `test_aeiv_billing` | Tested vs simulator; Redis-dependent tests not run |
| Frontend handover/Subscription page | app tests (109 passed pre-edit) | Tested (fakes) |
| Real AEIV contract | none | **Not verified**; routes appear missing |
| Razorpay/AEIV payment end-to-end | none | **Not verified** |
| Prod config/timers/data | audit read-only queries, 2026-12-04 | Snapshot as of audit; not re-checked |
| Rust parity for evidence gate | none | **Not implemented** |
| tsc/lint, browser/E2E, Go, Rust tests | not run | **Unknown** |
| Lifecycle boundaries, recovery, deletion race, executor gates, AEIV notice, post-deletion events | `tests/integration/test_subscription_lifecycle.py`, `test_deletion_safety.py`, `test_aeiv_deletion_notice.py`, `test_post_deletion_events.py`, `tests/test_backup_verification.py` etc. | Tested vs disposable Postgres/Redis + simulator (2026-12-04) |
| Deletion against real backups, a real AEIV, a real restore | none | **Not run** (no backup integration on production, no AEIV test environment) |
| Rust auth-svc deploy guard | `bash scripts/ci/check-rust-first.test.sh` | 23 passed (2026-12-04); not re-run 2026-12-05 |

### Lifecycle and deletion test evidence
All BlissWork-side, 2026-12-04, tree `Prod-Sid` @ `736ed31b` + uncommitted work; **no AEIV end-to-end evidence exists** (the AEIV side was `tests/aeiv_sim.py` and `httpx.MockTransport`). Runner: `tools/dev/python-svc-sandbox.sh auth-svc <pytest args> -o addopts=` (Python 3.13 container, Docker `--internal` network, throwaway Postgres 17 as a non-superuser RLS role with every migration applied fresh per run, Redis 7.4, repo read-only, frozen clocks).

| Run | Result |
|---|---|
| first lifecycle pass: 3 new files `-v`; all unit; all integration | 68 passed; 719 passed; 714 passed + 1 setup error (349 s). An earlier integration attempt (78 passed, 637 errors, sandbox Postgres vanished mid-run, likely a concurrent session's cleanup) was discarded and re-run |
| final, after the production-readiness remediation: all unit; all integration; 10 new/changed files `-v` | **746 passed**; **791 passed, 1 error** (428 s); **240 passed** (backup_verification 19, org_deletion_entry_points 4, expiry_and_evidence 34, deletion_safety 44, deletion_notice 13, post_deletion_events 19, lifecycle 34, interop 29, aeiv_deletion 27, billing_sync_job 17) |
| later backup-infrastructure session (reported; see BACKUPS.md) | 773 unit passed; 798 integration passed, 7 skipped, 1 pre-existing Docker-socket error; backup end-to-end self-test 45/45 on disposable infrastructure |
| mutation checks (scratch copies) | 20 failed / 73 passed (deletion re-check, seat/extension rule, evidence pattern removed); 31 failed / 49 passed (G-02 defect re-introduced, vouching default verifier, gate-4 TTL/revalidate removed, notice dropped from `purge_one`, every event for a deleted organisation "expected"). Race tests survive removal of only the job re-check (recovery cancels the job itself): two independent layers |
| `promtool check/test rules` (all rule/test files); `ruff 0.8.6`; `git diff --check`; `scripts/check-migrations.mjs` (9 directories, includes 0042); `scripts/ci/check-rust-first.sh` and `.test.sh` (23 passed) | success / clean (promtool `v2.55.1` local image, CI uses v3.0.1; ruff keeps pre-existing unused-import findings in files the work did not write); `bash -n scripts/billing-deletion.sh` ok, script never executed |

Test-function counts in the tree 2026-12-05 (nothing re-run; parametrised cases not counted): `test_subscription_lifecycle` 28, `test_deletion_safety` 23, `test_aeiv_deletion_notice` 13, `test_post_deletion_events` 9, `test_aeiv_interop` 19, `test_aeiv_deletion` 19, `test_subscription_expiry_and_evidence` 6, `test_aeiv_deleted_resolution` 4, `test_backup_verification` 32, `test_org_deletion_entry_points` 4.

Coverage idea (all ran and passed): purchase and calculated expiry (month-end, leap years); invalid-evidence, duplicate and cross-organisation activation; reminder timing; every state boundary at +/-1 s; nothing deleted before day 7, dry run deletes nothing, day-7 deletion touches only that organisation and is idempotent; stale, re-aimed, event-pending, AEIV-unreachable and trial-only jobs; payment recovery on grace day 1, 2 (last second), 3, day 7 and exactly at the deadline, and after the deletion committed (`orphaned`); row-lock race with 6 organisations in parallel; every gate-2 and backup failure mode incl. evidence that goes invalid or ages out before the purge; a failed purge rolls back purge and notice; concurrent runners delete exactly once; notice delivery signed/once/retried/alerted; 2 positive and 17 negative post-deletion event cases.

**Not run / blocked:** real AEIV interoperability (handoff tests 1-11, Razorpay test mode, a real `/deleted` call); Kafka-backed paths; `tests/integration/test_admin_success_paths.py::test_platform_breakdown_marks_android_unavailable_never_fabricates_zero` (**BLOCKED**, testcontainers needs a Docker socket the sandbox deliberately lacks; unrelated admin telemetry; identical in every run); real backup artifacts and the backup scripts (manifests in tests are fixtures); ws-gateway Go tests; web and desktop clients; Rust crates incl. `rust-services/auth-svc`; production Prometheus/Alertmanager loading and routing; a deploy-time execution of `rust_apply_args` (covered by parse-only tests, a textual CI check and inspection); migration up/down for the lifecycle (none added; 0042 up-tested by every integration run, its rollback run only by hand).

## Operational instructions

### Environment variable names (never commit values; secrets live in `.env.prod`, mode should be 600)
| Variable | Default / note |
|---|---|
| `AEIV_BILLING_ORIGIN` | `https://aeivinternational.com` (CORS/handover origin) |
| `AEIV_BILLING_PAGE_URL` | `https://aeivinternational.com/billing/blisswork` |
| `AEIV_API_BASE` | `https://aeivinternational.com/billing/api/integrations/blisswork`; unconfirmed live |
| `AEIV_EVENT_SECRETS` | `kid:secret,...`; all accepted for webhook verification (secret) |
| `AEIV_API_SECRETS` | `kid:secret,...`; first signs handover tokens and pull calls (secret) |
| `AEIV_REQUIRE_PAYMENT_EVIDENCE` | `true`; mandates `payment.reference` |
| `AEIV_PAYMENT_REFERENCE_PATTERN` | `^pay_[A-Za-z0-9]{1,60}$`; regex a `payment.reference` must fully match (AEIV must confirm its format: contract item U-2) |
| `AEIV_MAX_SEATS` | `10000` (config range 1-100000) |
| `AEIV_FEED_LOOKBACK_MINUTES` | `120` (5-10080) |
| `BILLING_DELETION_EXECUTE` (or `--execute`) | unset = dry run; `1`/`true`/`yes` enables destructive deletion |
| `BILLING_BACKUP_MANIFEST_DIR`, `BILLING_BACKUP_MANIFEST_PUBKEY_FILE` | empty/relative dir = the verifier refuses everything; compose sets `/backups` and `/keys/backup-manifest-ed25519.pub.pem` (source); the private signing key stays on the backup host |
| `BILLING_BACKUP_MAX_AGE_HOURS`, `..._RESTORE_TEST_MAX_AGE_HOURS`, `..._VERIFY_TIMEOUT_SECONDS`, `..._EVIDENCE_TTL_SECONDS` | 26, 192, 600, 300 |
| `BILLING_AEIV_NOTICE_MAX_ATTEMPTS` | 12 (1-100) then `failed_permanent` |
| `BLISSWORK_APP_URL` | public app URL for `return_url` and the webhook URL; set in prod `.env.prod` by the remediation (value not recorded here) |
| `BILLING_INTERNAL_TOKEN` | service-to-service token (secret) |
| Policy: `billing_trial_days`, `billing_trial_member_limit`, `billing_renewal_reminder_days`, `billing_recovery_hours`, `billing_deletion_days`, `billing_deletion_warning_hours` | 7, 9, 3, 48, 7, 24 |
| AEIV-side (names from the spec): `BLISSWORK_API_KEY_ID`, `BLISSWORK_API_SECRET` (sign webhooks), `BLISSWORK_PULL_KEY_ID`, `BLISSWORK_PULL_SECRET` (verify pull), `BLISSWORK_HANDOVER_KEY_ID`, `BLISSWORK_HANDOVER_SECRET` (verify tokens), `BLISSWORK_WEBHOOK_URL` (`https://api.blisswork.com/v1/integrations/aeiv/billing/webhook`), `BLISSWORK_RETURN_URL_ALLOWLIST` (must include the return URL) | AEIV configuration, not ours |

The spec's example domains (`app.blisswork.com`, `api.blisswork.com`) differ from this VM's edge, whose Caddyfile serves `app.blissworknetwork.com`. **Unresolved:** the production `BLISSWORK_APP_URL` and AEIV allowlist must match whichever host AEIV is told; do not copy the spec's hostnames blindly. Secret scope: only auth-svc needs AEIV vars (currently every service receives `.env.prod`).

Related Razorpay names (billing-svc, not AEIV): `RAZORPAY_ENABLED`, `RAZORPAY_PURCHASES_ENABLED`. Removed with the donation feature (2026-12-05): `DONATIONS_*`, `DONATION_*`, `RAZORPAY_DONATIONS_*`, `DONATIONS_AEIV_HOSTED_SYNC_ENABLED`, auth-svc `DONATIONS_ENABLED`, `DONATION_RECONCILE_*`.

### Timers and units
- `infra/systemd/blisswork-billing-sync.{service,timer}` -> `scripts/billing-sync.sh` -> `docker compose exec auth-svc python -m app.jobs.billing_sync`. Every 15 min UTC (`Persistent=true`, +2 min after boot), `TimeoutStartSec=600`, Postgres advisory lock, writes `billing_sync_runs`. **Not installed on this host. Shipped unit paths are `/home/ubuntu/BlissWork/...` and must be adapted to user `blisswork` before installing.** Without it nothing persists stored status, notices, suspension or deletion scheduling (status shown is still correct: derived on read), stuck inbox events are never retried, and missed webhooks are never recovered.
- Install (**[WRITE]**, root, owner authorisation; after path fix): `sudo cp infra/systemd/blisswork-billing-sync.* /etc/systemd/system/`; `sudo systemctl daemon-reload`; `sudo systemctl enable --now blisswork-billing-sync.timer`. Rollback **[WRITE]**: `systemctl disable --now blisswork-billing-sync.timer` (stored status goes stale; nothing lost).
- Read-only checks: `systemctl list-timers blisswork-billing-sync.timer`; `sudo journalctl -u blisswork-billing-sync.service -n 50`; health `docker exec task-board-prod-auth-svc-1 python -m app.jobs.billing_sync --check` (exit 0 iff a tick completed in the last 45 min). With no AEIV credentials the AEIV steps are reported `aeiv: not_configured` (not a failure).
- Pushgateway (job `blisswork_billing_sync`, best effort): `blisswork_billing_sync_last_tick_timestamp_seconds` (alert when `time() - x > 2700`), `..._last_run_ok`, `..._duration_seconds`, `..._updated`, `..._suspensions`, `..._errors`, `..._complimentary_protected`.
- Other units in `infra/systemd/` (`blisswork-billing-reconciliation-staging`, `install-reconcile-timers.sh` dry-run by default) belong to staging; the `blisswork-donation-*` units were removed 2026-12-05. See the systemd README.

### Reconciliation procedure
1. Normal operation: the webhook stores and applies events inline (6 s budget); the billing-sync job retries `received`/`failed` rows whose backoff elapsed, walks the feed forward from the checkpoint, replays the lookback window, runs `scheduler.tick()` and persists transitions.
2. Admin returns from AEIV: the page calls `POST /auth/billing/refresh` -> signed `GET /subscriptions/{org}` -> same validation/apply path. Query parameters on the return URL are ignored.
3. Operators: check `--check`, `billing_sync_runs` (`ok`/`degraded`/`failed`/`abandoned`), `billing_events` rows with `processing_status` `failed`/`conflict`/`orphaned`, `billing_event_stuck` log lines. A `refunded` event or any `conflict` notifies the platform owner; refund access impact is a manual decision.
4. Before first prod use: AEIV staging end-to-end -> apply migrations -> set secrets/URL -> recreate auth-svc -> install timer -> then enable (order from the audit's remediation sequence).

### Deletion executor: running, rollout order, rollback
Never without owner authorisation; nothing here has been run on production. No unit exists for the executor.
- Status (read-only): `organization_deletion_jobs` (`status`, `attempts`, `last_error`, `steps->'block'`), the alerts above, `aeiv_deletion_notices` rows with `status <> 'delivered'`.
- Dry run **[AUTH]** (deletes nothing; writes block records and pushes metrics): `bash scripts/billing-deletion.sh` (needs a running auth-svc; equals `docker compose exec -T auth-svc python -m app.jobs.billing_deletion`). Exit 0 only if nothing was blocked or failed.
- Execute **[AUTH], irreversible**: `BILLING_DELETION_EXECUTE=1 bash scripts/billing-deletion.sh` (or `--execute`), only in the 05:00 UTC slot after the 02:30 backup and after every prerequisite under Blockers. The script's header still says AEIV is asked "when configured": stale, the code blocks on missing credentials.
- Rollout order (each step separately authorised): (1) deploy the Python auth-svc image with **no deletion timer**; the startup runner applies the pending migrations (0041/0042, plus 0039/0040/0043), contrary to the readiness report's earlier "no migration is required" (written before 0041/0042); (2) observe billing-sync for several days (reminders, suspension flags, `events_attention`; `conflict`s from the stricter evidence/period checks are expected if AEIV's data disagrees); (3) **[WRITE]** install the deletion timer dry-run only, alerting on non-zero exit and `billing_deletion_failed|stuck|blocked_repeated`; (4) only after reviewing real dry-run output for a full grace cycle and confirming a backup per run, set `BILLING_DELETION_EXECUTE=1`.
- Rollback: code = redeploy the previous auth-svc image (additive migrations). `rollback/0042_aeiv_deletion_notices_down.sql` (**[WRITE]**, by hand, never by the startup runner) drops `aeiv_deletion_notices`: first confirm no undelivered rows or tell AEIV by hand. **Deletion is not reversible**: recovery is the pre-run backup via a manual, untested procedure (BACKUPS.md "Organisation-level recovery"). Disable at once by unsetting `BILLING_DELETION_EXECUTE` or stopping the timer; pending jobs stay as rows. Blocks clear on the next passing run; after AEIV outages replay events from the feed (G-13).

## Known limitations
- BlissWork's contract is unagreed; period-length bounds, status vocabulary and the payment-evidence requirement are BlissWork's reading of undocumented behaviour.
- Only simulator tests exist; no real-provider test of any kind.
- No checkout-to-payment correlation; payment history is only `last_payment_reference`, raw `billing_events` payloads, `subscription_transitions` and (new, undeployed) `subscription_payments`; no amount/currency/invoice columns on the subscription row.
- Pull responses are unsigned (TLS only).
- Webhook edge cap 1 MB returns 413 despite the "never 413" rule.
- Seat purchases (`add_seats` hand-over, `change_payment` receiver, migration 0046) were added after this document's contract sections were written, in the `aeiv-seat-*.md` documents under `docs/`; two statements here predate that work and are **superseded for seat purchase**: "AEIV has no seat-change operation" and the AEIV 1000/175 seat ceilings (AEIV-reported 2026-12-04, not re-verified). Those documents record the same two staleness findings (R-9 in `aeiv-seat-final-verification.md`). Check them before relying on §5 `subscription.updated` or the seat rows of the deviations table.
- Rust ports do not implement the evidence gate, lifecycle, executor, backup gate or deletion notice (Rust auth-svc is guarded out of `make` deploys).
- Permanent deletion is irreversible, has never run on real data, and its backup gate has no production evidence; per-organisation recovery is "restore the cluster, then extract" (only full-cluster dumps exist).
- Trial-only organisations are never erased (U-4); upgrade/downgrade/proration unsupported (U-6); late-payment `period_start` undecided (U-1); a payment delivered after the deletion committed cannot be restored.
- Access enforcement was exercised for the Python API, login, seats, flags and `/internal` only; the Go gateway and web/desktop UX for grace/suspended/recovered states are unverified.
- The shipped `blisswork-billing-sync` timer is not installed and the executor has no unit at all; `scheduler` suspends without asking AEIV when no AEIV credentials are configured.

## Related documentation
- [../STORE_PAYMENTS_COMPLIANCE.md](../STORE_PAYMENTS_COMPLIANCE.md) - Microsoft Store policy 10.8 mapping, in-app disclosure, Store-build switch, Partner Center steps and owner blockers (2026-12-23).
- [DONATIONS.md](DONATIONS.md) - donations are not supported (removal notice).
- [BILLING_SVC_DECOMMISSIONING_REPORT.md](BILLING_SVC_DECOMMISSIONING_REPORT.md) - the legacy prepaid-credit billing-svc: is-it-needed verdict, decommission record, deployment-isolation options, rollback, open owner decisions (including the obsolete `billingdb` entry in the deletion backup set).
- [../../infra/systemd/README.md](../../infra/systemd/README.md) - timer installation and the full unit list.
- [../BACKUPS.md](../BACKUPS.md) - signed backup manifests, restore evidence, the subscription-deletion backup gate runbook and organisation-level recovery.
- [../migration/rust/RUST_AUTH_SVC_GUARD.md](../migration/rust/RUST_AUTH_SVC_GUARD.md) - the three-layer guard that keeps Rust auth-svc out of deploys (independent operational control; not merged here).
- Merged from (2026-12-30): `SUBSCRIPTION_OPERATIONAL_AUDIT_2026-12-07.md` and `AEIV_FRIDAY_CONFIGURATION_RECONCILIATION_2026-12-07.md` (this directory; now the two sections "Production-state record, 2026-12-07 ..."). Recoverable with `git show 275ae9a5:Bliss-Work/docs/billing/<name>` from the outer repository root (inner-repo-relative path `docs/billing/<name>`); both were tracked.
- Merged from (third pass 2026-12-05): `BLISSWORK_SUBSCRIPTION_LIFECYCLE_SPEC.md`, `..._LIFECYCLE_IMPLEMENTATION_REPORT.md`, `..._LIFECYCLE_TEST_MATRIX.md`, `BLISSWORK_SUBSCRIPTION_PRODUCTION_REMEDIATION_REPORT.md`, `..._SECURITY_AND_DELETION_VERIFICATION.md`, `BLISSWORK_SUBSCRIPTION_TEST_EVIDENCE.md`, `..._DEPLOYMENT_READINESS.md`, `..._FINAL_GAP_REGISTER.md` (all under `BLISSWORK_REMEDIATION/AEIV/`).
- Merged from (2026-12-09): `BLISSWORK_AEIV_CONNECTIVITY_AUDIT.md`, `BLISSWORK_AEIV_IMPLEMENTATION_REPORT.md`, `AEIV_BLISSWORK_IMPLEMENTATION_REPORT.md`, `BLISSWORK_TO_AEIV_VERIFICATION_REQUEST.md` (untracked repo-root reports of 2026-12-08; now the section "Connectivity audit, credential setup and verification request (2026-12-08)").
- Merged from (earlier): `AEIV_SUBSCRIPTION_INTEGRATION_CONTRACT_SPEC.md`, `BLISSWORK_PAYMENT_INTEGRATION_AUDIT.md`, `BLISSWORK_PAYMENT_INTEGRATION_REMEDIATION_REPORT.md`, `BLISSWORK_SUBSCRIPTION_INTEGRATION_CONTINUATION_REPORT.md`; second pass 2026-12-05: repo-root `contract.md` (duplicate of the contract spec), AEIV's `handoff.md` and `remediation.md`, `BLISSWORK_AEIV_CONTRACT_AMBIGUITY_REGISTER.md`, `BLISSWORK_AEIV_CONTRACT_AMENDMENT.md`, `BLISSWORK_AEIV_FINAL_CONTRACT_RECONCILIATION.md`, `BLISSWORK_AEIV_HANDOFF_TEST_CROSSWALK.md`, `BLISSWORK_AEIV_INTEROPERABILITY_TEST_MATRIX.md`, `BLISSWORK_AEIV_RECEIVER_REMEDIATION_REPORT.md`.

## Last verified
2026-12-30 (documentation consolidation, read/grep only, nothing built or run): added the two "Production-state record, 2026-12-07" sections; re-checked in the tree that `config.py` declares `aeiv_event_secrets`/`aeiv_api_secrets`, `app/main.py` starts only `authz_publisher.run` and `audit_archive.run` as background tasks, `infra/systemd/` has a billing-sync, org-purge, backup and restore-test unit but **no billing-deletion unit**, 12 `.service` files still reference `snap.docker.dockerd.service` and `/home/ubuntu` paths, `scripts/billing-deletion.sh`/`billing-sync.sh`/`purge-orgs.sh` and `infra/systemd/install-backup-timers.sh` exist, and the billing-svc decommission is committed (`b99459f9`). Production facts in the new sections are 2026-12-07 reads that were **not** re-read.

2026-12-05 (lifecycle, deletion-safety, readiness and gap-register sections) - read/grep only, nothing built or run: `state_machine.resolve`/`Policy`, `policy.py`, `scheduler.py` (pre-suspension pull skipped without AEIV credentials), `deletion.py` (gates, reason codes, `_purge`, metrics), `jobs/billing_deletion.py`, `scripts/billing-deletion.sh` (stale comment; no unit/timer/compose reference), `aeiv_deletion_notice.py`, `backup_verification.py` (schema 2, Ed25519), `config.py` defaults, `authz_publish.sync_org_suspensions`, migrations 0042/0043 + `rollback/0042`, billing 0014, compose backup wiring (~l.845-865), `billing_deletion.yml` (11 alerts, 5 test groups), Makefile Rust guard (parity-approval file absent, no `.deploy/rust-disabled`), `systemctl list-timers` (no billing-sync, deletion or backup timer on this VM), test-function counts. Counts, dates and "ran green" statements come from the 2026-12-04 reports and were not reproduced.

2026-12-05 (contract/AEIV-reconciliation sections) - re-checked by reading and grep only (nothing built or run, no network): `app/billing/events.py` (`_apply_deleted`, `_expected_after_deletion`, reused-reference/seat-increase conflicts, `_event_notices`), `snapshot_rules.py` (payment-reference pattern, expiry calculation and 3-day tolerance, optional `sku`), `config.py` (`AEIV_PAYMENT_REFERENCE_PATTERN`, `BILLING_AEIV_NOTICE_MAX_ATTEMPTS`), `reconcile.pull_snapshot` organisation check, `aeiv_deletion_notice.py`, `backup_verification.py`/`deletion.py` wiring, `routes/billing.py` handover claims, Rust `aeiv.rs` (still org-first, never compiled), Makefile Rust auth-svc guard, test-file function counts; contract.md SHA-256 confirmed equal to the former spec. AEIV-side statements are AEIV-reported and unverified (AEIV repo absent from this VM).

2026-12-04 - consolidated from 4 source documents. Re-checked in the source tree by file listing/grep only (nothing built or run, no network, no production access): auth-svc `app/billing/*` modules and `snapshot_rules` constants (status sets, `PERIOD_DAYS`, first-verification statuses), config defaults for the AEIV variables, backoff/stuck-alert code in `events.py`, 0041 migration and rollback files, billing 0012-0014 migrations, `drain_lock` re-export in `outbox_dlq.py`, stale `services/shared/outbox_dlq/build` still present, `/home/ubuntu` paths still in `blisswork-billing-sync.service`, Caddy 1 MB webhook cap, Rust auth-svc lacks evidence-gate code, spec's required contract-test names absent from tests. Production state (containers, timers, DB, AEIV endpoints) is as reported by the audit/remediation reports on 2026-12-04 and was not re-verified.
