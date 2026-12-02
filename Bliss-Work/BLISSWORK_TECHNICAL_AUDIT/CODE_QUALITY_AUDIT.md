# Code quality and maintainability audit

## Findings

| ID | Severity | Status | Evidence / verification |
|---|---|---|---|
| CQ-01 | High | CONFIRMED | Python/Go/Rust duplicate service families and migration/parity tooling create a large maintenance surface. Verify usage and deployment ownership before any cleanup. |
| CQ-02 | Medium | CONFIRMED | Generated outputs and large dependency/build trees are present in the repository checkout (`apps/desktop/out`, Rust build artifacts). Treat as artifact hygiene risk, not automatically dead code. |
| CQ-03 | Medium | POTENTIAL | Many `TODO`/`FIXME`/migration-status notes exist, but dynamic references and operational scripts mean text matches are not proof of dead code. Each candidate needs call graph/build verification. |
| CQ-04 | Medium | NOT VERIFIED | Circular dependencies, unused dependencies, type gaps, and unreachable code require successful typecheck/lint/build; the toolchain was unavailable. |
| CQ-05 | Low | CONFIRMED | Naming and package identity retain `task-board`/`@taskboard` while product branding is BlissWork. This is not a defect, but it increases onboarding and release traceability cost. |

No cleanup or refactoring was performed.
