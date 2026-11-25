# BW2-03 — Messaging 401 investigation and crypto compatibility

**Status:** evidence assembled; 401 root cause is not established; no ciphertext change recommended
**Scope:** `messaging-svc` and the desktop token-refresh path. No auth, crypto, or production behavior changed.

## Exact unresolved question

Can the intermittent messaging `401` be reproduced and attributed to a missing
Bearer header, an invalid/expired JWT or JWKS/issuer failure, an authorization
version/guard rejection, or an upstream refresh-token race? The reported issue is
not yet shown to be a cryptographic failure. Separately, has the Go messaging crypto
implementation been dynamically verified against `bliss-crypto` in both directions?

## Verified implementation evidence

- `/api/v1` messaging routes run the per-IP limiter and then
  `jwtauth.Verifier.Middleware` before handlers
  ([api.go](../../../../services/messaging-svc/internal/api/api.go)).
- The verifier requires a `Bearer ` header, validates signature/JWKS, issuer,
  expiration and required claims, then runs the Redis-backed authz-version guard.
  Its diagnostic distinguishes missing Bearer, parse failure, guard rejection, and
  successful authentication without logging the token
  ([jwtauth.go](../../../../services/shared/jwtauth/jwtauth.go)).
- `api_helpers.go` separately logs a temporary diagnostic for `403` authorization
  refusals ([api_helpers.go](../../../../services/messaging-svc/internal/api/api_helpers.go)).
  It explicitly says that path is downstream of successful JWT authentication; it
  is not evidence that the intermittent `401` was rooted in authorization or crypto.
- In the desktop, the utility process requests a token over IPC. The renderer
  routes the request through shared `refreshSession` single-flight logic and
  forwards the result ([main.tsx](../../../../apps/desktop/src/renderer/main.tsx),
  [token-bridge.ts](../../../../apps/desktop/src/main/token-bridge.ts), and
  [ws-process.ts](../../../../apps/desktop/src/main/ws-process.ts)). This is a
  mitigation against concurrent token rotation, not proof that this was the
  BW2-03 cause or that every client path uses the same coordinator.
- `session-token.ts` documents a separate packaged-`file://` SameSite=Lax cookie
  persistence failure and its mirror-from-response-header fix. That historical
  failure can present a spent refresh token and trigger family revocation, but the
  repository does not establish that it caused the messaging 401.
- Messaging crypto is AES-256-GCM with organization-ID AAD and a versioned
  ciphertext envelope, using per-org DEKs and Vault Transit in production.
  `bliss-crypto` documents the same legacy format
  ([crypto.go](../../../../services/messaging-svc/internal/crypto/crypto.go),
  [bliss-crypto README](../../../../rust-services/crates/bliss-crypto/README.md)).
- The current migration status records dynamic Rust↔real-Python `Cryptor`
  compatibility with zero mismatches. It does **not** establish that the Go
  messaging interop test has run; that test source was marked unexecuted when
  written ([crypto_interop_vectors_test.go](../../../../services/messaging-svc/internal/crypto/crypto_interop_vectors_test.go)).
- JWT middleware rejects before messaging handlers execute. The repository
  evidence therefore provides no causal path from ciphertext serialization or
  AES-GCM decryption to this middleware's 401 response.

## Root-cause conclusion and recommended remediation

**Root cause remains unproven.** The desktop contains mitigations for two plausible
refresh-token failure modes, but source inspection cannot establish which deployed
request failed or whether the mitigations resolved it. Do not relabel the issue as
a crypto bug, and do not change token rotation or ciphertext behavior based on a
hypothesis.

1. Correlate client `[authDiag:response]`, messaging `authdiag`, auth-svc refresh
   outcomes, and request IDs for a captured 401. Classify it as missing Bearer,
   JWT/JWKS/issuer/expiry parse failure, or authz guard rejection. Never log tokens;
   if refresh-family correlation is needed, use a non-reversible, short-lived
   fingerprint that security approves.
