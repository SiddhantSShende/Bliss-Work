# Security & Data Protection

Authoritative reference for BlissWork/Task-Board's security controls, data
handling, and compliance posture. Operational runbooks (secret injection, JWKS
rotation, prod env) live in [`OPERATIONS.md`](./OPERATIONS.md); this document
covers the security architecture, data protection, and compliance mapping.

## 1. Security architecture (defense in depth)

| Layer | Control | Where |
|---|---|---|
| Identity | Argon2id password hashing (constant-time dummy verify), Ed25519/JWKS access tokens, rotating refresh tokens with family reuse-detection, optional TOTP (with single-use backup codes) as a second factor — WebAuthn/passkeys were built and then removed, migration `0020_remove_webauthn.sql` (org-admin-mandatory available, with a grace-period rollout) | `auth-svc` |
| Authorization | Org-scoped claims from verified JWT only (never trusts headers); per-endpoint authz; **Postgres Row-Level Security per org** as a DB-enforced second gate | all services |
| **Data at rest** | **AES-256-GCM column encryption, per-org DEK** (envelope) for PII + message bodies + task content; per-org keys enable crypto-shredding | auth/messaging/task |
| Data in transit | TLS at the edge (Caddy / cert-manager), Postgres `sslmode`, Redis auth, internal network isolation (k8s NetworkPolicy) | infra |
| Application | per-endpoint rate limits, OWASP security headers (HSTS/CSP/X-Frame-Options), strict input validation, request-body size caps, panic recovery, canonical error envelopes | all services |
| Supply chain | CI SAST (CodeQL — manual dispatch only, pending a paid Code Security licence; Semgrep on every push), secret scanning (gitleaks), dependency + container scanning (Trivy, govulncheck, pip-audit, npm-audit), SBOM (syft) | `.github/workflows` |
| Observability | structured request-id logs, OTEL traces, Prometheus metrics, tamper-evident audit log | all services |

**Session model.** Access tokens are short-lived (`JWT_ACCESS_TTL_SECONDS`,
default 300s / 5 minutes). Services verify the signature locally and then check
the token's **authorization version** (`av` claim) against Redis
(`authz:v:<user>`, bumped by database triggers; verified 2026-11-26 in
`auth_dep.py` and migration `0029_authz_version.sql`, see
[`operations/OWNER_GOVERNANCE.md`](./operations/OWNER_GOVERNANCE.md)): a role,
status or ownership change takes effect immediately, and a Redis outage fails
closed (503) for admin and non-GET requests while plain GETs fall back to the
token's own lifetime. There is still no per-token denylist. **Logout revokes the
refresh-token family. Access tokens may remain valid until they expire, even
after logout** — never state that logout revokes the access JWT, because it
doesn't; the short TTL is what bounds that residual window. MFA
(TOTP only; WebAuthn was removed) is opt-in per member, and an org can additionally require it
for `org_admin` roles: turning that policy on starts a grace period
(`orgs.mfa_grace_period_ends_at`, `MFA_GRACE_PERIOD_DAYS`, default 14 days)
during which a non-enrolled admin sees a warning banner but can still sign
in; only once the deadline passes does login block at the password step and
route the admin into enrollment.

## 2. Data classification

| Class | Examples | Protection |
|---|---|---|
| **Secret** | Ed25519 signing key, KEK / `DATA_MASTER_PASSPHRASE`, `DATA_BLIND_INDEX_KEY`, per-service internal tokens (`AUTH_INTERNAL_TOKEN`, `TASK_INTERNAL_TOKEN`, `MESSAGING_INTERNAL_TOKEN`, `WS_GATEWAY_INTERNAL_TOKEN`, `INTEGRATIONS_INTERNAL_TOKEN`), DB passwords | KMS / secret manager only; never in VCS (`keys/*.pem`, `.env*` gitignored); never logged |
| **PII** | user email, display name | AES-256-GCM at rest (`users.email_enc`/`display_name_enc`); email also has an HMAC **blind index** for login lookup |
| **User content** | DM + channel message bodies, message/inbox previews, task title/description, mail subjects + bodies + every To/Cc/Bcc address | AES-256-GCM at rest (`*_enc` columns) |
| **Metadata** | org/user ids, timestamps, status, roles, read receipts | not encrypted (needed for queries/joins); protected by authz + RLS |

