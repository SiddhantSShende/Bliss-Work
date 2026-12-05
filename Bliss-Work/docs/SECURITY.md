# Security, Threat Model and Compliance

## Purpose

Single authoritative reference for BlissWork/Task-Board security: the controls and data-handling rules (§1–§9), the
STRIDE threat model per trust boundary (§10), and the SOC 2 / ISO 27001 control-to-evidence matrix (§11). Operational
runbooks (secret injection, JWKS rotation, prod env, host hardening) live in [`OPERATIONS.md`](./OPERATIONS.md).

## Scope and conventions

- Part 1 — Security controls and data protection: §1–§9 (section numbers unchanged from the original SECURITY.md).
- Part 2 — Threat model: §10 (merged from THREAT_MODEL.md; boundaries B1–B5, residual-risk list in §10.8).
- Part 3 — Compliance: §11 (merged from COMPLIANCE.md; sub-sections 11.1–11.11).
- Paths are relative to the application directory (`Bliss-Work/Bliss-Work/`). GitHub workflows live one level up, in the
  git root's `.github/workflows/` (`ci.yml`, `codeql.yml`, `security-extra.yml`, `deploy-prod.yml`); older text that
  says `.github/workflows` means that directory.
- TSC (SOC 2 Trust Services Criteria) and ISO 27001:2022 Annex A references are indicative, for audit orientation. **They
  are not a certification claim.**
- Status vocabulary: Implemented / verified, Implemented / unverified, Deployed, Proposed, Deferred, Not implemented,
  Unknown. Where a source did not say how a thing was checked, it is labelled "unverified here".

Old cross-references, for readers of older text: "THREAT_MODEL §N" is now §10.N (B1 = §10.2 … B5 = §10.6, residual
risks = §10.8); "COMPLIANCE §N" is now §11.N (the evidence matrix, formerly COMPLIANCE §5, is §11.5).

---

# Part 1 — Security controls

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

**Session model.** Access tokens are short-lived (`JWT_ACCESS_TTL_SECONDS`, default 300s / 5 minutes). Services verify
the signature locally and then check the token's **authorization version** (`av` claim) against Redis
(`authz:v:<user>`, bumped by database triggers; verified 2026-11-26 in `auth_dep.py` and migration
`0029_authz_version.sql`, see [`operations/OWNER_GOVERNANCE.md`](./operations/OWNER_GOVERNANCE.md)): a role, status or
ownership change takes effect immediately, and a Redis outage fails closed (503) for admin and non-GET requests while
plain GETs fall back to the token's own lifetime. There is still no per-token denylist. **Logout revokes the
refresh-token family. Access tokens may remain valid until they expire, even after logout** — never state that logout
revokes the access JWT, because it doesn't; the short TTL is what bounds that residual window.

MFA (TOTP only; WebAuthn was removed) is opt-in per member, and an org can additionally require it for `org_admin`
roles: turning that policy on starts a grace period (`orgs.mfa_grace_period_ends_at`, `MFA_GRACE_PERIOD_DAYS`, default
14 days) during which a non-enrolled admin sees a warning banner but can still sign in; only once the deadline passes
does login block at the password step and route the admin into enrollment.

## 2. Data classification

| Class | Examples | Protection |
|---|---|---|
| **Secret** | Ed25519 signing key, KEK / `DATA_MASTER_PASSPHRASE`, `DATA_BLIND_INDEX_KEY`, per-service internal tokens (`AUTH_INTERNAL_TOKEN`, `TASK_INTERNAL_TOKEN`, `MESSAGING_INTERNAL_TOKEN`, `WS_GATEWAY_INTERNAL_TOKEN`, `INTEGRATIONS_INTERNAL_TOKEN`), DB passwords | KMS / secret manager only; never in VCS (`keys/*.pem`, `.env*` gitignored); never logged |
| **PII** | user email, display name | AES-256-GCM at rest (`users.email_enc`/`display_name_enc`); email also has an HMAC **blind index** for login lookup |
| **User content** | DM + channel message bodies, message/inbox previews, task title/description, mail subjects + bodies + every To/Cc/Bcc address | AES-256-GCM at rest (`*_enc` columns) |
| **Metadata** | org/user ids, timestamps, status, roles, read receipts | not encrypted (needed for queries/joins); protected by authz + RLS |

(`STICKY_INTERNAL_TOKEN` and `BILLING_INTERNAL_TOKEN` also exist as per-service tokens — see
[`OPERATIONS.md`](./OPERATIONS.md) §1 — although the original classification list names only five.)

## 3. Encryption at rest (envelope, per-org)

- **Cipher:** AES-256-GCM, random 96-bit nonce per encryption, AAD = `org_id` (a ciphertext can't be replayed into
  another org). Self-describing blob: `0x01 || key_version(uint16) || nonce(12) || ciphertext||tag`.
- **Keys:** each org has a 32-byte **Data Encryption Key (DEK)**, generated on first use and stored **wrapped** in that
  service's `org_keys` table (each service keeps its own). The DEK is wrapped by a **Key Encryption Key (KEK)**:
  - *Prod:* intended to be a KMS / Vault Transit key (`DATA_KEK_PROVIDER=kms`, `vault-transit` backend wired in
    `crypto.py`; `aws-kms` and `gcp-kms` raise NotImplemented — verified 2026-11-26). The code default is `dev`, the
    deploy guard (`Makefile` `deploy_env_guard`) accepts `dev` or `kms`, and `.env.prod.example` only configures the
    passphrase provider — **which one production runs is set in the live `.env.prod` and is not verified by this
    document**. "KMS-managed keys" is true only if prod runs `kms` with the `vault-transit` backend and its Vault
    variables set.
  - *Dev:* a master key derived from a passphrase via **Argon2id**.
- **Rotation:** `key_version` is embedded in every ciphertext, so DEK rotation is lazy — old rows decrypt with their
  generation, new writes use the current one.
- **Transparency:** the server holds the keys and decrypts in-process, so search, previews, notifications, and offline
  email keep working. This is at-rest protection (DB/disk/backup theft), **not** client-side E2E.
- **Implementation:** `services/shared/crypto/crypto.py` (shared by auth-svc, task-svc, integrations-svc,
  telemetry-svc); messaging-svc carries an independent Go implementation of the same on-disk format. Email blind index:
  `HMAC-SHA256(static_key, normalized(value))` (`Cryptor.blind_index`).

## 4. PII / data-subject requests (GDPR/CCPA)

- **Access / export:** a data subject's records are retrievable by `user_id` / `org_id`; the server decrypts on read to
  produce a portable export.
- **Erasure (right to be forgotten) via crypto-shredding:** deleting an org's row from `org_keys` renders **all** of
  that org's encrypted columns permanently unreadable in O(1) — no need to scrub every row or wait for backup expiry.
  For per-user erasure, null/overwrite that user's `*_enc` columns.
