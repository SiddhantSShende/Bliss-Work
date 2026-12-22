# AEIV Seat-Upgrade Extension Audit

**Date:** 2026-12-09  
**Scope:** Read-only audit of the BlissWork ↔ AEIV Global subscription integration, focusing on extending the existing flow to allow administrators to purchase additional member seats without changing the payment architecture.  
**Constraint:** AEIV owns checkout, pricing, and Razorpay processing. BlissWork never sends pricing. No new payment flow may be introduced.

---

## 1. Architecture Overview

### 1.1 Ownership Boundary (Normative)

| AEIV Global Owns | BlissWork Owns |
|------------------|----------------|
| Checkout, plan selection, seat selection, billing interval, pricing (server-side), Razorpay payment processing, the Razorpay webhook, payment verification, payment transaction records, delivery of subscription confirmations | Subscription records, organization subscription state, seat limits, entitlements, access enforcement, renewal/expiry/cancellation state, subscription history |

**Key Principle:** BlissWork never sends pricing. AEIV owns the entire payment experience. BlissWork only mints a signed handover token (600s TTL) and redirects the admin to AEIV's checkout/manage pages.

### 1.2 Current Flow (End-to-End)

```
┌─────────────┐     1. Admin clicks "Upgrade"      ┌─────────────┐
│  Frontend   │ ─────────────────────────────────► │  Backend    │
│ Subscription│                                    │  (auth-svc) │
│   Page      │ ◄───────────────────────────────── │             │
└─────────────┘     2. Returns {url, origin,       └──────┬──────┘
                       expiresIn: 600}                       │
                                                           │ 3. Mint HMAC token
                                                           │    (v1.payload.sig)
                                                           ▼
┌─────────────┐     4. Browser redirect              ┌─────────────┐
│  Frontend   │ ─────────────────────────────────► │   AEIV      │
│  (browser)  │     ?session=<token>               │  Checkout   │
└─────────────┘                                    │  / Manage   │
                                                   └──────┬──────┘
                                                          │ 5. Admin selects plan/seats,
                                                          │    pays via Razorpay
                                                          ▼
                                                   ┌─────────────┐
                                                   │   AEIV      │
                                                   │  Webhook    │
                                                   │  (signed)   │
                                                   └──────┬──────┘
                                                          │ 6. POST /v1/integrations/
                                                          │    aeiv/billing/webhook
                                                          ▼
                                                   ┌─────────────┐
                                                   │  Backend    │
                                                   │  (auth-svc) │
                                                   │  - Verify   │
                                                   │    HMAC     │
                                                   │  - Validate │
                                                   │    snapshot │
                                                   │  - Evidence │
                                                   │    gate     │
                                                   │  - Apply    │
                                                   │    seats    │
                                                   └──────┬──────┘
                                                          │
                                                          │ 7. Admin returns to BlissWork
                                                          ▼
                                                   ┌─────────────┐
                                                   │  Frontend   │
                                                   │  calls POST │
                                                   │  /auth/     │
                                                   │  billing/   │
                                                   │  refresh    │
                                                   └──────┬──────┘
                                                          │ 8. Signed pull
                                                          │    GET /subscriptions/{org}
                                                          ▼
                                                   ┌─────────────┐
                                                   │   AEIV      │
                                                   │  Pull API   │
                                                   └─────────────┘
```

### 1.3 Critical Invariants

1. **Evidence Gate:** `payment.reference` (Razorpay `pay_` ID) is the **only** proof of payment. No `pay_` reference = no entitlement granted.
2. **Seat Increases Require Fresh Payment:** Increasing `quantity` (seats) above stored `member_limit` requires a **new, unused** `payment.reference`. Reused references are rejected (`conflict`).
3. **Clock-Derived State:** Subscription status is computed on-read from stored facts + clock (`state_machine.resolve`), not from the last event.
4. **Complimentary Grants Win:** Owner-authorized complimentary grants (zero payment) take precedence over AEIV events.
5. **Cross-Org Isolation:** An organization can never claim another's subscription (enforced at webhook, pull, and DB/RLS layers).

---

## 2. API Endpoints & Schemas

### 2.1 BlissWork → AEIV (Handover)

**Endpoint:** `POST /auth/billing/handover` (services/auth-svc/app/routes/billing.py:89)

**Request:**
```json
{ "purpose": "checkout" | "manage" }
```

