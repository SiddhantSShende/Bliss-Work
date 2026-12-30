# Microsoft Store payments compliance (policy 10.8) - BlissWork

Written 2026-12-23 (Microsoft Store remediation, package B5). Audit findings: MSA-16, MSA-17, MSA-18. Companion documents: [billing/AEIV_SUBSCRIPTION_INTEGRATION.md](billing/AEIV_SUBSCRIPTION_INTEGRATION.md) (wire contract, lifecycle, blockers), [legal/LEGAL_IDENTITY_AND_STORE_BLOCKERS.md](legal/LEGAL_IDENTITY_AND_STORE_BLOCKERS.md) (owner decisions on the legal text).

Audience: engineers and owners answering Microsoft Store policy 10.8 (payments) for the Windows submission. Status 2026-12-30: the verdict below is unchanged; the disclosure UI and the receiver are committed (`f47bfff4`) but their deployment and any live AEIV traffic are **Unverified** here. This file maps policy to implementation; the wire contract, lifecycle and AEIV blockers live in the billing document and are not repeated.

Labels used below: **QUOTED** = Microsoft's wording, copied from Microsoft Store Policies version 7.20 (publish date 2026-09-15, effective 2026-10-22, https://learn.microsoft.com/windows/apps/publish/store-policies, fetched 2026-12-23). **FACT** = verified in this repository (file named). **INTERPRETATION** = this document's reading of the policy; it is not a Microsoft ruling and only certification can confirm it. **OWNER** = needs a decision or action by the owners. **UNVERIFIED** = could not be checked from this host.

## 1. Verdict

**CONDITIONALLY COMPATIBLE with 10.8, not yet submittable on payments alone.** The design (non-game PC product, subscriptions sold by a third party through a browser hand-off, no card data in BlissWork) is of a kind the policy permits. Three things are missing that are not code: a price range disclosure (10.8.4), the Partner Center declaration (10.8.2), and proof that the live AEIV flow works end to end. A fourth point (what members are told before a trial ends) is a gap that remains open. See section 8.

No Microsoft Store billing is added, and the purchase path is not hidden by default.

## 2. How the flow works (FACT, from code and tests)

BlissWork has no plan picker, price or payment form (`packages/app/src/routes/Subscription.tsx`, file header). Organisation owners and administrators only; members see no billing UI.

1. **Status**: `GET /auth/billing/status` (`services/auth-svc/app/routes/billing.py`). Members get only `status` and `access`; admins get seats, dates, `billedBy` ("AEIV Global"), `canAddSeats`, a pending seat request.
2. **Upgrade / Renew / Manage / Billing history / Add seats**: `POST /auth/billing/handover` with `purpose` = `checkout` | `manage` | `add_seats` (+ `requested_seats` only with `add_seats`). The server re-verifies the admin in the database (`require_live_admin`), refuses while a complimentary grant is live (409 `COMPLIMENTARY_ACTIVE`) and when keys are not configured (503 `BILLING_NOT_CONFIGURED`), mints a 600 s HMAC-signed token (`billing/signing.mint_handover_token`, key id + secret from `AEIV_API_SECRETS`, unique `jti` recorded in `billing_handover_tokens`) and returns `{url, origin}`.
3. **Origin allow-list, two layers**: the client (`packages/app/src/lib/billingHandover.ts`) follows the URL only if it is https, has no credentials and has exactly the origin the server reported; in Electron, `billing:open-handover` (`apps/desktop/src/main/ipc-system.ts`, rule in `apps/desktop/src/shared/billing-handover.ts`) re-checks that the origin equals `AEIV_BILLING_ORIGIN` (default `https://aeivinternational.com`) and opens the SYSTEM browser. The web app navigates the same tab. Unchanged by this package.
4. **Checkout happens on the seller's website** (AEIV; payment processor behind it is AEIV's choice, notes say Razorpay). BlissWork never sees card data.
5. **Entitlement changes only on AEIV's signed server-to-server event** (or BlissWork's own signed pull of AEIV's snapshot). A browser return (`?billing=return`) proves nothing: the page polls BlissWork's own status and, after 30 s, asks the server to pull once.
6. **Receiver** `POST /v1/integrations/aeiv/billing/webhook` (`routes/aeiv_webhook.py`, `billing/signing.py`, `billing/events.py`): raw-body HMAC-SHA256 over `"<t>." + body`, key chosen by `X-AEIV-Key-Id`, constant-time compare, +/-300 s timestamp window, 401 and nothing stored on a bad signature, 503 when secrets are missing (AEIV retries), unique `event_id` insert with `ON CONFLICT DO NOTHING` (a duplicate is a 200 no-op), per-subscription `version` ordering (older = `stale`), a Razorpay-payment-id evidence gate (`pay_...`) before any access is granted, reused payment references refused.
7. **Lifecycle** (`billing/state_machine.py`, derived from stored facts and the clock, never "last event"): trial 7 days / 9 members; paid ACTIVE; RENEWAL_DUE for the last 3 days (one reminder to admins); grace of 48 h after the end (PAYMENT_PENDING, or PAST_DUE when AEIV reports a failed payment); SUSPENDED (members cannot use the workspace, administrators are confined to billing); DELETION_PENDING from the end + 6 days with a 24 h warning; deletion eligible at the end + 7 days, done only by an executor that is dry-run by default, **unscheduled**, and blocked by a backup-verification gate nothing satisfies in production today. Cancellation keeps access to the period end. A refund is recorded and a human alerted; access is not changed. A verified payment before deletion restores the organisation.