- **Retention:** message/audit retention is policy-driven; the per-org DEK means expired data can be crypto-shredded
  rather than bulk-deleted.
- Org-level erasure workflow (self-service, delayed, reversible) and the telemetry privacy controls are in §11.8.

## 5. Compliance control mapping (SOC 2 / ISO 27001 — illustrative summary)

Detailed implementation and evidence per control are in §11; this is the one-page view.

| Control area | Implementation |
|---|---|
| Access control (CC6.1) | JWT authz + RLS per org; least-privilege per-service DB roles |
| Encryption (CC6.7) | TLS in transit; AES-256-GCM at rest (KMS-managed only if prod runs the `kms` provider — see §3) |
| Change management (CC8.1) | CI (lint/test/SAST/scan) gating; PR review |
| Vulnerability mgmt (CC7.1) | CodeQL (manual dispatch)/Semgrep/Trivy/govulncheck/pip-audit/npm-audit + SBOM |
| Audit logging (CC7.2) | tamper-evident (hash-chained) `audit_log`; security events to the log pipeline |
| Incident response (CC7.4) | runbooks in §6; alert rules on the security-event stream (`infra/observability/prometheus/rules/security.yml`). **Delivery caveat, checked 2026-11-05:** the running production Alertmanager still routes every alert to a dev log sink, not to a human, until its container is recreated with the prod config ([`operations/DEPLOYMENT_AND_INFRASTRUCTURE.md`](./operations/DEPLOYMENT_AND_INFRASTRUCTURE.md) §5.1) |
| Secrets management | KMS / Vault / sealed-secrets; rotation procedures in [`OPERATIONS.md`](./OPERATIONS.md) |

## 6. Incident response runbooks

- **Suspected data breach:** isolate the affected service/pod; rotate all secrets (KEK, the per-service internal
  tokens, DB passwords); revoke active sessions (`refresh_tokens`); review the audit log + security-event stream for
  scope; preserve evidence; notify per the legal/DPA timeline.
- **Signing-key (Ed25519) compromise:** generate a new keypair, publish both kids in JWKS, bump `JWT_KID`, wait out
  access-TTL + verifier cache, retire the old key (see [`OPERATIONS.md`](./OPERATIONS.md) §4). All existing access
  tokens expire within the TTL.
- **KEK / encryption-key compromise:** rotate the KEK in the KMS; re-wrap all `org_keys` DEKs under the new KEK (the DEKs
  and thus the data are unchanged; `scripts/rewrap-crypto-keys.py` exists for re-wrapping); rotate
  `DATA_BLIND_INDEX_KEY` only with a full email re-index.
- **Credential stuffing / brute force:** per-IP rate limits already throttle `/auth/login`; the security-event stream
  flags failed-login spikes for blocking at the WAF/edge.

## 7. Pen-test preparation

Scope: all HTTP/WS endpoints, authz/IDOR (RLS is the backstop), the encryption boundary, secret handling, and the
desktop/Electron IPC surface. Provide a staging env with seeded multi-org data so cross-org isolation (RLS) can be
exercised. CI SAST/DAST findings should be triaged before an external test.

## 8. Screenshot protection — what it does and does not do

The app tries to stop screenshots of workspace content, and where it cannot, it detects the attempt, refuses the
keystroke, tells the user and records it. Read this before repeating the claim to a customer, because the honest scope
is narrower than the feature name suggests.

**There is no server-side control, and there cannot be.** A screenshot is taken by the operating system's compositor
from pixels that have already been decrypted and drawn on the user's own machine. A backend cannot see the framebuffer,
cannot see the keyboard, and cannot un-render pixels. Any claim that screenshots are "blocked at the backend" is false.

What the DESKTOP app actually does, in `apps/desktop/src/main/screenshot-guard.ts`:

| Control | Windows | macOS | Linux/X11 |
|---|---|---|---|
| `setContentProtection(true)` — window excluded from capture | Yes (`WDA_EXCLUDEFROMCAPTURE`) | **Partial** — sets `NSWindowSharingNone`, which `ScreenCaptureKit`-based capture ignores (Electron documents this as an intentional macOS change); honoured only by older capture paths | **No — documented no-op** |
| `PrintScreen` intercepted while we hold focus | Yes | n/a | Yes |
| macOS `Cmd+Shift+3/4/5` intercepted | n/a | Detected, **not prevented** (OS-reserved chords) | n/a |
| Warning toast to the user | Yes | Yes | Yes |
| `screenshot.attempted` recorded in the activity record | Yes | Yes | Yes |

Applied through `hardenWindow` so every window creation path — main window, task sticky notes, pinned chat windows —
gets it without anyone remembering to.

The WEB app (`packages/app/src/lib/screenGuard.ts`) can do strictly less, and does the part it can: a page cannot
exclude itself from capture, but capture chords delivered to the page — `PrintScreen`, `Print`, and macOS
`Cmd+Shift+3/4/5` — are refused with `preventDefault`, warned about with the same message, and reported. It is
installed only when the Electron host is absent, so the two never both report the same keystroke.

**Not covered.** Win+Shift+S and the Snipping Tool; `gnome-screenshot`, Flameshot, Spectacle, ShareX and every other
third-party capture tool; screen recording started before the window opened; a virtual machine or capture card; and a
phone camera pointed at the monitor. The Linux row matters in practice: the AppImage and `.deb` are the builds produced
natively by this repo.

**Consequences to plan for.**

1. Content protection blacks the window out in *all* capture, including legitimate screen shares. Demoing BlissWork
   over Zoom, Teams or Meet shows a black rectangle, and so does a support call. This is currently always-on.
2. `screenshot.attempted` reaches the record by **one** route: the client reports it through the ordinary session beacon
   it already sends (category `security`), which is session telemetry rather than monitoring. (An earlier second route
   through the paired desktop activity agent was removed with that agent on 2026-09-07 — `screenshot-guard.ts`.) It is
   `source`-tagged as self-reported: the client is saying what it saw and refused, which is not proof that nothing was
   captured. Admins read it under **Security** in a member's activity timeline.
3. If a 1:1 chat or channel is open at the moment of the attempt, the same detected event ALSO posts an ordinary system
   message into it — "X tried to take a screenshot" (`kind: "screenshot_attempt"`, rendered like a missed-call pill).
   This is independent of the telemetry route: it fires whether or not the beacon recorded the attempt, and does
   nothing when no chat/channel is open. It makes the refusal visible to the people IN the conversation, not just to an
   admin later.

Treat this as **deterrence, detection and an audit trail**, not prevention. For content that genuinely must not leave a
screen, the control has to be "do not put it on that screen", not "ask the OS nicely".

## 9. Accepted/deferred dependency vulnerabilities

Advisories reviewed and consciously deferred (not silently ignored). Each entry must state why upgrading/overriding is
currently unsafe or impossible, and what should trigger a re-check. Remove an entry only once it is actually resolved,
not just re-assessed as still deferred.