## 3. Encryption at rest (envelope, per-org)

- **Cipher:** AES-256-GCM, random 96-bit nonce per encryption, AAD = `org_id` (a
  ciphertext can't be replayed into another org). Self-describing blob:
  `0x01 || key_version(uint16) || nonce(12) || ciphertext||tag`.
- **Keys:** each org has a 32-byte **Data Encryption Key (DEK)**, generated on
  first use and stored **wrapped** in that service's `org_keys` table. The DEK is
  wrapped by a **Key Encryption Key (KEK)**:
  - *Prod:* intended to be a KMS / Vault Transit key (`DATA_KEK_PROVIDER=kms`, `vault-transit` backend wired in `crypto.py`). The code default is `dev`, the deploy guard (`Makefile` `deploy_env_guard`) accepts `dev` or `kms`, and `.env.prod.example` only configures the passphrase provider — **which one production runs is set in the live `.env.prod` and is not verified by this document**.
  - *Dev:* a master key derived from a passphrase via **Argon2id**.
- **Rotation:** `key_version` is embedded in every ciphertext, so DEK rotation is
  lazy — old rows decrypt with their generation, new writes use the current one.
- **Transparency:** the server holds the keys and decrypts in-process, so search,
  previews, notifications, and offline email keep working. This is at-rest
  protection (DB/disk/backup theft), **not** client-side E2E.

## 4. PII / data-subject requests (GDPR/CCPA)

- **Access / export:** a data subject's records are retrievable by `user_id` /
  `org_id`; the server decrypts on read to produce a portable export.
- **Erasure (right to be forgotten) via crypto-shredding:** deleting an org's row
  from `org_keys` renders **all** of that org's encrypted columns permanently
  unreadable in O(1) — no need to scrub every row or wait for backup expiry. For
  per-user erasure, null/overwrite that user's `*_enc` columns.
- **Retention:** message/audit retention is policy-driven; the per-org DEK means
  expired data can be crypto-shredded rather than bulk-deleted.

## 5. Compliance control mapping (SOC 2 / ISO 27001 — illustrative)

| Control area | Implementation |
|---|---|
| Access control (CC6.1) | JWT authz + RLS per org; least-privilege per-service DB roles |
| Encryption (CC6.7) | TLS in transit; AES-256-GCM at rest with KMS-managed keys |
| Change management (CC8.1) | CI (lint/test/SAST/scan) gating; PR review |
| Vulnerability mgmt (CC7.1) | CodeQL (manual dispatch)/Semgrep/Trivy/govulncheck/pip-audit/npm-audit + SBOM |
| Audit logging (CC7.2) | tamper-evident (hash-chained) `audit_log`; security events to the log pipeline |
| Incident response (CC7.4) | runbooks below; alert rules on the security-event stream (`security.yml`). **Delivery caveat, checked 2026-11-05:** the running production Alertmanager still routes every alert to a dev log sink, not to a human, until its container is recreated with the prod config (`operations/DEPLOYMENT_AND_INFRASTRUCTURE.md` §5.1) |
| Secrets management | KMS / Vault / sealed-secrets; rotation procedures in `OPERATIONS.md` |

## 6. Incident response runbooks

- **Suspected data breach:** isolate the affected service/pod; rotate all secrets
  (KEK, the per-service internal tokens, DB passwords); revoke active sessions
  (`refresh_tokens`); review the audit log + security-event stream for scope;
  preserve evidence; notify per the legal/DPA timeline.
- **Signing-key (Ed25519) compromise:** generate a new keypair, publish both kids
  in JWKS, bump `JWT_KID`, wait out access-TTL + verifier cache, retire the old
  key (see `OPERATIONS.md`). All existing access tokens expire within the TTL.
- **KEK / encryption-key compromise:** rotate the KEK in the KMS; re-wrap all
  `org_keys` DEKs under the new KEK (the DEKs and thus the data are unchanged);
  rotate `DATA_BLIND_INDEX_KEY` only with a full email re-index.
- **Credential stuffing / brute force:** per-IP rate limits already throttle
  `/auth/login`; the security-event stream flags failed-login spikes for blocking
  at the WAF/edge.

## 7. Pen-test preparation

Scope: all HTTP/WS endpoints, authz/IDOR (RLS is the backstop), the encryption
boundary, secret handling, and the desktop/Electron IPC surface. Provide a
staging env with seeded multi-org data so cross-org isolation (RLS) can be
exercised. CI SAST/DAST findings should be triaged before an external test.

## 8. Screenshot protection — what it does and does not do

The app tries to stop screenshots of workspace content, and where it cannot, it
detects the attempt, refuses the keystroke, tells the user and records it. Read
this before repeating the claim to a customer, because the honest scope is
narrower than the feature name suggests.

**There is no server-side control, and there cannot be.** A screenshot is taken
by the operating system's compositor from pixels that have already been
decrypted and drawn on the user's own machine. A backend cannot see the
framebuffer, cannot see the keyboard, and cannot un-render pixels. Any claim
that screenshots are "blocked at the backend" is false.

What the DESKTOP app actually does, in
`apps/desktop/src/main/screenshot-guard.ts`:

| Control | Windows | macOS | Linux/X11 |
|---|---|---|---|
| `setContentProtection(true)` — window excluded from capture | Yes (`WDA_EXCLUDEFROMCAPTURE`) | **Partial** — sets `NSWindowSharingNone`, which `ScreenCaptureKit`-based capture ignores (Electron documents this as an intentional macOS change); honoured only by older capture paths | **No — documented no-op** |
| `PrintScreen` intercepted while we hold focus | Yes | n/a | Yes |
| macOS `Cmd+Shift+3/4/5` intercepted | n/a | Detected, **not prevented** (OS-reserved chords) | n/a |
| Warning toast to the user | Yes | Yes | Yes |
| `screenshot.attempted` recorded in the activity record | Yes | Yes | Yes |

Applied through `hardenWindow` so every window creation path — main window,
task sticky notes, pinned chat windows — gets it without anyone remembering to.

The WEB app (`packages/app/src/lib/screenGuard.ts`) can do strictly less, and
does the part it can: a page cannot exclude itself from capture, so there is no
row one above it could fill, but capture chords delivered to the page —
`PrintScreen`, `Print`, and macOS `Cmd+Shift+3/4/5` — are refused with
`preventDefault`, warned about with the same message, and reported. It is
installed only when the Electron host is absent, so the two never both report
the same keystroke.

**Not covered.** Win+Shift+S and the Snipping Tool; `gnome-screenshot`,
Flameshot, Spectacle, ShareX and every other third-party capture tool; screen
recording started before the window opened; a virtual machine or capture card;
and a phone camera pointed at the monitor. The Linux row above matters in
practice: the AppImage and `.deb` are the builds produced natively by this repo.

**Two consequences to plan for.**

1. Content protection blacks the window out in *all* capture, including
   legitimate screen shares. Demoing BlissWork over Zoom, Teams or Meet shows a
   black rectangle, and so does a support call. This is currently always-on.
2. `screenshot.attempted` reaches the record by **one** route: the client
   reports it through the ordinary session beacon it already sends (category
   `security`), which is session telemetry rather than monitoring. (An earlier
   second route through the paired desktop activity agent was removed with that
   agent on 2026-09-07 — `screenshot-guard.ts`.) It is `source`-tagged as
   self-reported, because it is: the client is saying what it saw and refused,
   which is not the same as proving nothing was captured.

   Admins read it under **Security** in a member's activity timeline.

3. If a 1:1 chat or channel is open at the moment of the attempt, the same
   detected event ALSO posts an ordinary system message into it — "X tried to
   take a screenshot" (`kind: "screenshot_attempt"`, rendered the
   same way a missed-call pill is). This is independent of the telemetry route
   above: it fires whether or not the telemetry beacon recorded the
   attempt, and it does nothing when no chat/channel is open. It makes the
   refusal visible to the people IN the conversation, not just to an admin
   later — the audience for "someone here just tried to screenshot this" is the
   conversation itself as much as it is Security.