### Test evidence (run 2026-12-23, this package)

Command: `tools/dev/python-svc-sandbox.sh auth-svc tests/test_aeiv_signing.py tests/test_billing_state_machine.py tests/test_subscription_expiry_and_evidence.py tests/test_suspension_middleware.py tests/test_internal_org_entitlement.py tests/test_aeiv_deleted_resolution.py tests/integration/test_aeiv_billing.py tests/integration/test_aeiv_payment_verification.py tests/integration/test_aeiv_seat_purchase.py tests/integration/test_subscription_lifecycle.py tests/integration/test_billing_lifecycle.py tests/integration/test_billing_seats.py tests/integration/test_org_suspension.py tests/integration/test_aeiv_non_subscription_events.py tests/integration/test_complimentary.py tests/integration/test_aeiv_seat_recovery.py -p no:warnings` -> **413 passed, 0 failed, 0 skipped** (153 s; disposable Postgres 17 + Redis 7.4, network-isolated). Covers: signature accept/reject and malformed headers, replay window, duplicate event no-op, out-of-order/stale, handover token minting and audit, non-admin refusal, suspended-org admin still reaches billing, handover 503 without keys, complimentary refusal, PAST_DUE keeps access until suspension, renewal during suspension restores, cancellation to period end, refund recorded without state change, expiry and lockout, evidence gate, seat purchases incl. duplicate delivery and recovery. These tests run against the in-repo simulator (`tests/aeiv_sim.py`); **no test has ever run against a real AEIV.**

Client: see the package report (`work/B5-payments.md`) for exact vitest counts.

## 3. Policy mapping

### 10.8 and 10.8.1 (applicability, third-party purchase API)

QUOTED (10.8): "If your product includes in-product purchase, subscriptions, virtual currency, billing functionality or captures financial information, the following requirements apply:"

QUOTED (10.8.1): "Non-game products made available on PC devices may either use a secure third-party purchase API or the Microsoft Store in-product purchase API for in-app purchases of digital items or services that are consumed or used within the product."

(The mandatory Microsoft Store API in 10.8.1 applies to "(a) Games ..." and "(b) Products offered on XBOX consoles".)

INTERPRETATION: BlissWork is a non-game product shipped to PC devices; it is not required to use the Store API. Whether a browser hand-off to a seller's checkout counts as "a secure third-party purchase API" is not stated by Microsoft; the conservative reading, which this package follows, is to treat it as one and meet and declare every 10.8.2 condition.

### 10.8.2 (conditions when a third-party purchase API is used)