**Response (200):**
```json
{
  "url": "https://aeivinternational.com/billing/blisswork?session=v1.<payload>.<sig>",
  "origin": "https://aeivinternational.com",
  "expiresIn": 600
}
```

**Token Payload (HMAC-SHA256, Appendix A.3):**
```json
{
  "v": 1,
  "kid": "bw1",
  "purpose": "checkout",
  "org_id": "<UUID>",
  "org_name": "<string ≤200>",
  "admin_user_id": "<UUID>",
  "admin_email": "<string>",
  "jti": "<hex>",
  "iat": <unix>,
  "exp": <unix + 600>,
  "return_url": "https://app.blissworknetwork.com/app/settings/billing?billing=return"
}
```

**Preconditions (enforced by backend):**
- Caller is `org_admin` (re-verified against DB)
- Organization is live (not deleted)
- No active complimentary grant (else `409 COMPLIMENTARY_ACTIVE`)
- AEIV secrets configured (else `503 BILLING_NOT_CONFIGURED`)

### 2.2 AEIV → BlissWork (Webhook)

**Endpoint:** `POST /v1/integrations/aeiv/billing/webhook` (services/auth-svc/app/routes/aeiv_webhook.py)

**Headers:**
| Header | Description |
|--------|-------------|
| `X-AEIV-Key-Id` | Key ID from `AEIV_EVENT_SECRETS` |
| `X-AEIV-Signature` | `t=<unix>,v1=<hmac_hex>` over `"<t>." + raw_body` |
| `X-AEIV-Event-Id` | ULID-like: `evt_[0-9A-HJKMNP-TV-Z]{26}` |
| `X-AEIV-Event-Type` | e.g., `subscription.activated` |
| `X-AEIV-Delivery-Attempt` | 1, 2, ... |

**Response Contract:**
| Situation | HTTP | Body | AEIV Action |
|-----------|------|------|-------------|
| Valid signature, stored | 200 | `{"received": true}` | Mark delivered |
| Invalid signature | 401 | `{"error": "unauthorized"}` | Park as dead |
| Secrets missing/malformed | 503 | `{"error": "unavailable"}` | Retry with backoff |
| Store failed (DB down) | 503 | `{"error": "unavailable"}` | Retry with backoff |
| Processing failed after store | 200 | `{"received": true}` | Worker retries |

**Never return 4xx for semantic errors on valid signature** — they are stored as `conflict`/`failed` with 200.

### 2.3 BlissWork → AEIV (Pull API)

**Base:** `https://aeivinternational.com/billing/api/integrations/blisswork` (`AEIV_API_BASE`)

**Headers on every call:**
- `X-BlissWork-Key-Id`: first key of `AEIV_API_SECRETS`
- `X-BlissWork-Signature`: `t=<unix>,v1=<hmac_hex>` over `"<METHOD>\n<path?query>\n<sha256(body)>"`
- `Accept: application/json`

**Endpoints:**

| Method | Path | Purpose |
|--------|------|---------|
| `GET` | `/subscriptions/{org_ref}` | Current snapshot (refresh, reconciliation, pre-suspension check) |
| `GET` | `/events?after=<id>&organization_ref=<ref>&limit=<n>` | Event feed (forward walk + replay) |
| `POST` | `/organizations/{org_ref}/deleted` | Notify AEIV of org deletion (idempotent) |

**Snapshot Response (200):**
```json
{
  "object": "subscription",
  "as_of": "2026-12-09T12:00:00.000Z",
  "subscription": { /* §4.1 schema */ }
}
```

### 2.4 Subscription Snapshot Schema (§4.1)

**Required Fields (all events except `subscription.deleted`):**

| Field | Type | Constraints |
|-------|------|-------------|
| `organization_ref` | string | BlissWork org UUID |
| `aeiv_customer_id` | string | Non-empty |
| `aeiv_subscription_id` | string | Non-empty, ≤200, stable |
| `status` | string | Enum (§4.3) |
| `grants_access` | boolean | AEIV attests access granted |
| `plan_type` | string | `monthly` or `annual` |
| `sku` | string | `BLISS_SEAT_MONTHLY` or `BLISS_SEAT_ANNUAL` (must match plan_type) |
| `quantity` | integer | 1–10,000 (DB CHECK ≤100,000) |
| `currency` | string | 3-letter ISO uppercase |
| `amount_minor` | integer | ≥0 |
| `period_start`, `period_end` | string | ISO 8601 UTC |
| `next_billing_date` | string/null | ISO 8601 UTC |
| `cancel_at_period_end` | boolean | |
| `version` | integer | ≥1, monotonic per `aeiv_subscription_id` |

