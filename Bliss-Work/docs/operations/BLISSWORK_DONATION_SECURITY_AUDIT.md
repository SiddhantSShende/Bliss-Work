# BlissWork donation security audit

Date: 2026-11-28. Author: fork C. Method: **static review only.** The audited code (`donation_service.py`, `donation_state.py`,
`donation_contract.py`, `donation_events.py`, `routes/donation_payments.py`, migration 0012, `razorpay.py`, `config.py`, auth-svc
`aeiv_webhook.py` / `billing/signing.py` / `billing/events.py`) **has never been executed against Postgres or Razorpay** and has no
test run behind it. Findings below are from reading it; "no defect found" means "none visible on reading", not "tested". The audit
describes the working tree as it was at ~05:35 UTC; other forks were still editing.

Status key: **fixed-by-fork-C** (changed by this fork, in `infra/`, env templates, CI policy), **open** (defect in code owned by
someone else, not edited), **needs-owner** (decision or external fact), **ok** (checked, nothing found).

## Summary of what matters most

| # | Severity | Finding | Status |
|---|---|---|---|
| F1 | **High** | `/api/billing/*` proxied everything, including billing-svc's direct `POST /webhooks/razorpay`, making a second public Razorpay receiver reachable | fixed-by-fork-C (edge 404) + app switch already added by billing owner (`RAZORPAY_DIRECT_WEBHOOK_ENABLED=false`) |
| F2 | **High** | Edge CSP **header** blocked Razorpay Checkout (`script-src 'self'`, `frame-src 'self' blob:`); the `<meta>` edit alone is not enough, the two policies are intersected | fixed-by-fork-C (3 Caddyfiles + `.proposed`) |
| F3 | **High** | Next plain `make prod-deploy` would run the **Rust** auth-svc/billing-svc (old donation design) in production | fixed-by-fork-C (`RUST_DEFAULT_SERVICES`, exceptions, CI) |
| F4 | **High** | `RAZORPAY_ENABLED=true` with only key id/secret makes `/readyz` 503 (`razorpay_config_errors` demands `RAZORPAY_WEBHOOK_SECRET`); the only way to pass is to put a webhook secret in billing-svc, contradicting "signing secret stays exclusively in AEIV" | **FIXED 2026-11-28** — webhook secret now required only when `RAZORPAY_DIRECT_WEBHOOK_ENABLED`; test `test_donations_only_config_is_ready_without_a_webhook_secret...` |
| F5 | **High (completeness)** | auth-svc routes only `donation.*` events (old snapshot path); events with the real Razorpay-routing type names fall to the **subscription** handler and are marked orphaned, so `POST /internal/v1/billing/donations/events` is never called | **FIXED 2026-11-28** — events with Razorpay hints are forwarded; see AUTHSVC_NOTES and `test_donation_flow.py` |
| F6 | Medium | Stale-read regression `disputed → completed` | **FIXED 2026-11-28** — disputes re-read under the row lock; deterministic race test, mutation-verified |
| F7 | Medium | `cancel` / `verify` call Razorpay with no throttle; shared merchant account with AEIV | **FIXED (cancel) 2026-11-28** — 2 s throttle like `refresh`; `verify` is gated by a valid HMAC first |
| F8 | Low | `int()` on a Unicode digit in the AEIV signature header raises → 500 on the unauthenticated receiver | **FIXED 2026-11-28** — also fixed two sibling crashes (5000-digit `t`, non-ASCII `v1` in `compare_digest`); `tests/test_aeiv_signing.py`, mutation-verified |
| F9 | Low | `list_order_payments` sends no `count`; an order with many attempts may hide the captured one | **open / unverified** — `razorpay.py:217-226` |
| F10 | Low | Lost dispute is recorded as `refunded` with `amount_refunded_minor = amount` (chargeback conflated with refund) | needs-owner (finance) — `donation_state.py` `derive_target` |
| F11 | Info | Razorpay's own docs publish no CSP host list; the allow-list is from integration reports | needs-owner (confirm in a TEST-mode checkout) |

## Defects in code owned by others (file:line, failing scenario)