QUOTED: "In cases where your product's use of a secure third-party purchase API is allowed or required, the following requirements apply:
- At the time of the transaction or when you collect any payment or financial information from the customer, your product must identify the commerce transaction provider, authenticate the user, and obtain the user's confirmation of the transaction.
- Your product can offer the user the ability to permanently remain authenticated, but the user must have the ability to either require an authentication on every transaction or to turn off in-product transactions.
- If your product collects credit card information or uses a third-party payment processor that collects credit card information, the payment processing must meet the current PCI Data Security Standard (PCI DSS).
- If your product requires user registration or payment transaction experience at install, it must take place in the product's in-app experience. After installation of your product is completed, users may be directed to a browser to complete registration or transactions.
- You must note the use of a secure third-party purchase API in Partner Center during the submission process.
- ..."

| Condition | Status | Basis |
|---|---|---|
| Identify the commerce transaction provider | **Met in the product** (new disclosure + existing badge). | FACT: "Billed by AEIV Global" badge (`subscription.json: billedBy`, server `billedBy`), the existing hint under the buttons, the add-seats dialog ("Continue to AEIV"), and the new "How billing works" section that names the seller from the same server value. |
| Authenticate the user | **Met for BlissWork's side.** | FACT: only signed-in owners/admins; `require_org_admin` + `require_live_admin` (database re-check, not just the JWT claim) + same-origin enforcement on the handover; the hand-over token is signed, expires in 600 s, carries the org and admin identity. What AEIV does to authenticate at its checkout is **UNVERIFIED** (AEIV side). |
| Obtain the user's confirmation of the transaction | **On the seller's site, UNVERIFIED.** | In-app: nothing is charged by clicking a button; "Add seats" asks for an explicit count and a "Continue to AEIV" confirmation; checkout and payment confirmation are AEIV's (AEIV-reported: Razorpay-hosted). The live flow has never carried a real payment. |
| Require authentication per transaction, or turn off in-product transactions | **Partly.** | Each purchase needs a fresh signed token minted for a live admin session; there is no "stay signed in to purchase" mode. There is no per-user or build-level switch to turn off in-product transactions (section 5). INTERPRETATION. |
| PCI DSS | **BlissWork handles no card data (FACT, see below); PCI compliance is AEIV's / the processor's.** | See section 6. A PCI attestation from AEIV/Razorpay is **OWNER**-obtained, not in this repo. |
| Registration / payment at install in-app; browser only after install | **Met.** | FACT: sign-up and the 7-day trial are in-app; nothing requires payment at install; purchases are reached from Settings after installation and open the browser. |
| Note the use of a third-party purchase API in Partner Center | **OWNER, not done.** | Section 7. |

### 10.8.4 (purchase information and trials)

QUOTED: "Your product and its associated metadata must provide information about the types of in-product purchases offered and the range of prices. You may not mislead customers and must be clear about the nature of your in-product promotions and offerings including the scope and terms of any trial experiences. If your product restricts access to user-created content during or after a trial, you must notify users in advance. In addition, your product must make it clear to users that they are initiating a purchase option in the product."

| Requirement | Status |
|---|---|
| Types of purchases offered | **Done in product** (new section: upgrade, renew, add seats; seats are sold by the seller, per billing period). The Store listing text is OWNER. |
| **Range of prices** in the product and in the metadata | **NOT MET - OWNER BLOCKER.** BlissWork owns no price and the repository contains none. The AEIV public page was observed on 2026-12-04 showing "USD 4 / 36 per seat" (monthly / annual SKUs `BLISS_SEAT_MONTHLY`, `BLISS_SEAT_ANNUAL`, tiers from 10 seats; `docs/billing/AEIV_SUBSCRIPTION_INTEGRATION.md`), AEIV-controlled and not re-verified, so it is **not** copied into the product. The owners and AEIV must supply the authoritative range (and currency/tax statement) for (a) the Store listing and (b) one in-app sentence. Once supplied, add it to `subscription.json: disclosure` (all 9 locales) - the placement is the "How billing works" section. |
| Trial scope and terms | **Partly.** The Subscription screen (admins) states the trial end date and what happens afterwards. The trial terms (7 days, up to 9 members) are server policy (`billing/policy.py`) and should also be stated in the Store listing (OWNER). |
| "If your product restricts access to user-created content during or after a trial, you must notify users in advance" | **GAP.** After a trial, the workspace is suspended and members cannot use it (their content is inaccessible). Only administrators see billing banners, the left-rail indicator and the renewal-reminder notification; **ordinary members receive no advance notice** (the member-visible status endpoint exposes only `status`/`access`, and members see no billing UI). Not changed here because it needs a server DTO and a member-facing UI change (auth-svc billing and a shared banner), outside this package. Recommended: show a members-visible, non-interactive notice during the last days of a trial/paid period. Until then the disclosure should also be in the Store listing and in the Terms (B3a text). OWNER/engineering decision. |
| Make clear the user is initiating a purchase | **Done.** Buttons are "Upgrade"/"Renew"/"Add seats", the hint and disclosure state they open the seller's website, and "Add seats" has a confirmation dialog ("Continue to AEIV"); nothing is charged inside BlissWork. |