**Payment Object (required on `activated`/`renewed`):**
```json
{
  "reference": "pay_<alphanumeric>",  // Razorpay payment_id, pattern ^pay_[A-Za-z0-9]{1,60}$
  "amount_minor": 3540,               // Must equal subscription amount_minor
  "currency": "USD",                  // Must equal subscription currency
  "invoice_number": "INV-123",        // Optional
  "paid_at": "2026-12-09T12:00:00.000Z"  // Optional
}
```

**Status Enum (§4.3):**

| Status | Category | Grants Access? |
|--------|----------|----------------|
| `active` | PAID | Yes |
| `cancelled` | ENDED | Yes (until `period_end`) |
| `past_due`, `halted` | FAILING | No (recovery window applies) |
| `expired`, `deleted` | ENDED | No |
| `pending`, `created`, `incomplete`, `unpaid`, `payment_failed`, `failed`, `authenticated`, `payment_pending`, `awaiting_payment`, `initiated`, `draft` | UNPAID | No |

**Period Validation (§4.4):**
- BlissWork calculates expiry: `period_start` + 1 calendar month (monthly) or 12 months (annual), clamped to last day of shorter month, UTC.
- AEIV's `period_end` must be within **3 days** (`EXPIRY_TOLERANCE`) of BlissWork's calculated expiry, else `conflict`.

---

## 3. Database Models

### 3.1 Core Tables (Migration 0033 + 0041)

**`organization_subscriptions`** — Entitlement snapshot (one row per org)
```sql
org_id                    UUID PK, FK orgs(id)
aeiv_subscription_id      VARCHAR(200)        -- AEIV's subscription ID
aeiv_customer_id          VARCHAR(200)
aeiv_status               VARCHAR(50)         -- AEIV's last reported status
subscription_status       VARCHAR(50)         -- BlissWork's clock-derived status
member_limit              INTEGER             -- Seats from AEIV (quantity)
plan_type                 VARCHAR(20)         -- monthly | annual | trial
current_period_start      TIMESTAMPTZ
current_period_end        TIMESTAMPTZ
next_billing_date         TIMESTAMPTZ
cancel_at_period_end      BOOLEAN
grants_access             BOOLEAN             -- AEIV's attestation
payment_verified_subscription_id  VARCHAR(200) -- Set when payment verified
last_payment_reference    VARCHAR(200)        -- Last Razorpay pay_ ID
last_event_version        INTEGER             -- Highest version applied
last_event_id             VARCHAR(50)         -- Highest event_id applied
complimentary_grant_id    UUID FK             -- If complimentary, links to grant
updated_at                TIMESTAMPTZ
```

**`subscription_payments`** — Verified payment ledger (Migration 0041)
```sql
id                        BIGSERIAL PK
org_id                    UUID FK
aeiv_subscription_id      VARCHAR(200)
payment_reference         VARCHAR(200)        -- Razorpay pay_ ID
amount_minor              INTEGER
currency                  VARCHAR(3)
verified_at               TIMESTAMPTZ         -- BlissWork's time
UNIQUE (aeiv_subscription_id, payment_reference)  -- Deduplication
```

**`billing_events`** — Event inbox (dedup by `event_id` PK)
```sql
event_id                  VARCHAR(50) PK      -- X-AEIV-Event-Id
event_type                VARCHAR(50)
api_version               VARCHAR(10)
payload                   JSONB
organization_ref          VARCHAR(50)         -- From snapshot
org_id                    UUID FK             -- Resolved org (NULL for deleted)
processing_status         VARCHAR(20)         -- received | processed | stale | conflict | orphaned | failed
error                     TEXT
retry_count               INTEGER
next_retry_at             TIMESTAMPTZ
processed_at              TIMESTAMPTZ
received_at               TIMESTAMPTZ
```

