# Technical SEO readiness audit

## Status: blocked for public-content SEO

### Confirmed observations

- `apps/web/index.html:1-45` contains one generic title, language `en`, viewport, favicon, CSP meta, theme script, and root div. It does not contain description, canonical, robots, Open Graph, Twitter/X, hreflang, or JSON-LD.
- `apps/web/src/main.tsx:85` uses `createRoot`; no server rendering, static generation, prerender route, or dynamic head manager was found in the inspected source.
- `packages/app/src/App.tsx:138` selects BrowserRouter and `:173-212` defines signed-out/auth/admin routes; the main application is mounted under protected app routes later in the file.
- No repository `robots.txt` or sitemap implementation was found.
- Caddy has a SPA/static catch-all and many API/WebSocket handlers, but no verified SEO endpoint configuration was found in the inspected configuration.

### Required route policy (not implementation)

Indexable candidates cannot be confirmed from the codebase. Login, MFA, onboarding, invite acceptance, reset/verification, admin, workspace, mail, meeting, member, task, analytics, and settings routes should be treated as private or transactional until product ownership explicitly classifies them. Public landing/product/feature/pricing/docs/blog routes were not found as implemented route modules.

### Findings

| ID | Severity | Classification | Impact and verification |
|---|---|---|---|
| SEO-01 | High | CONFIRMED | Missing metadata infrastructure prevents reliable page-specific search presentation. Verify after a public route is identified by capturing initial HTML, not only post-JS DOM. |
| SEO-02 | High | CONFIRMED | No robots/sitemap source means crawl directives and URL discovery are undefined. Verify deployed endpoints with GET and XML validation. |
| SEO-03 | High | CONFIRMED | CSR shell makes content and metadata JavaScript-dependent. Verify with no-JS, mobile rendering, and crawler-like fetches. |
| SEO-04 | High | LIKELY | No explicit public/private boundary exists in the inspected shared route architecture; accidental exposure or accidental exclusion are both possible. Verify against product route inventory and auth behavior. |
| SEO-05 | Medium | NOT VERIFIED | Canonical conflicts, redirect chains, soft 404s, query parameters, orphan pages, and live status codes require a running deployment. |
| SEO-06 | Medium | NOT VERIFIED | Structured data support is absent from inspected sources; relevant schema types cannot be selected until public content types exist. |

No live environment was available, so no claim is made about actual crawl accessibility, TLS, deployed headers, or production redirects.
