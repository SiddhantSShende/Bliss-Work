# AEIV / Razorpay configuration: Friday 2026-12-04 reconciled with production

Date: 2026-12-07. Read-only. Secret values were never printed or stored: variables were compared by **name, set/empty state, and value equality (hash compare, nothing shown)**; transcripts were scanned with masking. No configuration, container, webhook or payment was touched. Public AEIV URLs were probed with plain unauthenticated GETs (status code and content type only).

Labels: **FACT** observed; **INFER** reasoned; **UNVERIFIED** not reachable from this VM.

---

## 0. Bottom line

1. **Friday did configure things, and part of it reached production.** The *non-secret* AEIV settings (`BLISSWORK_APP_URL`, `AEIV_BILLING_ORIGIN`, `AEIV_BILLING_PAGE_URL`) were written to `.env.prod` on 2026-12-04 at 07:56:56 UTC and are inside the running auth-svc containers. BlissWork's own Razorpay key id / key secret / webhook secret were also in `.env.prod` that day (at least from 05:52 UTC) but **were deleted again on 2026-12-05 at about 07:00 UTC** and are not in any running container.
2. **The two AEIV authentication secrets (`AEIV_EVENT_SECRETS`, `AEIV_API_SECRETS`) were never configured anywhere on this VM.** The Friday edit says so in its own comment: they were deliberately *not* set because the AEIV contract/base URL was unconfirmed. My previous audit was right about the result, but it did not explain that Friday's work was real and partial.
3. **Even with the secrets, the flow could not complete today**, because AEIV's *production* site does not serve the BlissWork integration endpoints (HTML 404 on the pull API, and no hand-over/`manage` route). AEIV's implementation sits on an uncommitted feature branch that is not deployed.
4. **The flow stops at its very first BlissWork hop**: the Subscribe button. `POST /auth/billing/handover` answers 503 because `AEIV_API_SECRETS` is empty.

---

## 1. What was configured on Friday, where, and whether it reached production

Reconstructed from the dated `.env.prod` backups the sessions left, plus session transcripts (masked). Snapshot dates are the files' own modification times, which `cp -p` preserved.

| Time (UTC) | Event | Evidence |
|---|---|---|
| Fri 12-04 ≤05:52:48 | `.env.prod` **already contains** `RAZORPAY_KEY_ID` (a `rzp_live_` key), `RAZORPAY_KEY_SECRET`, `RAZORPAY_WEBHOOK_SECRET`, plus a pasted block `DATABASE_URL`(empty), `PUBLIC_BASE_URL=http://localhost:3000/billing`, `PAYMENTS_ENABLED=true`, `ENABLE_HSTS` (stored as `NABLE_HSTS`, a typo). Its comments read like a different application's env (`/payments/*`, "Standard Checkout"), i.e. the Razorpay block looks pasted in from the AEIV-style app. | backup `~/backups/payment-config-2026-12-04/env.prod.before` (mtime 05:52:48) |
| Fri 12-04 05:56-07:07 | read-only audits record: Razorpay keys present, webhook secret in `.env.prod` but **absent from the containers** (added after they started), `AEIV_EVENT_SECRETS` unset | session `3dfc85b7`, memory note |
| **Fri 12-04 07:56:56** | The "payment-config" session appends exactly three lines to `.env.prod`: `BLISSWORK_APP_URL=https://app.blissworknetwork.com`, `AEIV_BILLING_ORIGIN=https://aeivinternational.com`, `AEIV_BILLING_PAGE_URL=https://aeivinternational.com/billing/blisswork`, with this comment verbatim in spirit: *"The two secrets (AEIV_API_SECRETS / AEIV_EVENT_SECRETS) and AEIV_API_BASE are deliberately NOT set: the AEIV API contract/base URL is unconfirmed."* It also records the AEIV webhook URL as reference only. | transcript `1709f210` 07:56:56; name-diff of the two snapshots shows exactly +3 names, no value changes |
| Fri 12-04 | No git commit on Friday (the only recent commits are 12-05 06:53-07:31). No deploy or restart on Friday: containers were created on 12-05. | `git log`; `docker inspect` |
| Sat 12-05 06:32 | `.env.prod` still has all of the above plus WS limits edited | snapshot mtime 06:32 |
| **Sat 12-05 ≈07:00:20** | A single contiguous **19-line block (lines 58-76) is deleted from `.env.prod`**: the Razorpay explanation comments, `RAZORPAY_KEY_ID`, `RAZORPAY_KEY_SECRET`, `RAZORPAY_WEBHOOK_SECRET`, `DATABASE_URL`, the localhost `PUBLIC_BASE_URL`, `PAYMENTS_ENABLED`, the mistyped HSTS line. No tool call in any session transcript performs that deletion (only a `sed` that changed the PUBLIC_BASE_URL value at 06:59), so **INFER: it was a manual editor change**, in the same minutes as the donation-removal/"deployment error" work. | snapshots S2 vs S3 (names, line ranges) |
| Sat 12-05 07:01 / 07:04 | `PUBLIC_BASE_URL=https://app.blissworknetwork.com` and `DEPLOY_PUBLIC_IPS` re-added; file last written 07:04:25 | transcripts, snapshot diff |
| Sat 12-05 07:21 | `make prod-deploy` recreated auth-svc, billing-svc and the rest, **after** the last `.env.prod` write; the deploy then rolled back to `3d28c0ce` with the same `.env.prod` | container `Created` = 07:21:10; compose labels |

