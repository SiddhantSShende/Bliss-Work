# Cursor-primary telemetry — Phase 8 implementation report

**Date:** 2026-11-05

**Scope:** Objective 6 database scalability and retention optimization, plus configuration, regression validation, and documentation. No production service was changed, migrated, or deployed.

## Outcome

The retention policy now distinguishes cursor-primary intervals from legacy/server-derived interval inputs. Reconciled derived inputs expire sooner, unreconciled rows are protected until a bounded safety valve, and late rollups stop before their source inputs may have expired. The existing PostgreSQL schema and table layout remain unchanged.

The implementation and available validation are complete, but Phase 8 does not establish production-scale storage savings or prune/query performance. Some regression files still fail for already-known baseline or unavailable-service reasons, and Windows/macOS/other platform validation remains outstanding from Phase 7. **Phase 8 verdict: CONDITIONAL GO for the implementation and documentation deliverable; this is not a production-readiness or deployment approval.**

## 1. Objective 6 implementation

- `INTERVAL_RETENTION_DAYS` remains the cursor-primary interval retention setting, default **90 days**.
- `DERIVED_INTERVAL_RETENTION_DAYS` controls `legacy_os`, `legacy_renderer`, and `server_derived` rows, default **30 days**. The effective value is capped at the cursor window.
- A row older than its source-specific window is deleted only if its `(org_id, user_id, day)` has a reconciled `activity_daily` record. An unreconciled row is retained until twice its effective source-specific retention, then removed by the safety valve.
- Daily rollups are not deleted by this policy.
- Partitioning was not added. The existing `activity_intervals` table remains unpartitioned.

## 2. Partitioning evaluation and deferral

An external synthetic comparison harness exists at `/home/ubuntu/scratch-p7/scale/`; it describes flat-table and partitioned-table workloads. No persisted Phase 8 result output was available. The comparison was not rerun, as instructed, and this report therefore makes no claim that partitioning won or lost a benchmark.

Partitioning was deliberately deferred: the available workload and storage evidence is synthetic, and there is no durable Phase 8 result set or production-shaped growth, vacuum, or retention measurement to justify a schema migration and its added operational complexity. Retention is improved without changing table layout. Revisit partitioning if measured production growth or prune/vacuum cost warrants it.

## 3. Measured row volumes

The evidence below predates the Phase 8 retention change and is synthetic; it is context for the policy, not production traffic:

| Workload | Measured volume | Evidence and limitation |
|---|---:|---|
| Seeded eight-hour device-day | 960–1,920 derived rows vs. 57–105 cursor-primary rows | Synthetic test workload; indicates derived rows can dominate interval storage. |
| Phase 7 1,000-user, 90-second load | 17,822 interval rows added | Scratch Postgres/Redis and one telemetry worker on a shared host; not a production growth rate. |
| Phase 8 partition/scale comparison | No result available | Harness source exists, but no output was persisted. Not rerun. |

No live production row count or growth rate was collected.

## 4. Index-to-table storage ratio

The prior Phase 7 synthetic 1,000-user load measured **7,094,272 bytes** of interval table growth and **3,211,264 bytes** of index growth, an index-to-table ratio of approximately **45.3%**. The same report estimated roughly 400 bytes of table and 180 bytes of index storage per row for that deliberately dense test shape. These are Phase 7 scratch measurements, not Phase 8 or production measurements. No Phase 8 storage-ratio output is available.

## 5. Query and retention performance

There are no persisted Phase 8 query or prune-duration measurements, and no Phase 8 performance benchmark was rerun.

For comparison only, the Phase 7 synthetic 1,000-user run measured:

- `POST /intervals`: p50/p95/p99 of **230/701/1,150 ms**.
- Daily rollup of 480 intervals per user: **24.2 seconds** at 1,000 users.
- Org-wide analytics summary: **1.58 seconds** for 30 days and **4.3 seconds** for 90 days.

These are not retention-job timings and must not be interpreted as production SLO evidence. The shorter derived-retention window should reduce retained derived rows and associated index/vacuum pressure, but the savings and the cost of the `DELETE` operations have not been measured.

## 6. Retention policy and safety valve

| Interval class | Default normal retention | Unreconciled safety valve |
|---|---:|---:|
| `cursor_primary` | 90 days | 180 days |
| `legacy_os`, `legacy_renderer`, `server_derived` | 30 days | 60 days |

The environment settings must be positive integers, and derived retention must not exceed cursor retention. There is no configured upper bound. Reconciled daily summaries remain available after their interval inputs are deleted. The safety valve prevents a broken or indefinitely delayed reconciler from retaining personal interval data forever.

## 7. Late-delivery protection

`rollup_late()` does not re-reconcile days whose source interval inputs may have been pruned. Its eligibility cutoff is `min(DERIVED_INTERVAL_RETENTION_DAYS, INTERVAL_RETENTION_DAYS) - 1`; with the defaults this is **29 days**. This prevents a late-arriving interval from causing a recomputation using incomplete input and overwriting a previously complete daily result with a smaller one.

## 8. Mutation validation

The unreconciled-day test exercises `prune.run()` against an isolated scratch database using a non-superuser test role with forced RLS. It checks that both fixture rows are visible before pruning, verifies that an unreconciled row inside the normal retention window remains, and verifies that a row beyond twice the retention window is deleted. This ensures RLS cannot make the mutation appear to pass merely by hiding both rows.

The mutation removed the reconciled-day `EXISTS` guard from derived-row pruning. The test then failed at the expected retained-row assertion because the unreconciled row was deleted (expected mutant result, exit 1). After restoring the guard, the source SHA-256 matched the original value (`398340b353d1e0e6d70b8d4564cd274ba612483d0541e7d1c0ca148b6ce67372`) and the focused test passed (exit 0). No mutation remains in the working tree.