**F4 — readiness requires the webhook secret.** `services/billing-svc/app/config.py:91-109` (`razorpay_config_errors`) appends
`RAZORPAY_WEBHOOK_SECRET` whenever `RAZORPAY_ENABLED=true`; `app/main.py:89` turns that into HTTP 503 on `/readyz`. Scenario: the owner
authorises donations and sets `RAZORPAY_ENABLED=true`, `RAZORPAY_KEY_ID`, `RAZORPAY_KEY_SECRET` only (the approved architecture). Both billing
replicas report not-ready, `docker compose` health checks fail, deploy falls back or rolls back. The only escape is to also give billing-svc a
`RAZORPAY_WEBHOOK_SECRET` — either AEIV's real secret (violates the spec) or a dummy (hides a real misconfiguration for credit purchases).
Fix: make `razorpay_config_errors` require the webhook secret only when `razorpay_direct_webhook_enabled` is true (credit purchases need it;
donations do not), and keep `razorpay_ready` for the credit-purchase path only.

**F5 — receiver never reaches the new endpoint.** `services/auth-svc/app/billing/events.py:118-123` routes an event to the donation path only
if `event_type` starts with `donation.`, and `:151` accepts only `donation.EVENT_TYPES` (the four old hosted-checkout snapshot types), then calls
the **old** `billing_svc_client.apply_snapshot`. Scenario: AEIV delivers a validly signed `payment.captured`-style event naming
`order_…`/`pay_…`. It is stored in `billing_events`, handed to `_apply` (subscription state machine), has no `organization_ref`, and is marked
`ORPHANED` + a platform notification; the donation is only settled later by the donor's `/verify` or reconciliation. Money is never lost or
mis-credited, but the AEIV leg of the design is dead. Needs: route by harvested Razorpay ids / explicit routing marker (not by a type prefix that
cannot be verified), forward to `/internal/v1/billing/donations/events`, 503→retry on `ProviderUnavailable`. Also: AEIV's real contract
(`razorpay-routing-vectors.json`, builder, signer) is **not on this host** — nothing here is verified against it.

**F6 — stale read can undo a dispute.** `donation_service.py:393-395` reads `db_disputes` *before* the Razorpay calls; `:425-431` applies under
the row lock **without re-reading disputes**. `donation_state.ALLOWED[DISPUTED]` includes `COMPLETED`. Scenario: reconcile job (T0) reads
disputes = [] and starts Razorpay calls; at T0+1 s an AEIV `dispute.created` event runs `sync_donation`, upserts the open dispute and sets status
`disputed`; at T0+2 s the reconcile job's stale target (`COMPLETED`, `dispute_status=None`) takes the lock and applies: `disputed → completed`
is allowed. The row now shows completed (refund button enabled for operators) while an open dispute exists. Fix: under the lock, re-read
open disputes and refuse a `DISPUTED → COMPLETED/PARTIALLY_REFUNDED` move unless the target itself carries won/closed for that dispute.

**F7 — unthrottled provider calls.** `cancel` (`donation_service.py:485-510`) and `verify_checkout` call `sync_donation` every request;
`refresh` has a 2 s guard (`:476`) but `cancel` has none. Scenario: a donor (or script holding a valid session) POSTs `/donations/{id}/cancel`
in a loop on a `processing` donation; each call makes 1–3 Razorpay API calls with the **shared merchant API key** (AEIV uses the same Razorpay
account). Razorpay rate limiting then hits AEIV's checkout and webhook-triggered fetches too. `verify` is safe (an HMAC under the key secret
is required first). Fix: per-donation `last_synced_at` guard (same as `refresh`) and a per-user limiter on checkout/cancel/refresh; the edge has no
rate-limit module (verified: `caddy list-modules` shows `http.handlers.request_body` and `http.handlers.waf` only).

**F8 — unauthenticated 500 in signature parsing.** `auth-svc/app/billing/signing.py:50-51`: `v.isdigit()` is true for `"²"`, `int("²")` raises
`ValueError` (reproduced). `aeiv_webhook.py` calls `verify_event_signature` unguarded. Scenario: `X-AEIV-Signature: t=²,v1=00` → HTTP 500 and an
error log line, no state change. AEIV treats a 5xx as retryable, so this is noise/log-flood only. Fix: `v.isascii() and v.isdecimal()` or `try/except ValueError`.

