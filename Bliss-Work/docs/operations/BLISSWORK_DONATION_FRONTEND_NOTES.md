# BlissWork donations: frontend notes (fork B, 2026-11-28)

Scope: `packages/app`, `packages/shared`, `apps/web` + `apps/desktop` renderer `index.html` only. No commits, no deploys,
no real Razorpay traffic. Contract source: `BLISSWORK_DONATION_IMPLEMENTATION_TRACKER.md` (HTTP contract table).

## What the donor sees (Settings -> Donate to BlissWork)
| State | Trigger | UI |
|---|---|---|
| unavailable (keyed on `reason`) | `GET donations/config` `enabled:false` / config error / billing not configured | honest text per reason (`not_configured`, `disabled`, `live_not_authorised`, anything else = generic); all inputs + Donate disabled; nothing is created |
| loading config | config in flight | Donate disabled, no message |
| ready | `enabled:true` | presets from `presetsUsd` + Custom; Donate `$x.xx` |
| starting | create + order + checkout.js load | button "Opening secure checkout..." disabled; `inFlight` ref blocks double submit |
| checkout | Razorpay modal open | button "Payment in progress..." disabled; panel cannot be closed (Esc/backdrop/X ignored) |
| verifying | Checkout `handler` | "Confirming your payment..." - **not success** |
| pending | server answered `pending`/`processing`, or verify unreachable/400 | "Waiting for the payment provider..."; polls `POST /refresh` with 1.5x backoff (cap 4x), bounded by `maxMs` (default 3 s start, 60 s total) |
| timeout | poll bound hit | "still waiting... history will update" + "Check again" |
| success | server returns `completed` (or a later paid state) | thank-you + receipt panel (amount, status, reference, date, Download receipt); history re-fetched |
| failed | `payment.failed` / server `failed` | "payment was not completed, you can try again"; retry reuses the same donation (same Idempotency-Key) |
| cancelled | `ondismiss` -> `POST /cancel` | "Payment cancelled. No payment was taken." only if the server says so; if the server says paid, the paid state is shown instead |

Success is set **only** from a backend donation body. Checkout's callback only moves the UI to "verifying". A stale
Checkout callback from an earlier attempt is ignored (attempt identity).

## Requirement map
- Presets 1/5/10/25 + custom, USD, min/max from config: `settingsSupportValidation.ts` `parseDonationAmountCents` (regex on the text, integer cents, no float math, max 2 decimals, `Number.isSafeInteger` guard). Request body still carries dollars (`cents / 100`, the single float conversion, e.g. 12.34) because that is the backend's `amountUsd` field.
- Donate enabled only when `config.enabled`: `donationsEnabled` in `SettingsSupport.tsx`.
- checkout.js loaded on demand only, one tag, retry-safe: `lib/razorpayCheckout.ts`. Options passed to `new Razorpay`: exactly `key, order_id, amount, currency, name, description, prefill, theme, handler, modal` (asserted by test).
- Unavailable-vs-provider-down: `ApiError.domainCode` `DONATION_PROVIDER_UNAVAILABLE` vs `DONATIONS_NOT_CONFIGURED`.
- Created donation already decided (same key returned a paid/cancelled row): shown from the server, Checkout not opened.
- PayPal: rendered only when `config.paypalEnabled === true`. Default copy never mentions PayPal or AEIV.
- Receipt: `GET /donations/{id}/receipt` -> client-built HTML file (`donationReceiptFile.ts`); button only for `receiptAvailable` or paid statuses (`completed, partially_refunded, refunded, disputed`).
- AEIV hosted checkout removed from the web client: `donationHandover`, `donationAvailability`, `startDonationHandover`, `billingDonationLimits`, `aeivReference` are gone (subscription/checkout handover untouched). `apps/desktop/src/shared/billing-handover.ts` still allows AEIV's origin: that is the subscription handover and was kept.
- i18n: `settings.json` x9 (the previous session had only touched `auth.json`, so the donate strings still said "processed by AEIV International"). Removed `handoverFailed`, `continuePayment`, `resumedExisting`; added 20 keys. **en is authoritative; de/es/fr/pt/ja/ko/zh/hi are my translations, not reviewed by a native speaker.**