### 10.8.6 (subscriptions)

QUOTED: "Non-game products made available on PC devices may either use a secure third-party or the Microsoft recurring billing API to bill for subscriptions of digital goods or services, and the following guidelines apply:
- You may add value to a subscription but may not remove value for users who have previously purchased it.
- If you discontinue an active subscription, you must continue to provide purchased digital goods or services until the subscription expires."

FACT / INTERPRETATION: a cancellation keeps full access to the end of the paid period (`test_cancellation_keeps_access_to_period_end_then_cancelled_then_suspended`); a refund does not change access; AEIV's `subscription.deleted` does not cut the stored paid period (`events._apply_deleted`); the 48 h grace and the suspension happen only after the paid period has ended without renewal. Nothing in the repository removes value from a paid-up subscription. Residual: a payment that arrives after the permanent deletion cannot be restored (documented accepted risk in the integration document); the deletion executor is not scheduled in production today.

### 10.5.1 (privacy policy; relevant to payments)

QUOTED: "Your privacy policy must inform users of the Personal Information accessed, collected or transmitted by your product, how that information is used, stored and secured, and indicate the types of parties to whom it is disclosed."

FACT: the hand-over token sent to AEIV carries organisation id and name, admin user id and admin e-mail (`routes/billing.py`, `signing.mint_handover_token`). That is Personal Information disclosed to the seller. B3a's text should say so (section 9).

## 4. What the user sees (this package)

On Settings -> Subscription (`packages/app/src/routes/Subscription.tsx`, `packages/app/src/features/BillingDisclosure.tsx`; keys `subscription.json: disclosure.*`, 9 locales):