**F9 — payments list may be truncated.** `razorpay.py:217-226` sends no query params. If Razorpay paginates this endpoint (the docs list a
`count` default for list endpoints; not verified for this one) an order with many failed attempts could hide the later captured payment and
`derive_target` would see only failures. Verify in staging; defensively add `params={"count": 100}`.

**Minor (info):** `refund_donation` is called with `parse_donation_id(...)` by its route (OK); `_get(db, donation_id…)` at `:137` does not itself
validate the id, so any future caller that passes a raw path param gets a Postgres type error (500). `create_checkout` holds a row lock and a DB
connection across the Razorpay call (`:195-240`, deliberate, up to ~10 s per attempt): a user hammering checkout on one donation can pin pool connections.

## STRIDE review

### Spoofing
| Threat | Assessment |
|---|---|
| Forged AEIV event | HMAC-SHA256 over `"<t>." + raw body`, `X-AEIV-Key-Id` lookup, `hmac.compare_digest`, ±300 s (`signing.py`). **ok** (one parsing bug, F8). Event is only a *hint*: even a forged-but-accepted event cannot mark a donation paid (`donation_events.py` asks Razorpay). |
| Forged browser callback | `/verify` checks `HMAC(order_id|payment_id, key_secret)` with the **server's** order id (`donation_service.py:455-459`), then asks Razorpay; a valid signature alone still needs a captured payment of exactly our amount. **ok** |
| Direct Razorpay webhook as a second receiver | Edge 404 (`@rzdirect`) + app default off. **fixed (F1)**. |
| Impersonating AEIV internal hop (auth→billing) | `X-Internal-Token` constant-time compare (`internal_auth`); `/internal/` is 404 at the edge on every prefix (verified in a scratch Caddy). **ok** |

### Tampering
| Threat | Assessment |
|---|---|
| Amount tampering | Browser sends only `amountUsd` at creation (Decimal, whole cents, ≤ cap); order amount is read from `support_donations.amount_minor` (generated column); returned order is validated for amount/currency/receipt (`_valid_created_order`); settlement requires `payment.amount == amount_minor and currency == USD` (`derive_target`). Mismatch → anomaly, never settled. **ok** |
| Floating-point money | Decimal at the edge, integer cents everywhere else. **ok** |
| Currency swap | DB CHECK (`razorpay_usd` ⇒ USD, ≥ 100 minor), `create_order` whitelist INR/USD, response currency compared. **ok** |
| Duplicate order | receipt = `dn_<uuid hex>` (Razorpay rejects duplicate receipts), row lock, `gateway_order_id` UNIQUE. **ok** |
| Duplicate settlement | state derived from provider, `ALLOWED` transitions, `completed_at = COALESCE`. **ok**, but see F6 for the dispute race. |
| Order notes spoofing | `notes` are server-built (`donation_contract.order_notes`); AEIV key names (`source/purpose/donation_id/organization_ref`) are **UNVERIFIED** against AEIV's router (module says so). Note `organization_ref` is also the key AEIV's subscription events use — a possible semantic collision to confirm with AEIV. **needs-owner** |
| CSP/script injection on checkout | Only `https://checkout.razorpay.com` in `script-src`; no `unsafe-inline`/`unsafe-eval`/wildcards added (F2). |

### Repudiation
Every status or refund change writes `support_donation_transitions` (trigger, event id, payment id, provider status, actor, note); refunds,
disputes and provider events have their own tables with provider ids (UNIQUE). Event envelope stored before processing. **ok.** Gap: transitions
for the refund route record `actor_user_id`, but the operator's *reason* lives only in `support_donation_refunds.reason` (truncated to 500).