Treat this as **deterrence, detection and an audit trail**, not prevention. For
content that genuinely must not leave a screen, the control has to be "do not
put it on that screen", not "ask the OS nicely".

## 9. Accepted/deferred dependency vulnerabilities

Advisories reviewed and consciously deferred (not silently ignored). Each
entry must state why upgrading/overriding is currently unsafe or impossible,
and what should trigger a re-check. Remove an entry only once it is actually
resolved, not just re-assessed as still deferred.

### GHSA-gcqx-w48m-w2h4 — `deepmerge` prototype pollution (CVE-2026-93753)

- **Affected dependency:** `deepmerge`, installed version `4.3.1` (the latest
  published release at time of review — there is no patched version to move
  to; every release `4.2.0`–`4.3.1` is affected per the advisory, and
  `TehShrike/deepmerge#285` tracking the fix has not shipped one).
- **Ownership / introduction paths** (`npm ls deepmerge` / `npm explain`, all
  resolve to the one `4.3.1` in the tree, deduped):
  1. `@react-native-community/cli@20.2.0` (`cli-config`/`cli-doctor`) —
     devDependency of `apps/mobile`.
  2. `@expo/config@57.0.10`, part of the `expo` CLI toolchain — devDependency
     path of `apps/mobile`.
  3. `jest-config@29.7.0` (Jest) — devDependency path, repo-wide.