**`complimentary_grants`** (Migration 0034)
```sql
id                        UUID PK
org_id                    UUID FK
product                   VARCHAR(50)         -- 'blisswork'
plan_type                 VARCHAR(20)         -- monthly | annual
seats                     INTEGER
status                    VARCHAR(20)         -- active | expired | revoked
activated_at              TIMESTAMPTZ
expires_at                TIMESTAMPTZ
revoked_at                TIMESTAMPTZ
granted_by                VARCHAR(200)
reason                    VARCHAR(1000)
UNIQUE (org_id, product) WHERE status='active'  -- One active grant per org
```

**`billing_handover_tokens`** — Token audit (never read back)
```sql
id                        UUID PK
org_id                    UUID FK
purpose                   VARCHAR(20)         -- checkout | manage
jti                       VARCHAR(64)         -- Token ID
expires_at                TIMESTAMPTZ
created_at                TIMESTAMPTZ
```

### 3.2 Row-Level Security

All billing tables have RLS via `apply_org_isolation` (migration 0033). An org-scoped session sees only its own rows. Cross-org claims are blocked at application layer (`events.py` cross-org check) and DB layer.

---

## 4. Reusable Functionality for Seat Upgrades

### 4.1 Existing Seat Enforcement (`entitlement.py`)

**`reserve_seat(conn, org_id, n=1, exclude_invite_id=None)`** — Single source of truth
- Takes org row `FOR UPDATE` lock
- Checks: `active_members + reserved_invitations + n <= member_limit`
- Returns 403 if suspended, 402 if over limit
- Called at: invite creation, invite acceptance, member activation

**`release_seat(conn, org_id, exclude_invite_id=None)`**
- Recalculates `over_limit` flag after member removal/deactivation

**`get_entitlement(conn, org_id)`** → `Entitlement`
- Resolves via `state_machine.resolve(Facts, now, Policy)`
- Returns: `member_limit`, `access` (bool), `over_limit` (bool), `suspended` (bool), `status`, `ends_at`, `suspend_at`, `delete_at`

### 4.2 Invitation Flow (Already Seat-Aware)

**`create_invite_tx`** (invites_service.py:97)
```python
await entitlement.reserve_seat(conn, principal.org_id)  # Supersedes prior pending invite for same email
```

**`accept_invite_tx`** (invites_service.py:259)
```python
await entitlement.reserve_seat(conn, org_id, exclude_invite_id=str(invite.id))  # Re-validates at acceptance
```

**Supersede Logic:** Creating a new invite for an email that already has a pending invite releases the old invite's seat reservation first — prevents double-counting.

### 4.3 Handover Token Minting (Reusable)

**`billing_handover(purpose)`** (billing.py:156)
- Verifies admin, live org, no complimentary grant
- Mints 600s HMAC token with `purpose` claim
- Stores token in `billing_handover_tokens` (audit only)
- Returns `{url, origin, expiresIn: 600}`

**Frontend Origin Validation** (billingHandover.ts)
- Verifies `url.origin === AEIV_BILLING_ORIGIN` before navigation
- Throws `HandoverRefused` if validation fails

### 4.4 Snapshot-on-Return (Reusable)

**`POST /auth/billing/refresh`** (billing.py:247)
- Called when admin returns from AEIV
- Performs signed `GET /subscriptions/{org}` via `aeiv_client.get_subscription()`
- Applies through same validation/apply path as webhook
- Ignores query parameters on return URL

### 4.5 Feed Reconciliation (Reusable)

**`reconcile.pull_events()`** (reconcile.py)
- Forward walk from `billing_feed_checkpoints` cursor (20 pages max)
- Replay pass from `billing_feed_replay` lookback window (default 120 min, 10 pages max)
- Cursor errors (`invalid_cursor`/`unknown_cursor`) restart from beginning
- Dedup via `billing_events.event_id` PK

**`reconcile.pull_snapshot(org_id)`**
- Signed `GET /subscriptions/{org}` → applies as synthetic `subscription.updated` event
- Organization binding check: response `organization_ref` must match request, else `AeivError(502, "bad_response")`

---

## 5. Missing Functionality / Defects for Seat Upgrades

### 5.1 AEIV Does Not Support Seat Changes (Critical Blocker)

**AEIV-Reported (Unverified):** AEIV has **no manage-page action or API** for:
- Upgrade/downgrade (monthly ↔ annual)
- Seat increase/decrease
- Mid-cycle plan changes

**AEIV's Stated Workflow:** "A customer cancels and buys again."