### Information disclosure
| Threat | Assessment |
|---|---|
| Key secret / webhook secret to browser | `checkout_payload` returns only key id; `/donations/config` returns key id only when enabled. **ok** |
| Secrets/PII in logs | Code logs ids and codes, not secrets; `RazorpayApiError` embeds up to 500 chars of Razorpay's error body in its message — never logged by `donation_service` (only status), but any generic handler that logs `str(exc)` would. Caddy now redacts `token=` query values in access logs (pre-existing change). **ok / watch** |
| IDOR (cross-user / cross-org) | Every donor route uses `_owned(... user_id = :u AND org_id = :o)` from the JWT principal; a foreign id answers the same 404 as a missing one; malformed ids 404. **ok** (static) |
| Error-message leaks | `DonationAPIError` has fixed generic messages with a machine-readable code; provider errors map to 502/503 text without bodies. **ok** |
| Response caching | `Cache-Control: no-store` now set on `/api/billing/*` at the edge. **fixed-by-fork-C** |
| Receipts | Receipt exposes donor name (username) and payment reference only to the owner; email/organisation name are `null` (no leakage, but also an incomplete receipt — product decision). |

### Denial of service
| Threat | Assessment |
|---|---|
| Oversized AEIV body | Caddy `request_body max_size 1MB` on the webhook route (added); WAF already caps non-file JSON at 128 KB (`SecRequestBodyNoFilesLimit 131072`, Reject) — verified in a scratch container: a 2 MB body returns 403 before reaching the app. **fixed-by-fork-C** |
| Webhook flood | No edge rate-limit module exists in the image. Unsigned floods cost one HMAC; AEIV retries are not rate limited at all (cannot be starved). Recommend an in-app per-IP limiter only if abuse is seen. **needs-owner** |
| Provider-call amplification | Bounded per event (`MAX_PROVIDER_LOOKUPS = 6`); unbounded for `cancel` (F7). Reconciliation is batch/pause/stop-after-3-outages bounded. |
| Pool exhaustion | See "Minor". Donation creation is limited to `DONATION_MAX_PER_HOUR` and one open donation. |
| Reconciliation overlap | Two replicas can both run the job; `sync_donation` is idempotent, only wastes Razorpay calls (no advisory lock). low |

### Elevation of privilege
| Threat | Assessment |
|---|---|
| Refund by a donor | Only `POST /admin/donations/{id}/refund` behind `PlatformOperatorDep`; amount ≤ remaining (minus in-flight requests); idempotency key unique per donation; refund counts only when Razorpay reports `processed`. **ok** (static; operator auth dependency not read in depth) |
| Refund abuse via ambiguity | An ambiguous Razorpay timeout leaves the refund `requested`; `resolve_ambiguous_refunds` matches by the key in `notes` after 5 min, else marks failed. The in-flight amount stays committed meanwhile, so a second key cannot over-refund. **ok** |
| Enabling live money by accident | `donations_checkout_state`: a `rzp_live_` key is refused unless `DONATIONS_ALLOW_LIVE=true` (default false); unrecognised key prefixes are refused; templates ship `RAZORPAY_ENABLED=false`, `DONATIONS_ALLOW_LIVE=false`. Gate applies to `create_checkout` only (refunds and reconciliation with a live key still work, intentionally). **ok** |
| PayPal advertised early | `paypalEnabled` = `enabled and DONATIONS_PAYPAL_ENABLED` (default false). **ok** |
| SSRF | Razorpay base URL is a constant; ids interpolated into paths come from DB values or regex-validated hints (`^(order|pay|rfnd|disp)_[A-Za-z0-9]{6,40}$`); no user-controlled host. **ok** |
| SQL injection | All queries parameterised; the only string-built SQL fragments are constants (`_ids` replaces a literal `:v`, `updates` list of fixed column names). **ok** |

## Edge and configuration changes made by this fork