- **Development-only exposure:** yes. All three chains are build/test
  tooling only; `deepmerge` is not a dependency of any service's or app's
  production package tree and is not bundled into any shipped artifact
  (mobile JS bundle, web build, desktop build, or any service's Docker
  image).
- **Production reachability:** none identified. The only callers merge
  CLI/Jest/Expo config objects (static, repo-local config), never
  user-controlled or network-sourced input. The advisory's prototype
  pollution is in `mergeObject()` when merging attacker-influenced objects;
  none of the three call sites here merge anything an end user or external
  request can influence.
- **Why upgrading or overriding is currently unsafe/not applicable:**
  `4.3.1` is already the newest release, so there is no newer version to
  upgrade to and no `overrides` entry can point at a fixed version that
  does not exist. Forcing an `overrides` pin to the same `4.3.1` would
  change nothing; pinning to an older, non-deduped version would only
  increase risk. Bumping the three parent packages (RN CLI, Expo CLI, Jest)
  does not help either, since none of their current releases pull a
  different `deepmerge` version — the vulnerable version is simply the only
  one available upstream.
- **Risk acceptance rationale:** dev/test-tooling-only reachability, no
  production bundle inclusion, no attacker-controlled input into any call
  site, and no fix is available to adopt. Residual risk is accepted as low
  and deferred rather than worked around with an override that would not
  address the underlying issue.
- **Conditions that should trigger reassessment:**
  - `TehShrike/deepmerge` ships a patched release for this advisory (check
    `GHSA-gcqx-w48m-w2h4` / `TehShrike/deepmerge#285`), at which point take
    it via the normal RN CLI / Expo CLI / Jest upgrade path if they adopt
    it, or add a scoped `overrides` entry if they lag.
  - Any of the three dependency chains changes such that `deepmerge` is
    used to merge data that originates outside this repo's own config
    files (e.g. remote config, user-supplied JSON) — re-evaluate
    reachability immediately if this happens.
  - A new direct or transitive consumer of `deepmerge` appears in a
    production-reachable path (re-run `npm ls deepmerge` / `npm explain
    deepmerge` periodically, e.g. at each dependency audit pass).

**Status: deferred**, pending an upstream patched `deepmerge` release or a
parent-dependency upgrade that adopts one.
