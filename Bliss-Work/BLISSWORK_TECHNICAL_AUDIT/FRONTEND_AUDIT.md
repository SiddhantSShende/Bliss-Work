# Frontend architecture audit

## Findings

| ID | Severity | Status | Evidence / consequence / verification |
|---|---|---|---|
| FE-01 | High | CONFIRMED | `apps/web/src/main.tsx:85` mounts one client root; all route content depends on JavaScript. This is a discoverability and first-render risk for public pages. Verify with disabled-JS browser and initial HTML capture. |
| FE-02 | High | CONFIRMED | `packages/app/src/App.tsx:138-172` uses BrowserRouter and Suspense; direct deep links require edge fallback and lazy chunks. Verify every route with hard refresh and stale-chunk recovery. |
| FE-03 | Medium | CONFIRMED | The route table has explicit error boundaries and lazy loading (`App.tsx:72-107`, `:163-171`), which is positive, but the size and failure behavior of every chunk were not measured. |
| FE-04 | Medium | CONFIRMED | Shared app dependencies include LiveKit, ExcelJS, Framer Motion, QR code, i18n, and multiple UI stacks. They are likely useful but make bundle and main-thread budgets important. Build with installed dependencies and inspect chunk sizes. |
| FE-05 | Medium | LIKELY | Optional build-time service bases fall back to localhost for several services (`apps/web/src/main.tsx:58-80`). Production fail-fast checks cover only a subset, so a production bundle can be operationally incomplete without failing the build. Verify with a production build matrix. |
| FE-06 | Medium | CONFIRMED | The app defines auth, admin, onboarding, invite, meeting, mail, settings, and private workspace routes; no public content route module was found in the inspected route table. Verify against product requirements. |
| FE-07 | Low | CONFIRMED | Accessibility and responsive behavior are implemented across shared components but no automated axe/accessibility or browser matrix result was available. Validate keyboard navigation, focus traps, labels, reduced motion, and mobile viewport behavior. |
| FE-08 | Medium | NOT VERIFIED | API request duplication, unnecessary rerenders, memory leaks, layout shift, and browser compatibility require runtime profiling; no measurements are claimed. |

## Positive controls

React StrictMode, route-level lazy loading, route/error boundaries, shared zod contracts, React Query, stale chunk recovery, CSP intent, and platform-specific shared code are present.

## SEO-relevant conclusion

The current frontend is an authenticated application shell, not an SEO rendering architecture. A public site should be isolated into explicit routes/build output with server-visible metadata and a crawler-safe navigation policy before SEO work begins.