**Contract Implications (§9.5/9.6, §5.3):**
- `subscription.updated` with new `quantity`/`plan_type` → updates `member_limit`, `plan_type`
- **Cannot extend `period_end` without new payment evidence**
- **Seat increase requires fresh `payment.reference`** (else `conflict`)
- Seat decrease applies without payment, but emits `OVER_LIMIT` notice if below current members (no auto-removal)

### 5.2 No "Add Seats" UI in BlissWork Frontend

**Subscription.tsx** shows four buttons: **Upgrade, Manage, Renew, Billing History** — all redirect to AEIV via handover tokens.

**No plan picker, no seat selector, no price display** in BlissWork. The "Upgrade" button currently maps to `purpose: "checkout"` (same as initial purchase).

### 5.3 Handover Token Lacks Seat/Plan Context

Current token claims (Appendix A.3):
```json
{ "purpose": "checkout", "org_id": "...", "org_name": "...", "admin_user_id": "...", "admin_email": "...", "jti": "...", "iat": ..., "exp": ..., "return_url": "..." }
```

**Missing:** No way to communicate "admin wants to add N seats" or "admin wants to change plan" to AEIV checkout. AEIV's checkout page currently shows full plan/seat selection from scratch.

### 5.4 No Correlation Between Checkout and Payment (PAY-M1)

**Finding PAY-M1 (Medium):** No server-side checkout session; `jti` stored in `billing_handover_tokens` but **never read back**. Payments correlated only by `organization_ref` in events.

**Impact:** Cannot link a specific "add seats" checkout attempt to its resulting payment/event.

### 5.5 Frontend i18n Lacks "Add Seats" Copy

**subscription.json** has actions: `upgrade`, `manage`, `renew`, `history`. No "Add seats", "Purchase additional members", or similar.

---

## 6. Required BlissWork Changes

### 6.1 Backend (services/auth-svc)

#### 6.1.1 Extend Handover Token Claims (Minimal, Non-Breaking)

**File:** `app/routes/billing.py` (minting), `app/billing/signing.py` (signing)

Add optional claims to token payload:
```json
{
  "purpose": "checkout",
  "intent": "add_seats" | "change_plan" | "new_subscription",  // NEW
  "requested_quantity": 15,                                     // NEW (for add_seats)
  "requested_plan_type": "annual"                               // NEW (for change_plan)
}
```

**Rationale:** Allows AEIV checkout to pre-fill/pre-select the admin's intent. BlissWork still sends no pricing.

#### 6.1.2 Add "Add Seats" Handover Endpoint (Optional Convenience)

**File:** `app/routes/billing.py`

```python
@router.post("/auth/billing/handover/add-seats")
async def billing_handover_add_seats(
    requested_seats: int = Body(..., ge=1, le=10000),
    current_user: Principal = Depends(require_org_admin),
):
    # Reuse existing minting logic with intent="add_seats"
    return await _mint_handover(current_user, purpose="checkout", intent="add_seats", requested_quantity=requested_seats)
```

#### 6.1.3 Validate Seat Increase on Snapshot Apply (Already Exists)

**File:** `app/billing/events.py` → `_apply_other()` → `snapshot_rules.check()`

Already enforces: `quantity > stored member_limit` requires **new, unused** `payment.reference`. Reused reference → `conflict`.

**No code change needed** — this is the correct behavior per contract.

#### 6.1.4 Ensure `member_limit` Updates on `subscription.updated` (Already Exists)

**File:** `app/billing/events.py` → `_apply_other()`

On `subscription.updated` with new `quantity`:
```python
await conn.execute(
    "UPDATE organization_subscriptions SET member_limit=:q, plan_type=:plan, updated_at=now() WHERE org_id=:o",
    {"q": qty, "plan": plan_type, "o": org_id}
)
```

**No code change needed.**

### 6.2 Frontend (packages/app)

#### 6.2.1 Add "Add Seats" Button to Subscription Page

**File:** `src/routes/Subscription.tsx`

Current actions (line 138): Upgrade, Manage, Renew, Billing History.

**Add:** "Add seats" button (only when `subscription_status` ∈ {ACTIVE, RENEWAL_DUE, TRIAL_ACTIVE} and not complimentary).

```tsx
<Button
  onClick={() => handleHandover("add_seats")}
  disabled={busy === "add_seats" || isComplimentary}
>
  {t("subscription:actions.addSeats")}
</Button>
```