| File | Change | Verified |
|---|---|---|
| `infra/caddy/Caddyfile`, `Caddyfile.waf`, **`Caddyfile.internal`** (the file `docker-compose.prod.yml` actually mounts), `Caddyfile.internal.proposed` | SPA header CSP: `script-src 'self' https://checkout.razorpay.com`, `frame-src 'self' blob: https://api.razorpay.com https://checkout.razorpay.com`; AEIV webhook `request_body { max_size 1MB }`; `@rzdirect path */webhooks/razorpay */webhooks/razorpay/*` → 404 before the `/api/billing/*` proxy; `Cache-Control: no-store` on `/api/billing/*` | `caddy validate` → "Valid configuration" for all four (offline container, `--network none`); route order checked with `caddy adapt`; behaviour checked below |
| `.env.prod.example` | Razorpay + donation switches, no real values, webhook secret deliberately commented out; stale hosted-checkout text replaced | text only |
| `docker-compose.billing-staging.yml`, `services/billing-svc/.env.staging.example` | donation env passthrough, test-mode notes. (`services/**` file edited at the parent's staging request; placeholders and comments only — revert if undesired) | `docker compose config -q` rc 0 |
| `Makefile`, `docs/migration/rust/RUST_APPROVED_EXCEPTIONS.txt`, `scripts/ci/check-rust-first.test.sh`, `docs/deployment/rust-first.md` | pin auth/billing to Go/Python (F3) | policy script OK, 11/11 CI tests |

Behavioural test of the **real prod-mounted `Caddyfile.internal` + Coraza/CRS** in a scratch container with no network and no published port
(container removed afterwards):

| Request | Result |
|---|---|
| `POST /api/v1/integrations/aeiv/billing/webhook`, JSON with `order_…`/`pay_…`, `notes`, an email | passes the WAF and the route (503 = upstream absent in the sandbox, **not** 403) |
| same route, 2 MB body | 403 at the WAF (size limit) |
| `POST /api/billing/webhooks/razorpay` (and trailing slash, and `/api/auth/webhooks/razorpay`) | 404 |
| `/api/billing/internal/v1/billing/donations/pending` | 404 |
| `GET /api/billing/…/donations` | response carries `Cache-Control: no-store` |
| `GET /` | response carries the new CSP header |

Limits of that test: one hand-written event body (AEIV's real events are unavailable), upstreams unreachable, no Razorpay, CRS paranoia level
as configured. A real AEIV delivery must be re-tested in staging for WAF false positives.

## CSP decision (applies to `apps/web/index.html` meta **and** the three Caddy headers; keep them identical)

```
script-src 'self' https://checkout.razorpay.com;
frame-src  'self' blob: https://api.razorpay.com https://checkout.razorpay.com;
connect-src: unchanged on web ('self' https: wss: http://localhost:* ws://localhost:*) — already covers Razorpay's XHR/telemetry.
```
Desktop renderer (`apps/desktop/src/renderer/index.html`) uses `connect-src 'self' %CSP_CONNECT_SRC%` (no `https:`): if Checkout's own calls are
blocked there, add `https://api.razorpay.com https://lumberjack.razorpay.com` to the build-time connect list; a blocked telemetry call is non-fatal.
Not added (unverified): `https://cdn.razorpay.com` (reported by one integration for a risk-detection script), `checkout-static-next.razorpay.com`, `img-src` hosts.
`frame-ancestors 'none'`, `object-src 'none'`, `base-uri`, `form-action 'self'` and `X-Frame-Options: DENY` are untouched. No `COOP` header is set by the repo, so 3-D-Secure popups are not affected.

**Source honesty (F11):** I fetched four Razorpay docs pages (`razorpay.com/docs/payments/payment-gateway/web-integration/standard/`,
`…/integration-steps/`, `…/troubleshooting-faqs/`, `razorpay.com/docs/payments/faqs/`, fetched 2026-11-28): none mentions a CSP. Razorpay's own docs
therefore do **not** provide a host list. The list above comes from third-party integration reports found by web search (GitHub PRs/issues for
projects embedding Standard Checkout) and the Razorpay Magento issue showing a `connect-src` violation for `lumberjack.razorpay.com/v1/track`.
Confirm with a real **test-mode** checkout in a browser while watching the console for CSP violations; adjust only with exact origins.

## Not covered / limits

* No dynamic testing, no fuzzing, no dependency/CVE scan, no review of the frontend (`packages/**`), no review of the operator-auth dependency or the
  Go services.
* AEIV's contract, builder, signer, outbox and vectors were not available; every statement about AEIV's wire format is unverified.
* Rust code was read, not compiled (see `BLISSWORK_RUST_DONATION_PARITY_REPORT.md`).
