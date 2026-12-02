# Testing and reliability audit

## Test inventory

The repository contains frontend Vitest tests, mobile Jest configuration, Python tests, Go tests, Rust unit/PostgreSQL tests, loadtest/k6 scripts, migration/parity scripts, smoke checks, CI definitions, and backup restore scripts.

## Execution result

- `npm run typecheck`: could not start; `tsc: not found` in every workspace.
- `npm test --silent`: could not start; `vitest: not found` and `jest: not found`.
- `cargo check --workspace`: could not start; `cargo: command not found`.

## Findings

| ID | Severity | Status | Evidence / verification |
|---|---|---|---|
| TEST-01 | High | CONFIRMED | Current environment cannot run the declared validation commands. Provision pinned toolchains in CI and rerun. |
| TEST-02 | High | NOT VERIFIED | Critical journeys—signup/login/refresh/MFA, org isolation/RBAC, invite, billing/webhooks/refunds, task/message/media, WebSocket reconnect, desktop deep links, mobile permissions—need a passing integration/E2E matrix. |
| TEST-03 | Medium | CONFIRMED | PostgreSQL-specific, differential, load and smoke scripts exist, but no result was produced in this audit. Distinguish mocked tests from production-like contract tests. |
| TEST-04 | Medium | NOT VERIFIED | Flakiness, duration, coverage, and mutation effectiveness cannot be assessed without running suites. |
| TEST-05 | Medium | CONFIRMED | Jenkins contains language-specific test stages and deployment smoke/rollback controls (`Jenkinsfile:450-535`, `:980-1060`), but CI execution was not available. |