#### 6.2.2 Add Seat Selector Modal/Dialog

**New Component:** `src/components/billing/AddSeatsDialog.tsx`

- Input: number of additional seats (1–10,000 minus current `member_limit`)
- Shows: current seats, active members, available seats
- Calls `POST /auth/billing/handover/add-seats` with `requested_seats`
- On success, navigates to returned AEIV URL

#### 6.2.3 Update i18n

**File:** `src/i18n/locales/en/subscription.json`

```json
"actions": {
  "addSeats": "Add seats",
  "addSeatsHint": "Purchase additional member seats for your organization"
},
"fields": {
  "purchased": "Purchased members",
  "active": "Active members",
  "available": "Available seats"
}
```

#### 6.2.4 Update `billingHandover.ts` for New Intent

**File:** `src/lib/billingHandover.ts`

```typescript
export type HandoverPurpose = "checkout" | "manage" | "add_seats";

export async function requestHandover(purpose: HandoverPurpose, options?: { requestedSeats?: number }) {
  const body = purpose === "add_seats" ? { purpose: "checkout", requested_seats: options?.requestedSeats } : { purpose };
  const res = await fetch(`/auth/billing/handover${purpose === "add_seats" ? "/add-seats" : ""}`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  // ... existing origin validation
}
```

### 6.3 Shared Types (packages/shared)

#### 6.3.1 Extend HandoverDTO

**File:** `src/api/subscriptionClient.ts`

```typescript
export const HandoverDTO = z.object({
  url: z.string().url(),
  origin: z.string().url(),
  expiresIn: z.number().int().positive(),
});

export const AddSeatsHandoverRequest = z.object({
  purpose: z.literal("checkout"),
  requested_seats: z.number().int().min(1).max(10000),
});
```

---

## 7. Required AEIV API Changes

### 7.1 Checkout Page: Honor `intent` and `requested_quantity` from Token

**AEIV Must Implement:**
1. Decode and verify handover token (already does this)
2. Extract `intent` and `requested_quantity` claims
3. If `intent === "add_seats"`:
   - Pre-select current plan type (from existing subscription)
   - Pre-fill seat quantity = `current_quantity + requested_quantity`
   - Disable plan type selector (or allow change with clear pricing impact)
   - Show "Add X seats to your current plan" messaging
4. If `intent === "change_plan"`:
   - Pre-select `requested_plan_type`
   - Keep current seat quantity (or allow change)
5. On payment success: emit `subscription.updated` (not `subscription.activated`) with:
   - Same `aeiv_subscription_id`
   - Incremented `version`
   - New `quantity` (total seats)
   - New `plan_type` (if changed)
   - **New `payment.reference`** (Razorpay `pay_` ID for the incremental payment)
   - `period_start` = current period start (no extension unless renewal)
   - `period_end` = current period end (no extension unless renewal)

### 7.2 Manage Page: Support Seat/Plan Changes

**AEIV Must Implement `/billing/blisswork/manage`** (currently 404):
- Accept same handover token with `purpose: "manage"`
- Show current subscription details
- Allow seat increase/decrease, plan change
- On payment success: emit `subscription.updated` with new `payment.reference`

### 7.3 Event Emission for Seat/Plan Changes

**Required Events:**
| Change | Event Type | Payment Reference Required? |
|--------|------------|----------------------------|
| Seat increase | `subscription.updated` | **Yes** (new, unused `pay_` ID) |
| Seat decrease | `subscription.updated` | No |
| Plan change (monthly ↔ annual) | `subscription.updated` | **Yes** if price changes mid-cycle |
| Cancel toggle | `subscription.updated` | No |

**Critical:** AEIV must send a **new, unused** `payment.reference` for any change that increases the monetary obligation (seat increase, plan upgrade). Reused references will be rejected by BlissWork as `conflict`.

### 7.4 Pull API: Return Updated Snapshot

**Already Specified (§2.1):** `GET /subscriptions/{org_ref}` returns current snapshot with updated `quantity`, `plan_type`, `version`.

**No change needed** — BlissWork's `pull_snapshot` and `reconcile` already handle this.

---

## 8. Security & Idempotency Gaps

### 8.1 Current Gaps

