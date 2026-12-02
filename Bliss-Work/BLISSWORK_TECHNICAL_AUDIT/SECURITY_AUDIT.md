# Security audit

## Findings

| ID | Severity | Classification | Evidence and verification |
|---|---|---|---|
| SEC-01 | High | CONFIRMED | WebSocket access tokens are carried as `?token=` and Caddy has explicit query redaction comments/rules (`infra/caddy/Caddyfile:18-31`). Verify all access/error/proxy/tracing logs and third-party APM redaction. |
| SEC-02 | High | LIKELY | Caddy blocks public introspection and internal paths (`Caddyfile:121-150`), but live host/path normalization and alternate encodings were not tested. Verify with non-destructive anonymous requests. |
| SEC-03 | High | NOT VERIFIED | Tenant isolation and IDOR resistance are present as authz code/tests in parts of the tree, but complete cross-tenant execution was unavailable. |
| SEC-04 | Medium | CONFIRMED | HTML CSP uses `style-src 'unsafe-inline'` and broad HTTPS/WSS connect sources (`apps/web/index.html:33-35`). Validate the effective edge CSP and reduce scope where compatible. |
| SEC-05 | Medium | CONFIRMED | Auth code includes HttpOnly/Secure/SameSite refresh-cookie intent, origin checks, JWT/JWKS verification and rate limiting. Configuration and live cookie/header behavior were not verified. |
| SEC-06 | Medium | NOT VERIFIED | Dependency vulnerability status cannot be freshly established without running the repository's scanners; no package installation or upgrade was performed. |
| SEC-07 | Medium | CONFIRMED | File/media and document conversion services exist with ClamAV/configuration references; upload size, content-type, decompression-bomb, path, and storage isolation need runtime tests. |
| SEC-08 | Medium | CONFIRMED | Billing webhook code verifies raw-body signatures and uses idempotent event storage patterns. Test replay, ordering, timestamp tolerance, and provider mismatch against disposable services. |

No secrets, tokens, credentials, or customer data are reproduced in this report. No exploit or destructive test was attempted.