## API shapes the client expects (billing-svc must match)
All under `/api/v1/billing`, Bearer JWT. Errors: standard envelope `{error:{code,message,requestId}}`; the client reads `code` outside the platform vocabulary into `ApiError.domainCode`.
- `GET /donations/config` -> `{enabled:bool(required), reason?:string|null, currency, minUsd, maxUsd, presetsUsd:number[], razorpayKeyId?, mode?, paypalEnabled}`; everything but `enabled` defaults safely.
- `POST /donations` body `{amountUsd:number}`, header `Idempotency-Key` -> Donation (201).
- `POST /donations/{id}/checkout` (no body) -> `{donationId, orderId, keyId, amountMinor:int>0, currency, name, description, prefill:{name?,email?}, status?}`.
- `POST /donations/{id}/verify` body `{razorpayOrderId, razorpayPaymentId, razorpaySignature}` -> Donation. `/refresh`, `/cancel` (no body) -> Donation.
- `GET /donations?limit=&before=` -> Donation[]; `GET /donations/{id}` -> Donation.
- `GET /donations/{id}/receipt` -> `{receiptNumber, donationId, status, amountMinor, amountRefundedMinor, currency, paidAt, transactionReference, issuer, donor:{name?,email?}, organizationName?}`.
- Donation: `{id, status in [pending,processing,completed,failed,cancelled,partially_refunded,refunded,disputed], amountUsd:string, amountMinor:int>0, currency, amountRefundedMinor, transactionReference, createdAt, completedAt, updatedAt, provider:string, failureReason, disputeStatus, receiptAvailable, hasOrder}` (last four optional/defaulted). **`amountUsd` must be a string ("5.00")**; an unknown `status` is rejected client-side (502, never shown as success).
- Status codes the UI branches on: create/checkout 429 (rate), 503 + `DONATIONS_NOT_CONFIGURED`, 503 + `DONATION_PROVIDER_UNAVAILABLE`, 409 (not payable -> next attempt gets a new key), 422 (generic message with server text); verify 400 = bad signature (treated as "not paid yet", keeps polling).
- Contract note for billing-svc: the legacy `payment_provider='aeiv'` open-donation 409 in `routes/donations.py` would show the "can no longer be paid" text for a *create*; drop that guard for `razorpay_usd`.

## Tests (run in Docker `node:22-bookworm-slim`, scratch copy of the workspace, `npm ci` there)
Results (executed, 2026-11-28): donation suites 3 files / 91 tests pass (`SettingsSupport.test.tsx` 76, `razorpayCheckout.test.ts` 6, `billingHandover.test.ts` 9); `client.donations.test.ts` 26/26 pass; eslint clean on all donation files; `check-locales.mjs` OK (8 locales match English, 3207 keys). Full `packages/app` suite (`--maxWorkers=2`; the default pool was OOM-killed at 4 GB): 2723 pass / 17 fail in 5 files, none donation-related (see Not verified). Files: `packages/app/src/features/SettingsSupport.test.tsx` (rewritten: 76 tests incl. config states, custom amount, success-only-after-server, pending+polling+bound, 400 signature, failure+retry, dismiss/cancel, paid-before-close race, double submit, idempotency-key reuse, each error status, checkout.js load failure, 8 status labels, receipt download, history refresh, language switch), `packages/app/src/lib/razorpayCheckout.test.ts` (new, 6), `packages/shared/src/api/client.donations.test.ts` (rewritten, 26 contract tests).

## Not verified
- A real Razorpay Checkout in a real browser (iframe, focus handling with the app's Modal focus trap, mobile/desktop webview) was **not** exercised; the tests use a fake `window.Razorpay`.
- CSP: `apps/web/index.html` and `apps/desktop/src/renderer/index.html` now allow `https://checkout.razorpay.com` (script-src) and `https://api.razorpay.com https://checkout.razorpay.com` (frame-src). The edge Caddy header CSP must allow the same; Razorpay's checkout.js may also need `connect-src`/`img-src` entries (e.g. api/lumberjack/cdn.razorpay.com) - confirm in a browser console against staging. The desktop `connect-src` is templated (`%CSP_CONNECT_SRC%`).
- Translations (above) and the Hindi/Japanese/Korean/Chinese wording in particular.
- Typecheck: `packages/shared` clean; `packages/app` shows 5 errors in files I did not touch (`InviteImportDialog.test.tsx`, `activitySpans.chain.test.ts` which needs `apps/desktop` absent from the scratch copy).
- 3 `packages/shared` tests read Go sources under `services/` (absent in the scratch copy) and fail only there.
- Full `packages/app` run: 17 failures / 5 files, all outside the donation work: `activitySpans.chain`, `rtcTuning.contract`, `themeInit`, `noOfficeReaders` (16 tests) fail only because the scratch copy lacks `apps/desktop`, `services/messaging-svc/testdata`, `apps/web/public`, and the repo-wide scan input; `Settings.theme.test.tsx` ("Contact card appears above Theme") fails because `Settings.tsx` renders Contact (line 179) below Theme (line 89) - identical at HEAD, so it predates this work and I did not change it.
- Cleanup: the scratch workspace (`<scratchpad>/fe`, ~300 MB, root-owned because `npm ci` ran in Docker) was NOT deleted: the removal was blocked by a safety check. Delete it with `sudo rm -rf` or a `docker run --rm -v <scratchpad>:/s node:22-bookworm-slim rm -rf /s/fe`.