| Gap | Severity | Status |
|-----|----------|--------|
| No checkout-to-payment correlation (PAY-M1) | Medium | Open |
| Handover token in URL query (`?session=`) carries admin email, 10-min TTL | Low | Open |
| Pull responses authenticated only by TLS (requests signed, responses not) | Low | Accepted pending AEIV agreement |
| Webhook edge cap 1 MB returns 413 despite "never 413" rule | Low | Caddy config |
| AEIV parks 401 as dead — rotated secret loses delivery until feed replay | Medium | Operational (G-13) |
| No dedicated `updated` → `cancelled` two-event test | Low | Open (G-11) |

### 8.2 Seat-Upgrade Specific Risks

| Risk | Mitigation |
|------|------------|
| Admin adds seats, pays, but AEIV emits `subscription.activated` (new sub) instead of `subscription.updated` | BlissWork cross-org check + version check will reject as `conflict` (different `aeiv_subscription_id` or version regression) |
| AEIV sends reused `payment.reference` for seat increase | BlissWork rejects as `conflict` (UNIQUE on `subscription_payments`) |
| Admin navigates away before webhook arrives | Snapshot-on-return (`POST /auth/billing/refresh`) pulls signed snapshot |
| Race: two admins add seats simultaneously | Org row `FOR UPDATE` lock in `entitlement.reserve_seat` and event apply |
| AEIV emits `subscription.updated` with seat increase but no `payment.reference` | Evidence gate rejects — no entitlement granted |

### 8.3 Idempotency Guarantees (Already Implemented)

- **Event dedup:** `billing_events.event_id` PK → duplicate = 200 no-op
- **Payment dedup:** `subscription_payments` UNIQUE `(aeiv_subscription_id, payment_reference)` → recorded once
- **Version ordering:** Strictly increasing per `aeiv_subscription_id`; `version <= last` → `stale`
- **Feed replay:** Late-committed events (lower id) appear in later pages; lookback window (120 min default) catches them

---

## 9. Test Coverage & Unverified Assumptions

### 9.1 Existing Test Coverage (BlissWork-Side Only)

| Test Module | Coverage |
|-------------|----------|
| `test_aeiv_interop.py` (IOP-01..11) | Activation, renewal, evidence gate, auth, snapshots, deletion, duplicates, version ordering, cross-org isolation |
| `test_aeiv_payment_verification.py` (26 tests) | Payment reference patterns, evidence gate, amount/currency validation |
| `test_snapshot_rules.py` | Period validation, SKU/plan cross-check, expiry tolerance |
| `test_billing_state_machine.py` | All state boundaries, grace windows, recovery |
| `test_billing_seats.py` | `reserve_seat`/`release_seat`, over-limit, suspension gate |
| `test_aeiv_feed_replay/recovery.py` | Feed forward walk, replay, cursor restart |
| `test_aeiv_billing.py` | Webhook, handover, refresh, status endpoints |

**All tests run against in-repo simulator (`tests/aeiv_sim.py`) and disposable Postgres/Redis. Zero tests against real AEIV.**

### 9.2 Unverified Assumptions (Critical for Seat Upgrades)

| Assumption | Verification Needed |
|------------|---------------------|
| AEIV will implement `/billing/blisswork/manage` (currently 404) | AEIV must confirm and deploy |
| AEIV will honor `intent`/`requested_quantity` in handover token | AEIV must confirm and deploy |
| AEIV will emit `subscription.updated` (not `activated`) for seat/plan changes | AEIV must confirm event type |
| AEIV will send **new, unused** `payment.reference` for seat increases | AEIV must confirm; test with real Razorpay |
| AEIV's `payment.reference` format matches `^pay_[A-Za-z0-9]{1,60}$` | AEIV must confirm; current default is alphanumeric only |
| AEIV's seat ceiling (1000 monthly / 175 annual) aligns with BlissWork's 10,000 | Product decision needed (G-14) |
| AEIV will increment `version` on `subscription.updated` | AEIV must confirm; contract requires it |
| Real Razorpay test-mode checkout works end-to-end | Requires AEIV staging + Razorpay test credentials |

### 9.3 Missing Test Scenarios for Seat Upgrades

