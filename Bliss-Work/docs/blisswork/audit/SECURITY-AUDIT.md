# BlissWork Security Audit

**Purpose:** Record source-visible findings and unresolved verification.

## High findings

| ID | Severity | Status | Finding | Verification |
|---|---|---|---|---|
| SEC-01 | High | LIKELY | WebSocket bearer token is in a query parameter | Redact edge/proxy/tracing logs; test direct browser behavior |
| SEC-02 | High | NOT VERIFIED | Service/tenant isolation has not been proven across every resource | Execute cross-org negative tests in disposable environment |
| SEC-03 | High | LIKELY | Legacy/Rust service parity and deployment routing may expose contract drift | Verify deployed image selection and parity suite |
| SEC-04 | High | NOT VERIFIED | Billing provider signature/replay/reconciliation behavior has not run in live/disposable provider tests | Execute signed event, duplicate, delay and refund scenarios |
| SEC-05 | High | NOT VERIFIED | Database migration/upgrade/index/restore behavior has not run | Run migration and restore matrix |

## Medium findings

| ID | Severity | Status | Finding | Verification |
|---|---|---|---|---|
| SEC-06 | Medium | CONFIRMED | CSP includes broad/unsafe directives in static web HTML | Verify effective headers and replace broad directives |
| SEC-07 | Medium | CONFIRMED | Internal/public route separation depends on Caddy configuration | Live edge bypass probe |
| SEC-08 | Medium | NOT VERIFIED | Electron preload/IPC/navigation behavior has not been runtime-tested | Package and run Electron security matrix |
| SEC-09 | Medium | NOT VERIFIED | Upload MIME, size and malware controls require runtime confirmation | Upload disposable valid/invalid content |
| SEC-10 | Medium | NOT VERIFIED | Backup restore and key rotation operational evidence absent | Execute authorized restore/rotation exercise |

## Low/informational

| ID | Severity | Status | Finding | Verification |
|---|---|---|---|---|
| SEC-11 | Low | CONFIRMED | Public HTML and route architecture appear application-focused | Document public/private crawl boundaries |
| SEC-12 | Informational | CONFIRMED | Source contains extensive audit and operational controls | Maintain with runtime evidence |

## Electron security checklist

- contextIsolation
- nodeIntegration disabled
- sandbox enabled
- preload API allowlist
- IPC sender/origin validation
- navigation/window-open restrictions
- external URL policy
- CSP/effective security headers
- ASAR/fuses/signing/notarization

## Secrets

No production secrets were opened or published. Secret values must remain in environment/secret stores and public docs must use placeholders.