**Reached production?**
- Non-secret AEIV settings: **yes**. In both auth-svc replicas: `BLISSWORK_APP_URL=https://app.blissworknetwork.com`, `AEIV_BILLING_ORIGIN=https://aeivinternational.com`, `AEIV_BILLING_PAGE_URL=https://aeivinternational.com/billing/blisswork`. `AEIV_API_BASE` is not set, so the code default `https://aeivinternational.com/billing/api/integrations/blisswork` applies.
- Razorpay key/secret/webhook secret: **briefly in the file, never in a container that is running now** (billing-svc has no `RAZORPAY_*` variable). They were removed from `.env.prod` before the 12-05 recreate.
- AEIV event/API secrets: **never**.

---

## 2. The credentials, separated

| | Credential | Needed for | Where it is stored now | In running containers? |
|---|---|---|---|---|
| **A** | Razorpay **Key ID + Key Secret** (BlissWork's own; key id is `rzp_live_`) | Only the removed donation flow (billing-svc). **Not used by subscriptions**: AEIV owns Razorpay for subscriptions | **Not in the live `.env.prod`.** Still on disk, in plaintext, in three owner-only backup copies: `~/backups/payment-config-2026-12-04/env.prod.before`, `~/backups/capacity-limits-2026-12-05/env.prod.before`, `~/env-backups/.env.prod.bak-pre-publicbaseurl-20261205` (all mode 0600, same values in all three). An older, different pair is in `~/rnr-backups/env.prod.before-extmail.101833` (2026-11-12) | No |
| **B** | Razorpay **Webhook Secret** (BlissWork's own) | Only for BlissWork verifying a Razorpay webhook it receives directly. By design BlissWork has **no** Razorpay webhook receiver: the account's single registered webhook is AEIV's (`https://aeivinternational.com/billing/api/webhooks/razorpay`); `billing-svc`'s direct receiver is off and Caddy 404s it | Same three backup copies; not in live `.env.prod` | No |
| **C** | **AEIV → BlissWork event secret** (`AEIV_EVENT_SECRETS`, format `kid:secret`, ≥32 chars; AEIV names it `AEIV_TO_BLISSWORK_SECRETS`) | HMAC verification of `POST /api/v1/integrations/aeiv/billing/webhook` | **Nowhere on this VM** | No: parsed count 0 in both replicas |
| **D** | **BlissWork → AEIV API secret** (`AEIV_API_SECRETS`; AEIV names it `BLISSWORK_TO_AEIV_SECRETS`) | Signs the hand-over token (the Subscribe button), and every pull call (`/events`, `/subscriptions/{org}`, `/organizations/{ref}/deleted`) | **Nowhere on this VM** | No: parsed count 0 |

The four are **not interchangeable**: A and B authenticate BlissWork *to Razorpay* (and are unrelated to subscriptions); C and D are the AEIV↔BlissWork pair, with different signing schemes (event body HMAC vs hand-over token vs signed pull request). Having A and B on Friday does not supply C or D.

Searches that came up empty for C and D, so the answer is not "stored somewhere else on the VM": all five dated `.env.prod` snapshots (set/empty state per name); the running containers' environment (names, both replicas, and `docker inspect` Config.Env); `docker-compose.prod.yml` (the only `env_file` is `.env.prod`; no `secrets:` section; no `*_FILE` setting for AEIV); the auth-svc mounts (`./keys` read-only, DB CA only; `./keys` has only the JWT pair); host `/etc`, `/opt`, `/srv`, `/run/secrets`; every dotenv file under `/home/blisswork`; the shell history (no AEIV or secret edits). The application reads the AEIV secrets **only** from environment variables (`config.py:98-99`), so a mounted file would not be read anyway.

**A note on a second `.env.prod`.** While investigating I saw a *second* `.env.prod` in `~/projects/Bliss-Work-remediation/Bliss-Work/` with non-empty `AEIV_EVENT_SECRETS` and `AEIV_API_SECRETS`. It is **not** production and not real credentials: transcript `17532dfa` shows it was created on 12-05 at 07:37 by an agent running `cp .env.prod.example .env.prod` to validate compose in an isolated export (it carries `PUBLIC_BASE_URL=https://app.example.com`, different DB passwords and a different internal token). It was deleted by another session at 04:31 today, so the example's placeholder values are gone; I could not inspect their shape. **Do not treat it as a source of real secrets.**

---

## 3. Why auth-svc reported zero secrets: the hypotheses, answered

| Hypothesis | Verdict | Evidence |
|---|---|---|
| Secrets configured in another service | **No.** Only auth-svc consumes them; no container in `docker ps` has either variable | env-name scan of all running containers: none |
| Containers not recreated after the configuration | **No.** auth-svc was recreated 12-05 07:21, after the last `.env.prod` write (07:04). The Friday non-secret values **are** inside it | `docker inspect` creation times; `BLISSWORK_APP_URL` present in the container |
| Wrong env file inspected | **No.** The containers' compose labels name `/home/blisswork/projects/Bliss-Work/Bliss-Work/.env` and `.env.prod`, which is the file I inspected. The only other `.env.prod` with AEIV secret entries is the synthetic one above | `com.docker.compose.project.environment_file` label |
| Mounted files instead of environment variables | **No.** The code has no file-based loading for these two settings, compose mounts none | config + compose |
| Configuration names differ between code and deployment | **No for the vars set on Friday** (names match). The AEIV side uses different names (`AEIV_TO_BLISSWORK_SECRETS`, `BLISSWORK_TO_AEIV_SECRETS`) but the doc maps them to ours 1:1; nothing on this VM is under either name | contract doc A-11 |
| Configured on the VM but absent from the container | **No** for secrets C/D (absent from the VM). **Yes, historically,** for the Razorpay webhook secret (it was added to the file after the old containers started; later deleted) | session `3dfc85b7`; snapshots |
| AEIV-to-BlissWork authentication differs from the audit's assumptions | **No.** The audit's assumption (HMAC `kid:secret` pair for events, another for hand-over/pull) matches the code and the AEIV-reported contract | `signing.py`; contract doc |

---

## 4. The payment flow, hop by hop: where it stops

`Razorpay → AEIV webhook → AEIV payment verification → authenticated AEIV notification → BlissWork auth-svc → subscription activation`, preceded by the hand-over from BlissWork.

| # | Hop | State | Evidence |
|---|---|---|---|
| 0 | BlissWork hand-over (`POST /auth/billing/handover`, the Subscribe button) | **STOPS HERE.** 503 `billing is not configured on this server` | `AEIV_API_SECRETS` empty (parsed 0) |
| 1 | AEIV honours the signed hand-over (pricing page binding, `manage`, checkout) | **Not implemented on AEIV production.** `/billing/blisswork` 200 but "binding: undefined" per the doc; `/billing/blisswork/manage` 404; `/billing/api/integrations/blisswork/session` 404 (HTML) | public GET, today |
| 2 | Razorpay → AEIV shared webhook `/billing/api/webhooks/razorpay` | **Route exists** (GET → 405; AEIV's `/billing/api/payments/razorpay/subscription` and `/verify` also 405, i.e. they exist) | public GET, today. Whether *Razorpay has it registered* and with which secret is **UNVERIFIED**: needs the Razorpay dashboard |
| 3 | AEIV payment verification | AEIV's own code; **UNVERIFIED** from here | no AEIV access |
| 4 | AEIV signs and sends a notification to BlissWork | **Cannot happen today.** AEIV production runs commit `0d49d21`; the BlissWork integration lives on branch `feat/blisswork-billing-donations` @ `71a7736` in `/home/Sid/AE4-WEB`: *uncommitted and not deployed*, no staging. The pull API routes (`/events`, `/subscriptions/{org}`, `/organizations/{ref}/deleted`) return HTML 404 today. AEIV also needs `BLISSWORK_WEBHOOK_URL`, its signing secret and `BLISSWORK_INTEGRATION_ENABLED` set: **UNVERIFIED** | doc §"Provenance"; public GET today |
| 5 | Reverse proxy → BlissWork | **Works.** Live Caddy has `@aeivwebhook` for `/api/v1/integrations/aeiv/billing/webhook`, 1 MB cap, rewritten to auth-svc; no hit has ever arrived (0 in the last 7 days; no AEIV log line in either replica) | Caddyfile in the running container; edge logs |
| 6 | auth-svc authenticates the event | **Would answer 503** (`aeiv_event_secrets_missing`): fail-closed by design; AEIV would retry 11 times over ~4 days, then park. With a wrong secret: 401, which AEIV **parks immediately** | `aeiv_webhook.py`; AEIV-reported delivery rules |
| 7 | Persist, retry, idempotency | Correct in code and tests (sandbox, 12-07: all pass but 2 unrelated harness failures); never exercised in production | prior audit |
| 8 | Activation | Correct in HEAD; **the running image is older** (`3d28c0ce`, no payment-evidence rule) | prior audit |

**Exact point of failure: hop 0, on the BlissWork side**, with a second independent blocker at hop 1 and 4 on the AEIV side. Fixing only BlissWork's secrets would move the failure to AEIV's missing endpoints, not to a working payment.

---

## 5. Report items (as requested)

1. **What was configured on Friday:** the three non-secret AEIV settings (07:56 UTC), and BlissWork's Razorpay key id/secret/webhook secret in `.env.prod` (present by 05:52 UTC, removed 12-05 07:00 UTC). Nothing for AEIV authentication.
2. **Where each credential is stored:** A and B in three 0600 backup files (section 2), none live; C and D nowhere.
3. **Did it reach production:** non-secret AEIV settings yes; Razorpay credentials no (removed before the recreate); C and D never existed.
4. **Can running containers access it:** the non-secret settings yes; there is nothing else to access.
5. **AEIV webhook registration active?** **UNVERIFIED.** Two separate registrations matter and neither is visible from here: Razorpay's registration of AEIV's shared webhook URL (AEIV/Razorpay dashboard), and AEIV's registration of BlissWork's URL for notifications (AEIV config `BLISSWORK_WEBHOOK_URL`). BlissWork's own receiver route is live and reachable at the edge.
6. **Can AEIV authenticate with BlissWork?** **No.** With no `AEIV_EVENT_SECRETS`, any delivery gets 503; and AEIV's production build does not yet send BlissWork events.
7. **Exact point of failure:** `POST /auth/billing/handover` → 503, caused by an empty `AEIV_API_SECRETS`; behind it, AEIV production lacks the integration endpoints.
8. **Minimum corrective action:**
   - **Not needed:** requesting Razorpay credentials again. A and B exist but are irrelevant to subscriptions.
   - **Needed, owner + AEIV:** (a) AEIV deploys the integration branch (or confirms what the live URL contract is) and says which environment to use; (b) the two secret sets (C and D) are generated and exchanged out of band, `kid:secret`, ≥32 chars, with matching key ids on both sides; (c) AEIV registers `https://app.blissworknetwork.com/api/v1/integrations/aeiv/billing/webhook` as `BLISSWORK_WEBHOOK_URL`, enables the integration, and its return-URL allow-list includes `https://app.blissworknetwork.com/app/settings/billing?billing=return`.
   - **Needed, BlissWork (after the owner's go-ahead; no change made by this investigation):** add `AEIV_EVENT_SECRETS` and `AEIV_API_SECRETS` to `.env.prod` (names exactly as in code), recreate auth-svc only, then check `aeiv_client.is_configured()` and a signed test event from AEIV in a non-production environment first. Install the billing-sync timer **after** these exist (see the earlier audit: the first tick suspends the expired trial organisation). Set `AEIV_API_BASE` only if AEIV's real base differs from the default.

## 6. Side findings

- **Live Razorpay secret in three plaintext backups.** The `rzp_live_` key id and its secret and webhook secret sit in `~/backups/payment-config-2026-12-04/`, `~/backups/capacity-limits-2026-12-05/` and `~/env-backups/` (0600, owner only). Since the donation feature was removed, nothing needs them; the owner should decide whether to keep or destroy those copies, and whether the key should be rotated (it is a live key sitting in plaintext copies; I found no sign it was printed anywhere, the audit sessions masked it). I did not touch them.
- **The 12-05 07:00 deletion removed the only copy of those values from the live file.** If the owner still wants the donation flow ever, the values are recoverable from the backups above.
- The earlier audit's statement "AEIV event/API secrets exist in no configuration source" stands; this report adds the Friday trail and the AEIV-side blockers.
- Unverifiable from this VM: the AEIV VM and its environment (no SSH alias, `/home/Sid` absent), Razorpay's dashboard, and AEIV's code on its feature branch.