| Scenario | Test Needed |
|----------|-------------|
| Admin adds 5 seats via "Add seats" flow → AEIV checkout → payment → webhook `subscription.updated` → `member_limit` increases | Integration test with real AEIV |
| Admin adds seats, but AEIV sends reused `payment.reference` → rejected as `conflict` | Unit test (can use simulator) |
| Admin adds seats, payment fails → no event → admin returns → `POST /refresh` pulls nothing → status unchanged | Integration test |
| Seat increase puts org over member limit → `entitlement.reserve_seat` allows (limit increased) → invite works | Unit test |
| Concurrent seat increase + member invite → row lock serializes correctly | Concurrency test |
| Complimentary grant active → "Add seats" button hidden / handover returns 409 | Unit test (already covered) |

---

## 10. Implementation Sequence (Minimal Risk)

### Phase 1: Backend Token Extension (Zero Frontend Impact)
1. Add optional `intent`, `requested_quantity`, `requested_plan_type` to handover token claims in `billing.py`
2. Add `POST /auth/billing/handover/add-seats` endpoint (reuses minting logic)
3. Update `HandoverDTO` in `packages/shared`
4. **Deploy auth-svc** (no frontend change needed)

### Phase 2: Frontend "Add Seats" Flow
1. Add "Add seats" button to `Subscription.tsx` (conditional on status, not complimentary)
2. Create `AddSeatsDialog.tsx` with seat selector
3. Update `billingHandover.ts` to call new endpoint
4. Add i18n strings
5. **Deploy web frontend**

### Phase 3: AEIV Implementation (Parallel, AEIV-Owned)
1. AEIV implements `/billing/blisswork/manage` (404 → functional)
2. AEIV checkout honors `intent`/`requested_quantity` from token
3. AEIV emits `subscription.updated` with new `payment.reference` for seat/plan changes
4. AEIV provides staging environment + `test-vectors.json` + `contract.md`

### Phase 4: End-to-End Verification
1. Run BlissWork's 11 handoff tests against AEIV staging
2. Run AEIV's 11 required tests against BlissWork staging
3. Verify seat increase flow: handover → checkout → payment → webhook → `member_limit` update → invite works
4. Verify snapshot-on-return works for seat increases

### Phase 5: Production Rollout
1. Configure secrets in prod (both sides)
2. Install `blisswork-billing-sync` timer (currently not installed)
3. Enable AEIV webhook delivery (`aeiv-platform-events.timer`)
4. Monitor `billing_events` for `conflict`/`failed` during initial traffic

---

## 11. Summary: What Exists vs. What's Needed

| Capability | Exists in BlissWork? | Exists in AEIV? | Action |
|------------|---------------------|-----------------|--------|
| Handover token minting | ✅ | N/A | Extend claims |
| Origin validation (frontend) | ✅ | N/A | No change |
| Seat enforcement (`reserve_seat`) | ✅ | N/A | No change |
| Invitation seat accounting | ✅ | N/A | No change |
| Evidence gate (payment.reference required) | ✅ | N/A | No change |
| Seat increase requires fresh payment | ✅ (enforced) | ❌ (must send new ref) | AEIV must comply |
| `subscription.updated` handling | ✅ | ❌ (must emit) | AEIV must implement |
| `/billing/blisswork/manage` page | N/A | ❌ (404) | AEIV must implement |
| "Add seats" UI in BlissWork | ❌ | N/A | Build (Phase 2) |
| Checkout-to-payment correlation | ❌ (PAY-M1) | ❌ | Defer / AEIV decision |
| Real AEIV end-to-end tests | ❌ (0/11) | ❌ | Phase 4 |

---

## 12. Conclusion

**The BlissWork backend is already architected to support seat upgrades** — the evidence gate, seat enforcement, version ordering, and snapshot application all correctly handle `subscription.updated` with increased `quantity` requiring a new `payment.reference`.

**The gaps are:**
1. **Frontend:** No "Add seats" button/flow (straightforward to build)
2. **AEIV:** No manage page, no seat-change checkout flow, no `subscription.updated` emission for seat/plan changes (AEIV must implement)
3. **Contract:** Unagreed — AEIV has not signed off on the wire contract BlissWork implements

**Recommendation:** Proceed with Phases 1–2 (BlissWork changes) in parallel with AEIV implementing their side. The BlissWork changes are minimal, non-breaking, and reuse existing validated code paths. The critical path is AEIV delivering `/manage` and the seat-change checkout flow with correct event emission.

**No changes to the payment architecture are required.** The existing handover → checkout → webhook → pull → enforce flow handles seat upgrades identically to initial purchases, provided AEIV emits the correct `subscription.updated` event with a fresh `payment.reference`.