2. Reproduce concurrent expiry/refresh from the renderer, utility-process WebSocket,
   and API request with a deterministic test barrier. Verify that only one rotating
   refresh token is consumed, the new access token reaches both clients, and an
   unavailable renderer settles the utility request without hanging.
3. If missing Bearer is observed, inspect each request construction/retry path and
   token update ordering. If refresh reuse is observed, fix/coalesce at the
   authenticated refresh coordinator; do not weaken reuse detection or extend
   token validity without security-owner approval.
4. Keep the existing ciphertext envelope, AAD, key-version, DEK rotation, and
   historical decryption behavior unchanged. Reuse `bliss-crypto`; do not rewrite
   encrypted data or introduce a new envelope.

### Crypto interoperability proof still required

- Run the existing Go fixed-vector/interoperability tests in the legacy Go
  environment and record the result.
- Add a three-way dynamic corpus: Go writes/Rust reads, Rust writes/Go reads, and
  Python verifies both. Cover envelope bytes, key versions, UTF-8 org IDs, wrong-org
  AAD, tampering, wrapped DEKs, blind indexes, and legacy rows.
- Against disposable PostgreSQL and a test Vault-compatible endpoint, verify
  `org_keys` lookup, first-key creation/rotation transaction behavior, concurrent
  first-key creation, rollback, cache invalidation, and old-key decryption.
- Differentially verify messaging API/storage behavior with existing ciphertexts;
  no production data should be migrated for the test.

## Alternatives, security implications, and owner approval

| Alternative | Consequence |
|---|---|
| Treat 401 as a JWT/client-path investigation; keep crypto format (**recommended**) | Preserves current auth and stored ciphertext while producing an attributable failure. |
| Change refresh rotation or grace semantics before reproduction | Could weaken replay/reuse detection and broaden session theft impact. Requires explicit auth/security approval and adversarial tests. |
| Change ciphertext/envelope or re-encrypt stored data | Risks unreadable historical messages and mixed-version incompatibility. No evidence currently justifies this. |
| Port messaging with `bliss-crypto` after Go/Rust proof | Reuses the established format; the direct Go proof remains an implementation acceptance gate. |

**Owner approval required:** accept the root-cause evidence and any change to
refresh/reuse behavior; confirm the fixed ciphertext format remains the contract.
Do not silently treat existing desktop mitigations as proof of closure.

**Service unblocked by the auth decision:** messaging-svc authentication work only
after a reproducible failure is classified or the owner explicitly accepts the
remaining risk. Crypto porting can proceed against the existing format once the
Go/Rust differential tests are available; it does not require a format decision.

## Rust implementation implications (messaging-svc is NOT_STARTED)

- The crypto envelope is fixed: Rust reuses `bliss-crypto` (Rust-versus-real-Python `Cryptor` interop is already evidenced with 0
  mismatches). What is **not** evidenced is Go-versus-Rust; messaging-svc is Go, so a Rust port cannot be accepted until the three-way
  corpus above exists. That test work does not depend on any owner answer.
- Authentication: `bliss-auth` already reproduces the shared JWT verifier behaviour; the open item is classifying the intermittent
  401, which is a deployed-environment investigation, not a code change, and must not alter refresh-token rotation or reuse detection.

## Decision form (owner to complete)

| # | Decision | Options | Recommended | Owner answer |
|---|---|---|---|---|
| 1 | Treat the 401 as a JWT/client-path investigation (no crypto change) | accept / reject | **accept** | |
| 2 | Any change to refresh rotation, grace or reuse detection before a reproduction | forbid / allow with security approval and adversarial tests | **forbid until reproduced** | |
| 3 | Ciphertext envelope, AAD and key-version format remains the contract | confirm / change | **confirm** | |
| 4 | Accept the residual risk of porting messaging authentication before a captured 401 is classified | accept / hold auth port until classified | hold the auth part, proceed with crypto/storage | |
| 5 | Approve capture of a request-ID-correlated 401 across desktop, messaging and auth-svc logs | yes / no | **yes** (no tokens logged) | |

Unblocked by answers 1 to 3: crypto and storage porting against the fixed format. Answer 4 gates messaging authentication only.