### GHSA-gcqx-w48m-w2h4 — `deepmerge` prototype pollution (CVE-2026-93753)

- **Affected dependency:** `deepmerge`, installed `4.3.1` (the latest published release at time of review — no patched
  version exists; every release `4.2.0`–`4.3.1` is affected per the advisory, and `TehShrike/deepmerge#285` tracking
  the fix has not shipped one).
- **Introduction paths** (`npm ls deepmerge` / `npm explain`, all deduped to the one `4.3.1`): (1)
  `@react-native-community/cli@20.2.0` (`cli-config`/`cli-doctor`) — devDependency of `apps/mobile`; (2)
  `@expo/config@57.0.10`, part of the `expo` CLI toolchain — devDependency path of `apps/mobile`; (3)
  `jest-config@29.7.0` (Jest) — devDependency path, repo-wide.
- **Development-only exposure:** yes. All three chains are build/test tooling only; `deepmerge` is not a dependency of
  any service's or app's production package tree and is not bundled into any shipped artifact (mobile JS bundle, web
  build, desktop build, or any service's Docker image).
- **Production reachability:** none identified. The only callers merge CLI/Jest/Expo config objects (static, repo-local
  config), never user-controlled or network-sourced input. The advisory's pollution is in `mergeObject()` when merging
  attacker-influenced objects.
- **Why upgrading or overriding is currently unsafe/not applicable:** `4.3.1` is already the newest release, so there is
  no newer version and no `overrides` entry can point at a fixed version that does not exist. Pinning to the same
  `4.3.1` changes nothing; pinning to an older, non-deduped version only increases risk. Bumping the three parent
  packages does not help either, since none of their current releases pull a different `deepmerge`.
- **Risk acceptance rationale:** dev/test-tooling-only reachability, no production bundle inclusion, no
  attacker-controlled input into any call site, no fix available. Residual risk accepted as low and deferred.
- **Re-assess when:** (a) `TehShrike/deepmerge` ships a patched release (check `GHSA-gcqx-w48m-w2h4` /
  `TehShrike/deepmerge#285`) — take it via the normal RN CLI / Expo CLI / Jest upgrade path, or add a scoped `overrides`
  entry if they lag; (b) any of the three chains starts merging data originating outside this repo's own config files
  (remote config, user-supplied JSON) — re-evaluate reachability immediately; (c) a new direct or transitive consumer
  appears in a production-reachable path (re-run `npm ls deepmerge` / `npm explain deepmerge` at each dependency audit).

**Status: Deferred**, pending an upstream patched `deepmerge` release or a parent-dependency upgrade that adopts one.

---

# Part 2 — Threat model (STRIDE per trust boundary)

## 10. Threat model

Walks the system's **trust boundaries** and applies STRIDE — **S**poofing, **T**ampering, **R**epudiation,
**I**nformation disclosure, **D**enial of service, **E**levation of privilege — listing the **existing mitigation**
(with a file/control reference) and the **residual risk / follow-up**. Status of every mitigation below: Implemented per
the source docs (file references were spot-checked for existence on 2026-12-04, not re-tested); follow-ups are
Proposed / Not implemented unless stated.

### 10.1 Architecture and trust boundaries

Services (ports per the [`OPERATIONS.md`](./OPERATIONS.md) service list):

- `auth-svc` (8001, FastAPI/Python) — identity keystone: signup/login, Ed25519 JWT signing + JWKS, refresh rotation,
  invites, the tamper-evident audit log, per-org DEK store (`org_keys`).
- `task-svc` (8002, FastAPI/Python) — tasks, assignments, Kafka consumer.
- `notification-svc` (8003, Go) — notification fan-out.
- `messaging-svc` (8004, Go) — DMs, channels, inbox.
- `ws-gateway` (8080, Go) — WebSocket fan-out + WebRTC signaling relay.
- `email-worker` (Kafka consumer, no HTTP) — offline email relay.
- Edge: **Caddy** (`infra/caddy/Caddyfile`) terminates TLS, the only host-exposed service.
- Data plane: **Postgres** (DB-per-service), **Kafka**, **Redis**.
- Clients: the **web app** (`apps/web`) and the **desktop/Electron app** (`apps/desktop`).

(The original model lists only these services; other services in the repo — e.g. integrations, telemetry, sticky,
billing — were not analysed in it.)

| # | Boundary | Crossing |
|---|---|---|
| B1 | Browser / desktop renderer ↔ Edge (Caddy → public HTTP/WS API) | untrusted client → app |
| B2 | Edge ↔ Services (Caddy → service, JWT-authenticated) | edge → service |
| B3 | Service ↔ Service (internal calls via `X-Internal-Token`) | service → service |
| B4 | Services ↔ Datastores (Postgres / Kafka / Redis) | service → data |
| B5 | Desktop Electron IPC (renderer ↔ preload ↔ main / utilityProcess) | in-app privilege split |

### 10.2 B1 — Browser/desktop renderer ↔ Edge (public API)

The widest boundary: anything reachable from a logged-out (or hostile) client hitting Caddy on 443.

**Spoofing**
- *Mitigation:* identity is proven only by a verified Bearer JWT (`auth-svc/app/security/auth_dep.py::get_principal`) —
  EdDSA over the JWKS, `iss` pinned, `exp`/`iat`/`sub` required. Passwords are Argon2id with a constant-time dummy
  verify so login does not leak account existence (`security/passwords.py::dummy_verify`). Refresh tokens are opaque,
  stored only as `sha256` hashes, rotate on every use, and **reuse of a rotated token revokes the whole family**
  (`service.py::rotate_refresh_token`).
- *Residual:* MFA (TOTP only — WebAuthn removed, migration `0020`) is opt-in per member and an org can require it for
  `org_admin` with a grace-period rollout (`routes/mfa_*.py`; `routes/mfa_service.py::mfa_gate`) — but phishing of a
  live password + cookie for a member who has NOT enrolled a second factor is not defended beyond rate limits.
  Follow-up: device binding on the refresh family; consider extending the mandatory policy beyond `org_admin`.

**Tampering**
- *Mitigation:* TLS at the edge (Caddy ACME); the access token is signed so a client cannot edit its `org_id`/`roles`
  claims — identity comes from **verified claims only, never from `x-org-id`/`x-user-id` headers** (explicit in
  `auth_dep.py`). Request-body size caps + strict input validation (Pydantic / Go validation).
- *Residual:* CSP on API responses is locked to `default-src 'none'` (`auth-svc/app/middleware.py`), but the **web
  app's own** page CSP is delivered by the SPA host, not these services — keep it tight there too.

**Repudiation**
- *Mitigation:* every response carries `X-Request-Id` (`RequestIDMiddleware`) bound into structured logs;
  security-relevant identity actions are written to the **hash-chained `audit_log`** (`service.py::write_audit`),
  verifiable via `/internal/audit/verify/{org_id}`.
- *Residual:* audit coverage is centered on auth/identity events; task/message mutations are logged operationally but
  not all into the tamper-evident chain. Follow-up: extend the chain to high-value task/message admin actions.

**Information disclosure**
- *Mitigation:* CORS is allow-listed to `WEB_ORIGIN` plus a localhost/`app://`/`file://` regex for the desktop, with
  `allow_credentials=True` only because the refresh cookie is needed (`auth-svc/app/main.py`). The refresh cookie is
  `HttpOnly`; `COOKIE_SECURE=true` is required in prod (auth-svc warns if false —
  [`OPERATIONS.md`](./OPERATIONS.md) §1). OWASP headers (HSTS, `X-Frame-Options: DENY`, `X-Content-Type-Options:
  nosniff`, `Referrer-Policy`, `Permissions-Policy`) are hard-set on every response
  (`middleware.py::SECURITY_HEADERS`, mirrored in the Go services). Login does not leak user existence.
- *Residual:* the `allow_origin_regex` permits any `localhost:<port>` and any `file://` origin to send credentialed
  requests — acceptable for the desktop but **must not** be the prod web origin policy on its own. Follow-up: ensure
  prod sets a single exact `WEB_ORIGIN` and relies on the regex only for the packaged desktop app.

**Denial of service**
- *Mitigation:* per-IP rate limits via slowapi, with **tighter limits on the sensitive `/auth/login` / `/auth/orgs` /
  `/auth/refresh` paths** (`rate_limit.py`, `SensitiveRateLimitMiddleware` in `main.py`); the JWKS fetch path is guarded
  by retry + **circuit breaker** so a slow auth-svc fails fast (`auth_dep.py`, `_jwks_breaker`).
- *Residual:* rate-limit state is per-process unless backed by shared Redis; app-level limits do not replace an edge
  WAF. Follow-up: terminate volumetric abuse at Caddy/WAF and back slowapi with Redis for multi-replica correctness.

**Elevation of privilege**
- *Mitigation:* roles come from the signed token; admin-only routes go through `require_org_admin` (`auth_dep.py`).
  Cross-org access (IDOR) is denied at the app layer **and** by Postgres RLS (B4). `scripts/security-authz.ts` asserts
  this; see §10.7 for the broader coverage.
- *Residual:* the role model is coarse (`org_admin` vs member, plus a single committed Owner role per organization — see
  [`operations/OWNER_GOVERNANCE.md`](./operations/OWNER_GOVERNANCE.md)). Follow-up: finer-grained RBAC / per-resource
  permissions if the product grows.

### 10.3 B2 — Edge ↔ Services (authenticated request path)

Caddy proxies by service name on the internal network; each service independently verifies the JWT (no implicit trust
of "it came from Caddy").

**Spoofing / Elevation**
- *Mitigation:* every service re-verifies the Bearer token against the JWKS (`auth_dep.py` in Python; the equivalent
  JWKS verifier in the Go services) — a service never trusts an upstream-asserted identity. JWKS is cached 5 min and
  **force-refreshed on an unknown `kid`**, enabling overlap-free key rotation ([`OPERATIONS.md`](./OPERATIONS.md) §4).
- *Residual:* the internal service network is flat in dev compose; in prod, rely on k8s NetworkPolicy / segmentation so
  services aren't directly reachable except via the edge.

**Tampering / Information disclosure (in transit)**
- *Mitigation:* TLS terminates at Caddy; for service-to-Postgres and service-to-service in prod, `sslmode=require` (the
  runbook in [`OPERATIONS.md`](./OPERATIONS.md) §3 uses `verify-full`) and an isolated network. Canonical error
  envelopes avoid leaking stack traces.
- *Residual:* edge→service hops inside the cluster are plaintext unless an mTLS mesh is added. Follow-up: service
  mesh / mTLS for east-west traffic in regulated deployments.

**Denial of service**
- *Mitigation:* per-service rate limits + bounded timeouts; readiness/liveness probes (`/healthz`, `/readyz`) let the
  orchestrator shed unhealthy pods.
- *Residual:* no global concurrency budget across services; a hot path (`notification.events.v1`) is scaled by
  partition count, not by backpressure ([`OPERATIONS.md`](./OPERATIONS.md) §5).

**Repudiation** — same audit/request-id story as B1.

### 10.4 B3 — Service ↔ Service (internal `X-Internal-Token`)

Trusted, JWT-free endpoints for service-to-service calls: `auth-svc` `/internal/users/{id}`,
`/internal/audit/verify/{org_id}`, and `/internal/outbox-events/{outbox_id}` (`auth-svc/app/routes/internal.py`),
messaging-svc internal delivery (`services/messaging-svc/internal/api/internal_delivery.go`), and ws-gateway's delivery
client (`services/ws-gateway/internal/delivery/delivery.go`), consumed by `email-worker` and the gateways.

**Spoofing**
- *Mitigation:* **one secret per exposing service** — `AUTH_INTERNAL_TOKEN`, `TASK_INTERNAL_TOKEN`,
  `MESSAGING_INTERNAL_TOKEN`, `WS_GATEWAY_INTERNAL_TOKEN`, `INTEGRATIONS_INTERNAL_TOKEN` — replacing the single shared
  `TB_INTERNAL_TOKEN` every service used to carry: a caller now holds only the secrets of the services it actually
  calls, so compromising one caller's config no longer impersonates every internal endpoint platform-wide. Enforced by
  one shared helper per language (`services/shared/internal_auth` Python, `services/shared/internalauth` Go), both
  **failing closed** (rejecting every call when the expected token is unset) and constant-time
  (`secrets.compare_digest` / `subtle.ConstantTimeCompare`) — this closes what was previously a real Go/Python
  divergence (the Go check used to fail *open*).
- *Residual (real):* every one is still a static, long-lived shared secret (not mTLS / short-lived workload identity) —
  a leaked token is valid until manually rotated. Deferred by explicit choice: mTLS/workload identity is a larger
  infrastructure change than that pass's ceiling. Follow-up: short-lived service identity (SPIFFE/mTLS).

**Tampering / Information disclosure**
- *Mitigation:* these endpoints are **not mounted under the public CORS/JWT surface** (documented in `internal.py` and
  messaging-svc `api.go`); the cross-org `/internal/users/{id}` lookup runs under an explicit `set_bypass_rls` and
  returns only a narrow `UserDTO`. The password-reset / email-verification / invite links minted by
  `account_service.py` / `invites_service.py` never reach Kafka in raw form: `events/poller.py` redacts
  `resetUrl`/`verifyUrl`/`inviteUrl` from the published event and substitutes `outboxId`, and `email-worker` **pulls**
  the actual link via the token-gated `/internal/outbox-events/{outbox_id}` endpoint (allow-listed to exactly these
  three event types, `Cache-Control: no-store`) rather than the secret ever being published to a broker with no ACL
  enforcement. Rows are redacted once their `expiresAt` passes, and single-use consumption still invalidates them
  regardless of who read the row.
- *Residual:* `bypass_rls` is the one code path that disables the DB backstop — it must remain confined to these audited,
  secret-gated handlers. Follow-up: a lint/test that flags any new `set_bypass_rls` / `withBypass` call site. The Kafka
  broker itself still has **no ACL enforcement** — no longer a live exposure path for this specific secret (it is not
  published any more), but still worth doing for defense-in-depth against future event types.

**Elevation of privilege**
- *Mitigation:* the internal surface is intentionally tiny (user lookup, audit verify, outbox-event pull, message
  delivery) and mostly read-only; possession of one service's token does not grant a general cross-org API, and no longer
  grants access to every OTHER service's internal surface either.
- *Residual:* each per-service token is still a single high-value credential for that service's internal surface.
  Rotation is covered in §6.

### 10.5 B4 — Services ↔ Datastores (Postgres / Kafka / Redis)

**Spoofing / Elevation**
- *Mitigation:* **per-service least-privilege DB roles** — each service connects as its own login that can reach only its
  own database, `CONNECT` revoked from `PUBLIC` (`infra/postgres/init/02-create-roles.sh`,
  [`OPERATIONS.md`](./OPERATIONS.md) §3); the superuser is init/migration-only.
- *Residual:* a compromised service still has full DML on its own DB; RLS limits *cross-org* reach, not intra-service
  blast radius.

**Tampering**
- *Mitigation:* the **tamper-evident audit log** is a SHA-256 hash chain (`entry_hash = SHA256(prev_hash ||
  canonical(...))`, `auth-svc/app/service.py`), serialized per org via a transaction-scoped advisory lock so concurrent
  writers can't fork the chain; any edit/delete/reorder is caught by `verify_audit_chain` (`/internal/audit/verify/{org_id}`).
- *Residual:* the chain is verifiable but stored in the same DB an attacker with write access could truncate;
  detection (not prevention) of tail-truncation. Follow-up: periodically anchor the latest `entry_hash` externally
  (WORM bucket / notarization).

**Information disclosure**
- *Mitigation:* PII and user content are **AES-256-GCM encrypted at rest with a per-org DEK** (`*_enc` columns), AAD
  bound to `org_id` (§3); DEKs are wrapped by a KEK; email has an HMAC **blind index** for login lookup without
  decrypting. TLS / `sslmode=require` and Redis auth in prod ([`OPERATIONS.md`](./OPERATIONS.md) §1, §3).
- *Residual:* metadata (org/user ids, timestamps, status) is intentionally unencrypted for queryability; the server is
  the crypto boundary (not E2E) so a compromised app process can decrypt. Crypto-shredding (deleting the `org_keys` row)
  is the erasure lever (§4). KEK provider status and the unverified prod provider are in §3.

**Repudiation**
- *Mitigation:* RLS is **ENABLE + FORCE** on every org-bearing table so even the schema-owning role is policed; the
  policy keys off the transaction-local `app.org_id` GUC and **fails closed** (`NULLIF(...,'')::uuid` → unset GUC sees
  zero rows) — see `*/migrations/*rls.sql`. `app.bypass_rls` is the only escape and is set only by trusted server code.
- *Residual:* RLS correctness depends on every query running inside the org-scoped transaction (`withOrg` in Go,
  `set_org_guc` in Python); a future query that forgets the wrapper fails closed (good) but breaks features (caught by
  the IDOR suite + tests).

**Denial of service**
- *Mitigation:* connection pooling, bounded queries (keyset pagination in the inbox), Kafka partitioning for fan-out
  parallelism.
- *Residual:* single-broker Kafka in compose is not HA — prod must run a multi-broker cluster with
  `REPLICATION_FACTOR=3` ([`OPERATIONS.md`](./OPERATIONS.md) §5).

### 10.6 B5 — Desktop Electron IPC (renderer ↔ preload ↔ main)

The desktop app (`apps/desktop`) splits privilege between an untrusted **renderer** (web content) and the trusted
**main** / utilityProcess (Node, filesystem, WS).

**Spoofing / Elevation of privilege**
- *Mitigation:* every `BrowserWindow` is created with `contextIsolation: true`, `nodeIntegration: false`
  (`apps/desktop/src/main/windows.ts`, `chat-sticky-manager.ts`). The renderer gets **only** a fixed, typed surface via
  `contextBridge.exposeInMainWorld` (`apps/desktop/src/preload/index.ts`) — `setToken`, `pinTask`, `listPinned`, WS
  event subscription, RTC signaling, file-sink, incremental hash — never raw `ipcRenderer` or Node APIs.
- *Residual:* `sandbox: false` (the preload uses `ipcRenderer`), so a renderer RCE has a slightly larger preload surface
  than a fully sandboxed one. Follow-up: move to `sandbox: true` with a sandbox-compatible preload where feasible.

**Tampering**
- *Mitigation:* `webContents.setWindowOpenHandler` denies in-app window creation and routes external URLs to the OS
  browser (`windows.ts`). The WebRTC file receiver streams chunks to a main-process disk sink and verifies a **sha256**
  of the completed file (`filesink:finish` → `apps/desktop/src/main/file-sink.ts`), so a tampered/corrupt transfer is
  rejected.
- *Residual:* IPC channel arguments from the renderer (e.g. `task:pin`, `filesink:*` paths/ids) are trusted inputs to
  main; main must continue to validate them (path confinement to Downloads, id format) rather than assume a
  well-behaved renderer.

**Information disclosure**
- *Mitigation:* the access token lives in the renderer and is **pushed** to the utilityProcess via IPC (`auth:token`)
  only for WS/REST use; the long-lived refresh **cookie** stays in the renderer/session, and the host asks the renderer
  for a fresh token via `token:request` rather than persisting credentials in main.
- *Residual:* a malicious local process / renderer compromise can read the in-memory access token (short-lived by
  design). Deep-link invite tokens arrive via `taskboard://` (`deeplink:invite`) and should be treated as
  attacker-influenced input.

**Denial of service / Repudiation** — local-only surface; covered by the same server-side rate limits and audit log once
IPC actions hit the API.

### 10.7 Cross-cutting controls and verification

- **Supply chain (build tampering/disclosure):** CI runs CodeQL, manual `workflow_dispatch` only pending a paid GitHub
  Code Security licence (`codeql.yml`), Semgrep + gitleaks + SBOM/syft on every push/PR (`security-extra.yml`), and
  Trivy/govulncheck/pip-audit (`ci.yml`). Evidence matrix: §11.5.
- **Cross-org isolation proof:** `scripts/security-authz.ts` (per-user lookup, directory, tasks, inbox isolated across
  two real orgs) is one entry in a broader CI coverage table, not the sole proof of authz correctness: internal-secret
  identity per callee, raw-secret-never-on-Kafka + pull-endpoint auth, token single-use/lifecycle and invite lifecycle
  invariants, and MFA correctness each have their own dedicated tests. The full property → test mapping is the Phase 0
  coverage table in [`AUTH_AUTHZ_REMEDIATION_PLAN.md`](./AUTH_AUTHZ_REMEDIATION_PLAN.md).
- **Secrets:** `keys/*.pem`, `.env*` are gitignored; gitleaks scans every push; rotation runbooks in
  [`OPERATIONS.md`](./OPERATIONS.md) and §6.

### 10.8 Top residual risks (prioritized follow-ups)

1. **Internal service auth is per-service static shared secrets, not mTLS / short-lived workload identity** — each
   exposing service has its own token (B3, resolved from a single shared `TB_INTERNAL_TOKEN`), but a leaked token is
   valid until manually rotated. Move to SPIFFE/mTLS.
2. **KMS provider status** — only the `vault-transit` backend is wired (`aws-kms`/`gcp-kms` not implemented); confirm
   that production uses `DATA_KEK_PROVIDER=kms` with Vault, or accept the `dev` passphrase provider as the residual risk
   (B4, §3).
3. **Audit chain truncation is detectable but not prevented** — externally anchor the latest `entry_hash` (B4).
4. **MFA is not mandatory platform-wide** — TOTP exists (opt-in, plus an org-admin-mandatory policy with a grace
   period), but a member who never enrolls and whose org never turns the policy on has no second factor (B1).
5. **East-west traffic is unauthenticated/plaintext inside the cluster** — add NetworkPolicy + mTLS (B2/B3).
6. **`sandbox: false`** in Electron windows — move toward a sandboxed preload (B5).
7. **Kafka has no broker-level ACL enforcement** — no longer a live exposure path for the secret-on-the-bus issue (the
   Phase 3 remediation removed it from the bus entirely), but worth doing for defense-in-depth (B3).

---

# Part 3 — Compliance control matrix (SOC 2 / ISO 27001)

## 11. Compliance

Auditor-facing mapping of control areas to their **concrete implementation** and the **evidence** an assessor can
inspect (a migration, a test, a CI workflow run, or a config file). "CI run" means the corresponding GitHub Actions job.
Evidence state: every row below is Implemented per the source document; none was re-verified against a running system
or a CI run on 2026-12-04 (file existence only was spot-checked).

### 11.1 Access control and authorization (SOC 2 CC6.1–CC6.3 / ISO A.5.15, A.8.2, A.8.3)

| Control | Implementation | Evidence |
|---|---|---|
| Authenticated identity from verified tokens only | EdDSA Bearer JWT verified against JWKS; `org_id`/`roles` read from **verified claims, never headers** | `services/auth-svc/app/security/auth_dep.py::get_principal` |
| Role-based admin gating | `require_org_admin` dependency on admin routes | `auth_dep.py::require_org_admin` |
| Per-org isolation (app layer) | Every query scoped by `org_id` from the token | `scripts/security-authz.ts` (cross-org IDOR suite) |
| Per-org isolation (DB backstop) | Postgres **RLS ENABLE + FORCE** on every org-bearing table; fail-closed on unset GUC | `services/auth-svc/migrations/0003_rls.sql`, `services/task-svc/migrations/003_rls.sql`, `services/messaging-svc/migrations/0007_rls.sql` |
| Least-privilege DB roles | One login role per database, `CONNECT` revoked from `PUBLIC`, superuser for init only | `infra/postgres/init/02-create-roles.sh`; [`OPERATIONS.md`](./OPERATIONS.md) §3 |
| IDOR / cross-org regression test | Two real orgs; user-lookup, directory, tasks, inbox asserted isolated — one entry in a broader CI coverage table, not the sole authz proof | `scripts/security-authz.ts`; CI test jobs; property → test mapping in [`AUTH_AUTHZ_REMEDIATION_PLAN.md`](./AUTH_AUTHZ_REMEDIATION_PLAN.md) Phase 0 |
| Multi-factor authentication | TOTP + single-use backup codes, opt-in per member (WebAuthn/passkeys built and removed — migration `0020_remove_webauthn.sql`); org-admin-mandatory policy with a grace-period rollout before login blocks an unenrolled admin | `services/auth-svc/app/routes/mfa_totp.py`, `mfa_challenge.py`; `routes/mfa_service.py::mfa_gate` |

### 11.2 Encryption at rest and in transit (SOC 2 CC6.7 / ISO A.8.24, A.5.33)

| Control | Implementation | Evidence |
|---|---|---|
| Column encryption at rest | AES-256-GCM, random 96-bit nonce, **AAD = `org_id`**, self-describing blob with embedded `key_version` | `services/shared/crypto/crypto.py` (auth-svc, task-svc, integrations-svc, telemetry-svc); messaging-svc crypto (Go, independent implementation of the same format) |
| Envelope keys, per-org DEK | 32-byte DEK per org, wrapped by a KEK, stored in `org_keys` | `crypto.py::Cryptor`; each service keeps its OWN `org_keys` table in `*/migrations/*column_encryption*.sql` |
| KEK provider (prod vs dev) | `KMSKEKProvider` (KMS/Vault interface) vs `DevKEKProvider` (Argon2id-derived) | `crypto.py`; `DATA_KEK_PROVIDER` (not present in `.env.prod.example`, which configures only the passphrase provider). Provider status and caveat: §3 |
| Lazy key rotation | `key_version` embedded per ciphertext; old rows decrypt with their generation | `crypto.py::decrypt` / `_dek_for_version` |
| Blind index for encrypted lookup | `HMAC-SHA256(static_key, normalized(value))` for login-by-email | `crypto.py::Cryptor.blind_index`; §2 |
| TLS in transit | Caddy terminates TLS (ACME); Postgres `sslmode=require`, Redis auth in prod | `infra/caddy/Caddyfile`; [`OPERATIONS.md`](./OPERATIONS.md) §2–§3 |
| OWASP transport headers | HSTS, `X-Frame-Options: DENY`, nosniff, CSP, Referrer/Permissions-Policy on every response | `services/auth-svc/app/middleware.py::SECURITY_HEADERS` (mirrored in Go) |

### 11.3 Audit logging and monitoring (SOC 2 CC7.2–CC7.3 / ISO A.8.15, A.8.16)

| Control | Implementation | Evidence |
|---|---|---|
| Tamper-evident audit log | SHA-256 **hash chain** `entry_hash = SHA256(prev_hash \|\| canonical(...))`; per-org advisory lock prevents chain forks | `services/auth-svc/app/service.py::write_audit` |
| Audit chain verification | Re-walks the chain, returns `{ok, broken_at, reason}` | `service.py::verify_audit_chain`; endpoint `routes/internal.py` (`/internal/audit/verify/{org_id}`) |
| Request traceability | `X-Request-Id` on every response, bound into structured logs | `middleware.py::RequestIDMiddleware` |
| Telemetry | OTEL traces + Prometheus `/metrics` (RED) | `services/auth-svc/app/main.py`; `infra/observability/*` |
| Member-admin actions audited | role change / suspend / reactivate / remove, plus a member's self-service `member.left`, written to the hash chain | `routes/members_service.py` (`member.*` actions) |
| Authentication events audited | login, failed login, logout, org switch | `routes/session_events.py` |
| Audit trail readable by the tenant | `GET /auth/audit` (org_admin), keyset-paginated | `routes/members.py::list_audit`; Members → Security tab |

### 11.4 Change management (SOC 2 CC8.1 / ISO A.8.32, A.8.25)

| Control | Implementation | Evidence |
|---|---|---|
| CI gate: lint | ruff (Py), golangci-lint (Go), eslint + tsc (JS/TS) | `ci.yml` (Lint jobs) |
| CI gate: tests | pytest, `go test -race`, vitest across workspaces | `ci.yml` (Test jobs) |
| CI gate: build | web + desktop build | `ci.yml` (Build job) |
| Image build provenance | **Not provided by CI.** No image-build workflow exists (`build-images.yml` was a stale, never-run copy that was deleted — see [`DEPLOY.md`](./DEPLOY.md)). `ci.yml` builds 9 service images (`security-trivy-image`, `load: true`, never pushed or stored) only to scan them with Trivy, plus the doc-converter image for its own tests; telemetry-svc, sticky-svc, sticky-relay, delivery-svc and graph-gw are not built in CI at all. Production images are built on the deploy host by `make prod-deploy` (invoked over SSH by `deploy-prod.yml`) or by the `Jenkinsfile` when `REGISTRY` is set, and tagged with the git commit; no image signing or attestation was found | `Makefile` (`prod-build`, `prod-deploy`), `Jenkinsfile`, `deploy-prod.yml` |
| Idempotent, reviewable migrations | RLS/migrations guarded by existence checks, safe to re-run | `services/*/migrations/*.sql` |

### 11.5 Vulnerability and supply-chain management (SOC 2 CC7.1 / ISO A.8.8, A.8.28)

| Control | Implementation | Evidence |
|---|---|---|
| SAST (semantic) | CodeQL — **manual (`workflow_dispatch`) only**, not on every push; automatic code-scanning upload needs a paid GitHub Code Security licence this repo doesn't have, so push/PR/schedule triggers stay off until it's purchased (see the workflow's header comment) | `codeql.yml` |
| SAST (rules) | Semgrep (`p/ci`, `p/secrets`), SARIF uploaded, on every push/PR | `security-extra.yml` (semgrep job) |
| Secret scanning | gitleaks on every push/PR | `security-extra.yml` (gitleaks job) |
| Dependency / image scanning | Trivy filesystem scan (**blocking** on CRITICAL) + per-image scan (**surfaced, non-blocking** — base-image CVEs shouldn't gate merges), govulncheck (Go, blocking), pip-audit (Py, blocking), npm-audit (allowlist-gated, blocking) | `ci.yml` (Security jobs) |
| SBOM | syft SPDX SBOM artifact, on every push/PR | `security-extra.yml` (sbom job) |
| Accepted dependency advisories | `deepmerge` GHSA-gcqx-w48m-w2h4 — Deferred | §9 |

### 11.6 Incident response (SOC 2 CC7.4–CC7.5 / ISO A.5.24–A.5.26)

| Control | Implementation | Evidence |
|---|---|---|
| Breach response runbook | isolate, rotate secrets, revoke sessions, scope via audit log | §6 |
| Signing-key compromise | overlapping JWKS publication + `JWT_KID` bump + retire | [`OPERATIONS.md`](./OPERATIONS.md) §4; §6 |
| KEK compromise | rotate KEK, re-wrap `org_keys` DEKs (data unchanged) | §6 |
| Session revocation | refresh-family revoke; reuse-detection auto-revokes | `service.py::rotate_refresh_token` / `revoke_family_by_token` |
| Brute-force / credential stuffing | per-IP sensitive-path rate limits + failed-login signal | `rate_limit.py`; §6 |

### 11.7 Secrets management (SOC 2 CC6.1 / ISO A.8.24, A.5.17)

| Control | Implementation | Evidence |
|---|---|---|
| No secrets in VCS | `keys/*.pem`, `.env*` gitignored; gitleaks enforces | `.gitignore`; `security-extra.yml` |
| Runtime secret injection | Vault / cloud secret manager / External Secrets Operator | [`OPERATIONS.md`](./OPERATIONS.md) §1 |
| Internal service auth | One secret **per exposing service** (`AUTH_INTERNAL_TOKEN`, `TASK_INTERNAL_TOKEN`, `MESSAGING_INTERNAL_TOKEN`, `WS_GATEWAY_INTERNAL_TOKEN`, `INTEGRATIONS_INTERNAL_TOKEN`) via `X-Internal-Token`, replacing the single shared `TB_INTERNAL_TOKEN`; every checker **fails closed** + constant-time compare in both languages | `services/shared/internal_auth` (Python), `services/shared/internalauth` (Go); `routes/internal.py` |
| Raw secrets never reach Kafka | Password-reset/email-verify/invite links are redacted from the published event (`outboxId` substituted); `email-worker` pulls the real link via a token-gated, allow-listed internal endpoint instead | `services/auth-svc/app/events/poller.py`; `GET /internal/outbox-events/{outbox_id}` (`internal.py`) |
| Key provisioning per env | fresh Ed25519 keypair per environment; never ship dev keys | [`OPERATIONS.md`](./OPERATIONS.md) §4 |

Resolved: the **Go** services' `X-Internal-Token` check now fails closed and is constant-time, matching the Python
`auth-svc` reference (§10.4). Remaining residual: each per-service secret is still a static, long-lived shared secret
rather than short-lived/mTLS workload identity (§10.8 #1).

### 11.8 Data retention, DSAR and privacy (GDPR/CCPA; SOC 2 P-series / ISO A.5.34, A.8.10–A.8.11)

| Control | Implementation | Evidence |
|---|---|---|
| Data classification | Secret / PII / User content / Metadata tiers + protection per tier | §2 |
| Subject access / export | records retrievable by `user_id`/`org_id`; server decrypts on read | §4; `crypto.py::decrypt` |
| Right-to-erasure (crypto-shred) | delete the org's `org_keys` row → all `*_enc` columns unreadable in O(1) | §4; `org_keys` + `crypto.py` (no DEK ⇒ `CryptoError`) |
| Org erasure is self-service, delayed and reversible | admin-initiated with typed slug confirmation, a configurable grace period and a cancel path; the purge is a scheduled job ordered after the nightly backup, never an HTTP request | `services/auth-svc/app/routes/org_lifecycle.py`, `app/jobs/purge_orgs.py`, `infra/systemd/blisswork-org-purge.timer` |
| Org erasure reaches every store | crypto-shred first (immediate, consumer-independent), then `org.deleted` fans out to task/messaging/notification/telemetry/integrations; messaging also removes attachment BYTES, which are not application-encrypted | `services/messaging-svc/internal/kafka/consumer.go::purgeOrg`, `internal/blob/s3.go::RemoveOrg`, each service's `org_purge` module |
| Erasure survives its own audit trail | `audit_log` is inside the org's RLS scope and is destroyed with it, so a tombstone outside that boundary records the deletion | `deleted_orgs` table (`auth-svc/migrations/0009_org_deletion.sql`, never purged) + the `org.*` Kafka events |
| Per-user erasure | null/overwrite that user's `*_enc` columns | §4 |
| Retention | policy-driven; expired data crypto-shredded rather than bulk-deleted | §4 |
| Behavioural telemetry: purpose + retention | 90-day raw activity, daily rollups retained; day-partitioned so expiry is a `DROP TABLE` | [`TELEMETRY.md`](./TELEMETRY.md) §1, §3; `services/telemetry-svc/migrations/0001_init.sql` |
| Behavioural telemetry: data minimisation in use | per-event detail (timeline, sessions) browsable for 7 days only, clamped server-side; longer windows serve aggregates, not a play-by-play | `TELEMETRY.md` §3; `services/telemetry-svc/app/routes/timeline.py::_visible_floor` (test: `tests/test_visible_window.py` — if it breaks, the data-minimisation claim stops being true) |
| Behavioural telemetry: access control | a member reads only their own record; anyone else's requires org_admin | `services/telemetry-svc/app/routes/subject.py::resolve_subject` (+ its dedicated test suite) |
| Behavioural telemetry: transparency | in-product notice + self-service view of one's own record | `packages/app/src/features/ActivityNotice.tsx`, `packages/app/src/routes/MyActivity.tsx` |
| Behavioural telemetry: data minimisation | no window titles, no full-URL aggregates, message previews truncated + encrypted, no names/emails stored | `TELEMETRY.md` §1; `services/telemetry-svc/app/event_map.py::preview_of` |
| Retention enforcement is fail-loud | the prune refuses to drop a day that was never rolled up and exits non-zero | `services/telemetry-svc/app/jobs/prune.py::assert_rolled_up` |

### 11.9 Network and boundary protection (SOC 2 CC6.6 / ISO A.8.20–A.8.23)

| Control | Implementation | Evidence |
|---|---|---|
| Single TLS edge | Caddy is the only host-exposed service (80/443; media ports for calls and the DB admin port are separate, gated — see [`OPERATIONS.md`](./OPERATIONS.md) §7) | `infra/caddy/Caddyfile`; [`OPERATIONS.md`](./OPERATIONS.md) §2 |
| CORS allow-list | `WEB_ORIGIN` + scoped localhost/`app://`/`file://` regex, credentialed | `services/auth-svc/app/main.py` |
| Internal endpoints off the public surface | `/internal/*` not under public CORS/JWT | `routes/internal.py`; messaging-svc `api.go` |
| Network segmentation (prod) | k8s NetworkPolicy / isolated network | §1; §10.3 |

### 11.10 Endpoint / desktop client hardening (ISO A.8.1)

| Control | Implementation | Evidence |
|---|---|---|
| Electron context isolation | `contextIsolation: true`, `nodeIntegration: false` on all windows | `apps/desktop/src/main/windows.ts`, `chat-sticky-manager.ts` |
| Minimal IPC surface | fixed typed bridge via `contextBridge.exposeInMainWorld` | `apps/desktop/src/preload/index.ts` |
| Navigation containment | `setWindowOpenHandler` denies in-app windows, opens externally | `windows.ts` |
| File-transfer integrity | sha256-verified streamed receive | `apps/desktop/src/main/file-sink.ts` (`filesink:finish`) |
| Screenshot deterrence/detection | not prevention; scope and limits in §8 | `apps/desktop/src/main/screenshot-guard.ts`; `packages/app/src/lib/screenGuard.ts` |

### 11.11 Audit prep checklist

1. **Cross-org isolation:** run `npx tsx scripts/security-authz.ts` against a seeded multi-org stack — all checks PASS.
2. **Audit integrity:** `GET /internal/audit/verify/{org_id}` (with `X-Internal-Token`) returns `{ok: true}`.
3. **CI evidence:** point the auditor at the latest green run of `ci.yml` and `security-extra.yml`, plus the syft SBOM
   artifact. `codeql.yml` is `workflow_dispatch`-only (§11.5) — if no manual run exists yet, trigger one before the
   audit rather than pointing at an empty run history.
4. **Secrets:** confirm `keys/` and `.env*` are gitignored and the latest gitleaks job is clean.
5. **Crypto config:** record which KEK provider prod actually uses (`dev` passphrase, or `kms` with the `vault-transit`
   backend and its Vault variables set — §3) and confirm `COOKIE_SECURE=true` (`.env.prod.example`,
   [`OPERATIONS.md`](./OPERATIONS.md) §1).
6. **Open items:** review the residual-risk list in §10.8 for remediation status.

---

## Known limitations

- No evidence in this document was re-run on 2026-12-04; statements dated 2026-11-05 (Alertmanager routing) and
  2026-11-26 (`av` claim, KEK providers) retain those dates. Which KEK provider production runs is **Unknown** here.
- Single-source claims not independently re-checked: the count of images built in `ci.yml` (§11.4), CodeQL being
  manual-dispatch only, and the `deepmerge` dependency tree (§9).
- The threat model predates several services (integrations, telemetry, sticky, billing, delivery, Rust ports); it was
  not re-run for them.

## Related documentation

[`OPERATIONS.md`](./OPERATIONS.md) (secret injection, TLS, rotation, host hardening, WAF, mail),
[`operations/OWNER_GOVERNANCE.md`](./operations/OWNER_GOVERNANCE.md),
[`operations/DEPLOYMENT_AND_INFRASTRUCTURE.md`](./operations/DEPLOYMENT_AND_INFRASTRUCTURE.md),
[`AUTH_AUTHZ_REMEDIATION_PLAN.md`](./AUTH_AUTHZ_REMEDIATION_PLAN.md), [`TELEMETRY.md`](./TELEMETRY.md),
[`DEPLOY.md`](./DEPLOY.md), [`KEY-ROTATION.md`](./KEY-ROTATION.md). Merged from THREAT_MODEL.md and COMPLIANCE.md.

## Last verified

2026-12-04 — consolidated from 3 source documents (SECURITY, THREAT_MODEL, COMPLIANCE); not re-verified against a live
system. Cheap tree check on 2026-12-04: every cited code/config path was confirmed to exist, with these corrections made
in the text — GitHub workflows are in the git-root `.github/workflows/` (not under the app directory), `mfa_gate` lives
in `routes/mfa_service.py` (the old text said `mfa_service.py` at the app root), and the `Jenkinsfile` is at the app
root (old text said `Bliss-Work/Jenkinsfile`).
