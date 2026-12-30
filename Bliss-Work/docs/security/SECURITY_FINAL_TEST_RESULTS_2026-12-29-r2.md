# Security Final Test Results — 2026-12-29 (continuation, r2)

Everything below was executed in disposable containers on this host after the VM restart unless noted; **nothing was run against production**. Counts are what the tools printed.

## Python services (pytest 9.0.3 + pytest-asyncio 1.5.0, network-isolated sandbox with throwaway Postgres/Redis)
| Suite | Result |
|---|---|
| auth-svc | 2188 passed, 7 skipped, **1 failed** (NEW-05, pre-existing, identical on clean HEAD) |
| billing-svc | 176 passed |
| sticky-svc | 120 passed + 7 new fail-closed config tests passed |
| integrations-svc | 229 passed |
| telemetry-svc | 283 passed, 23 skipped (21 need Postgres; 2 permanently skipped: NEW-09) |
| email-worker | 295 passed |
| task-svc | 713 passed, 1 error (testcontainers needs a Docker socket; environmental) — also via `wheelhouse.sh test` on the regenerated lock |
| shared packages (venv per package) | client_ip 9, crypto 50, internal_auth 5, logging_setup 3, tracing 9, kafka_lazy_producer 15, outbox_dlq 19 (+19 skipped: DB), prune_events 6 — all pass; kafka_security / org_purge_tables / resilience: collection error in this harness before and after (NEW-11) |

## Rust (lean toolchain image, `--locked --offline`)
- Whole workspace: **1421 passed, 2 failed, 271 ignored** (the 2 failures are `migration_checksums`, NEW-06). New tests: bliss-redis 5 (the 5th, `standalone_url_guard_refuses_insecure_only_in_production`, added after final review B; run alone, 5/5 pass — the whole-workspace figure above predates it), auth-svc 2, billing-svc 1, all pass.
- Postgres-backed (`run-db-tests.sh`, throwaway PG): bliss-db `rls` 13 passed, `session_lock` 6 passed, `migrate_pg` 6 passed + 1 failed (same stale fixture, NEW-06). The other ~250 `#[ignore]`d service-level DB/Kafka tests were **not run** (their harnesses exist: `*/tests/run-postgres-tests.sh`).
- clippy `--workspace --all-targets`: 31 crates compiled, 9 style warnings (Phase F report).

## Web / mobile (node:22 container, `npm ci` from the lock)
- shared 335, ui 361, app 3254 passed + 1 failed on the earlier reduced tree (`noOfficeReaders`: the guard script found a REAL violation in the real tree, fixed; the vitest file itself was not re-run), graph-gw 12; typecheck all workspaces rc=0 (earlier run on the lock before the final edits).
- apps/mobile jest (with the Android sources present): 133 of 134 suites, 1979 passed, 3 failed — `featureControl/provider.test.tsx`, failing identically on the baseline lock before the Android edits.

## Container behaviour (all disposable)
- 13 service images rebuilt from the changed Dockerfiles and started with `--user 10001 --cap-drop ALL --read-only --tmpfs /tmp --no-new-privileges`: all reach their own config/health output (Phase C2).
- `no-new-privileges` on all 14 app-tier images + a real LibreOffice conversion; stateful tier (redis, postgres with prod TLS/init, nginx, caddy, kafka, coturn, livekit, clamav) started/restarted with minimal capabilities; nginx↔caddy on 8080 with the Makefile verify snippet; Caddy non-root migration and rollback on disposable volumes; web image (pull mode) as uid 101; observability tier healthchecks incl. a kafka-exporter healthy→unhealthy negative control.

## Not run (explicit)
Browser/E2E, load/performance, DAST and API fuzzing (no staging environment exists; the production VM must not be probed), Android/iOS builds and device tests, Postgres service-level Rust tests (≈250), `dev` compose stack end to end, Rust image builds, Go test suites for modules not touched since Phase 11 (no change → not re-run; the Go images built), kics/trivy re-scan of the *built images* (only the file-level re-scan, see the scan reconciliation).