## 9. Regression results

Test files were run sequentially, one test file per process. Results recorded in the Phase 8 work summary:

| Area | Result | Exit/result classification |
|---|---:|---|
| `tests/integration/test_cursor_primary_intervals.py` | 24 passed | Pass (exit 0) on a clean isolated database. |
| `tests/test_config_env_names.py` | 9 passed | Pass (exit 0). |
| Shared/app/desktop activity tests | 13 files, 226 passed | Pass. |
| Telemetry unit tests | 17 files passed; 1 file failed; 2 skipped | Failure is `test_authz_guard.py`: Redis at `localhost:55445` was unavailable. The two skipped files import app modules not present in the test environment. |
| Telemetry integration tests | 15 files passed; 4 failed; 2 skipped | The four failures are the existing token/route failures documented in the Phase 7 report (`test_api_roundtrip`, `test_activity_sessions_api`, `test_otlp_bridge`, and `test_sessionizer`). Two tests were skipped without cross-service test configuration. |
| `tests/integration/test_validation_e2e.py` | 14 passed | Pass after correcting the test-runner path. |

The four token/route failures were already classified as pre-existing in Phase 7; the Redis and missing-module/cross-service results are environment limitations. They are not reported as passing. The Phase 8 implementation introduced no known new regression. This is not a claim that every repository test passed.

A first run of the cursor-primary file against a database reused from other runs had one late-rollup assertion affected by the function's global row count and stale data. It was rerun on a clean isolated database; all 24 tests passed there. The contaminated-database result is not treated as a code failure or as a passing clean-database run.

Pure configuration-test command:

```text
cd /home/ubuntu/BlissWork/Bliss-Work/services/telemetry-svc
/home/ubuntu/BlissWork/.venv/bin/python -m pytest tests/test_config_env_names.py -q
```

Result: **9 passed, exit 0**.

Focused safety-valve pytest invocation after restoring the implementation (run with the isolated scratch database URL and shared-service `PYTHONPATH` configured; secret-bearing environment values are intentionally not recorded):

```text
cd services/telemetry-svc
python -m pytest tests/integration/test_cursor_primary_intervals.py -k derived_rows_of_an_unreconciled_day_are_kept_until_the_valve -q
```

Result: **1 passed, exit 0**. The full cursor-primary file result was **24 passed, exit 0**. The prior per-file regression runner's full shell command and every individual invocation were not retained in the resumed work record; the outcome table reports the recorded results without inventing those command strings.

## 10. Configuration and Compose

- `Settings` reads the unprefixed names `INTERVAL_RETENTION_DAYS` and `DERIVED_INTERVAL_RETENTION_DAYS`; defaults are 90 and 30.
- Validation rejects values below one and derived retention greater than cursor retention.
- `.env.example` and `.env.prod.example` provide both names and defaults. The live `.env.prod` was not changed.
- Development Compose inherits `.env` through the shared service defaults. Production Compose inherits `.env.prod` through its shared service defaults. `telemetry-svc` therefore receives the settings without a separate service-level mapping.
- `scripts/telemetry-prune.sh` runs `python -m app.jobs.prune` inside `telemetry-svc` using Compose exec. The scheduled job consequently uses the same service environment; no separate prune worker environment was required.
- Both Compose configurations were parsed with `docker compose ... config --quiet`; the development check used harmless placeholders for unrelated required interpolation variables. No services were started.

## 11. Database compatibility

No migration or schema change was introduced. The pruning logic uses existing `activity_intervals` and `activity_daily` columns and indexes and was exercised against the isolated PostgreSQL 17 scratch database. Production migrations were not run.

## 12. Resource impact

No runtime service, container, or production resource was added or changed. The configuration is read by the existing telemetry service and its existing scheduled prune invocation. The shorter retention should lower the long-term footprint of derived intervals, but reclaimed disk bytes and vacuum/WAL impact are unmeasured. Because the table remains unpartitioned, ordinary `DELETE` behavior and autovacuum continue to apply.

Before cleanup, the shared filesystem had **81 GB available (59% used)**. The `bw-p8-pg` scratch container's sole anonymous volume was approximately **1.071 GB**. After validation, stopping the explicitly identified scratch container left both it and that volume absent; the subsequent remove/inspect attempts confirmed they no longer existed. The volume contained the scratch databases used for testing, which were therefore removed with it; no production database was touched. The two Phase 8-only scale harness scripts and their now-empty directory were removed from `/home/ubuntu/scratch-p7/scale/`, while the shared `/home/ubuntu/scratch-p7/` parent and its other contents were preserved. After cleanup, the filesystem had **82 GB available (58% used)**. Other sessions' containers and volumes, including production resources, were left untouched and verified still present/running.

## 13. Known limitations and remaining risks

- Phase 8 benchmark result files are unavailable; no new query, prune, storage-growth, or partitioning comparison metrics can be asserted.
- Production traffic shape, storage growth, WAL, vacuum behavior, pooler behavior, and multi-replica performance were not tested.
- The interval table remains unpartitioned; large deployments may eventually need partitioning or a further retention adjustment based on measured data.
- The settings have a positive lower bound and a cross-setting upper relationship, but no absolute maximum day count.
- Existing regression failures and environment skips listed above remain unresolved; they were not suppressed or rewritten.
- Phase 7 limitations remain, including required Windows/macOS and Firefox/Safari validation and the open functional findings recorded in that report.

## 14. Production-readiness assessment

The Phase 8 code, environment templates, documentation, mutation check, and available regression validation are complete. The evidence supports the bounded retention policy, not a production capacity claim. This report does not authorize deployment or migration. The Phase 7 **NO-GO** for overall production readiness remains in effect until its outstanding requirements and the Phase 8 measurement gaps are addressed.