- A "How billing works" section, always shown: who sells (server `billedBy`, i.e. "AEIV Global"), that BlissWork does not receive or store card or payment details, that Upgrade/Renew/Add seats open the seller's website in the user's browser where price, billing period, taxes, renewal and cancellation terms are shown before paying, that paid subscriptions renew automatically at the end of each period until cancelled, how to cancel or see invoices (Manage / Billing history -> the seller's page; takes effect at the end of the paid period), what happens after a trial or subscription ends unrenewed (short grace period, then suspension - members locked out, admins can still open the page - then permanent deletion unless renewed; dates shown once they apply), and links to the Terms of Service and Privacy Policy (`LEGAL_URLS` from `packages/shared/src/legal.ts`, via the existing `LegalLinks` component).
- Next to every trial/expiry/lockout banner that points at billing: one line "Checkout opens in your browser on <seller>'s website. The price and renewal terms are shown there before you pay."
- No price (see 10.8.4).
- The grace/deletion periods are not hard-coded in the strings (they are server configuration); the dates appear in the banner when they apply.

Statements that rest on AEIV rather than on BlissWork and that the owners must confirm before submission: "renew automatically until cancelled" (AEIV sells Razorpay subscriptions; auto-renewal terms are AEIV's) and "cancellation takes effect at the end of the paid period" (BlissWork's side is verified; the AEIV Manage page is **404 as of the 2026-12-04 observation**, re-check).

## 5. Purchase actions in the EXE distribution (MSA-17)

BlissWork is distributed as the signed Electron EXE installer (not MSIX), so the running app cannot tell a Microsoft-Store-listed install from a direct download. **Nothing in the product detects a "Store build", and no build switch hides the purchase actions**: Upgrade, Renew, Manage, Billing history and Add seats are always shown to organisation administrators, each opening the seller's website in the browser (section 2).

- Whether Microsoft will accept that hand-off is the certifiers' judgement (section 3, INTERPRETATION); the in-product disclosure (section 4) and the Partner Center declaration (section 7) are what this repository can provide.
- If certification objects, the smallest change is a build-time flag that hides the three purchase-initiating buttons (status, expiry notices, Manage and Billing history would stay). It is not implemented; it is an owner decision after feedback.
- **Why not the remote feature catalogue.** `packages/app/src/lib/featureControl/catalogue.ts` and `services/auth-svc/app/feature_control/catalogue.py` state that billing management is "never remotely hideable" (sign-out, MFA, organisation and billing live there), and `catalogue.test.ts` asserts it. A remotely switchable purchase flag would reverse that deliberate safety rule.
- Hiding a button is not an enforcement control: `/auth/billing/handover` still accepts the request server-side.

## 6. PCI scope statement (what is verifiable)

FACT (grep of `services/auth-svc/app`, `packages/app/src`, `packages/shared/src`, `apps/desktop/src`, `rust-services/billing-svc/src`, `services/billing-svc/app`, 2026-12-23): no field, parameter, table column, form or log statement handles a card number, CVV/CVC, cardholder name or expiry; the clients embed no payment widget or Razorpay checkout script; the only payment identifier stored is a payment *reference* (`pay_...`) used as evidence (`billing/snapshot_rules.py`), and amounts/currency as integers. The Subscription screen contains no payment form. The decommissioned `billing-svc` (INR credit purchases, opt-in profile) talks to Razorpay server-side by order id and signature; it also handles no card data, is not in the default compose file, and has no client UI (`billing.json` strings are unused; see MSA cleanup note below).

Therefore BlissWork's own PCI scope is limited to not receiving card data. It is **not** a statement that AEIV or Razorpay is PCI DSS compliant; that attestation must be obtained from them (OWNER).

Cleanup note (not done here, not a payments defect): `packages/app/src/i18n/locales/*/billing.json` still holds unused "Credits & Billing / Buy credits" strings from the removed credit gateway; the audit lists removing them as a P3 item.

## 7. Partner Center steps for the owners

1. Policy 10.8.2 requires: "You must note the use of a secure third-party purchase API in Partner Center during the submission process." Microsoft's policy text does not name the field. **Verify in Partner Center** where the submission lets you add this (the likely place is the free-text "Notes for certification" of the submission; this was not confirmed from Microsoft documentation and must not be assumed).
2. Suggested wording for that note (edit after confirming the facts in section 8): "BlissWork is a team collaboration app. Organisation subscriptions are sold and billed by AEIV Global on its own website; the app opens that website in the user's default browser after sign-in (Settings > Subscription) and processes no card data. Billing is not done through the Microsoft Store. The 7-day trial needs no payment. Reviewer: see the certification access instructions for a test organisation; purchase is not required to review the app."
3. State the price range and the trial terms in the Store listing (10.8.4) once the owners have them.
4. Submit from a **company** account if the product "requires financial account information" for primary functionality (10.8.3 text: "If your product requires financial account information, you must submit that product from a company account type."). INTERPRETATION: BlissWork itself requires none, but the publisher identity is a separate owner decision (see `docs/legal/LEGAL_IDENTITY_AND_STORE_BLOCKERS.md`, I-1/I-2).
5. Decide whether the purchase actions must be hidden if certification objects (section 5).

## 8. Owner blockers and open items

| # | Item | Why it matters | Who |
|---|---|---|---|
| P-1 | **Price range** (and currency/tax statement) for the Store listing and for one in-app sentence | 10.8.4 requires it in the product and metadata; the repository has no authoritative price | Owners + AEIV |
| P-2 | **Merchant legal name and relationship**: existing legal text says "AEIV Global Private Limited"; the app badge says "AEIV Global"; the Store publisher is a different name | 10.8.2 "identify the commerce transaction provider"; Terms/Privacy must name the same entity | Owners (see I-2, I-8 in the legal blockers file) |
| P-3 | **AEIV agreement**: BlissWork's wire contract was authored by BlissWork; AEIV "has not agreed to it" per the integration document, and AEIV's own report lists deviations and 0 of 11 handoff tests run | the receiver proves only that BlissWork's side behaves as designed against a simulator | Owners + AEIV |
| P-4 | **Production state**: per the 2026-12-04/12-07/12-08 audit documents the billing-sync timer, the deletion executor and backups are not installed; the AEIV secrets were configured 2026-12-08 but no real event has ever been received (`billing_events` 0 rows at the time); the public `app` DNS path was an open owner action; migrations 0041-0044 were applied per the same document. Not re-checked here (no production access by rule). | A reviewer who clicks Upgrade must reach a working AEIV page; an unconfigured server shows "Billing isn't set up for this workspace yet" | Owners / operator |
| P-5 | **Live receiver unproven**: no test against a real AEIV; AEIV's `test-vectors.json` never received; the outbound POST-with-body signature unverified; Razorpay live-key 401 on AEIV was open | MSA-18 stays open until a real (test-mode) payment activates a subscription end to end | Owners + AEIV |
| P-6 | **Auto-renewal and cancellation facts**: confirm AEIV's checkout renews automatically until cancelled and that its Manage page exists (404 on 2026-12-04) | the disclosure states both | AEIV |
| P-7 | **PCI evidence**: obtain AEIV's / the processor's PCI DSS attestation | 10.8.2 | Owners |
| P-8 | **Members' advance notice before a trial ends** (10.8.4) | gap described in section 3 | Engineering + owners |
| P-9 | **Partner Center declaration** (section 7) and the decision in section 5 | 10.8.2 | Owners |
| P-10 | **Lapse/deletion wording**: the disclosure and the Terms describe suspension then permanent deletion; the deletion executor is dry-run and unscheduled in production. State only what will actually happen. | accuracy of the disclosure | Owners |
| P-11 | Translations of the new strings were written by the engineering assistant; the other 8 locales **need native review** | quality | Owners |

## 9. Facts for the legal text (B3a)

- Seller / merchant of record for subscriptions: AEIV Global (the exact string the app shows: `Billed by AEIV Global`; existing legal text: "AEIV Global Private Limited"; **unconfirmed** by the owners). Not Microsoft, not BlissWork's own checkout, not Stripe/Paddle.
- Checkout, price, tax, billing period, renewal, cancellation and refund terms are on the seller's website; BlissWork displays none of them.
- What BlissWork sends to the seller on hand-over: organisation id and name, the admin's user id and e-mail, the purpose, a token id and times, and the return URL. What it receives back: signed subscription state (status, plan, seats, period dates, a payment reference, refund summary), never card data.
- What the receiver proves: that an event was signed by a key BlissWork shares with the sender, is fresh (+/-5 min), is not a duplicate, is the newest version, and carries a Razorpay payment reference. It does not prove AEIV's side is operating; **everything is simulator-tested only**.
- Lifecycle as implemented (verify what will run in production before publishing): grace 48 h after the paid end, suspension, permanent deletion eligible 7 days after the end with a 24 h warning, restore on payment; cancellation to the period end; refunds recorded, access decided by a human.
- Paid subscriptions renew automatically (AEIV-controlled; P-6).

## 10. Verification and limits of this work

Run: auth-svc billing/entitlement/receiver suites in the disposable sandbox (the whole auth-svc suite passed again on 2026-12-23: 2240 passed, 7 skipped); the Subscription disclosure tests in the scratch mirror. Not done: any real transaction, any call to AEIV or Razorpay, any production read, any Windows run of the installed EXE.

## 11. Related documentation

[operations/MICROSOFT_STORE_READINESS.md](operations/MICROSOFT_STORE_READINESS.md) (Store index and verdict) · [billing/AEIV_SUBSCRIPTION_INTEGRATION.md](billing/AEIV_SUBSCRIPTION_INTEGRATION.md) · [legal/LEGAL_IDENTITY_AND_STORE_BLOCKERS.md](legal/LEGAL_IDENTITY_AND_STORE_BLOCKERS.md) (I-1, I-2, I-8) · [billing/BILLING_SVC_DECOMMISSIONING_REPORT.md](billing/BILLING_SVC_DECOMMISSIONING_REPORT.md) (section 6 refers to the decommissioned `billing-svc`; in the tree it is absent from `docker-compose.prod.yml` per the comment near line 1324).

Last verified 2026-12-30: every file and test path cited above exists in the tree (checked by `ls`); policy text and AEIV-side statements were not re-fetched and remain dated 2026-12-23 / 2026-12-04 observations.
