# Security Post-Review Correction Review (Phase A) — 2026-12-29

Reviewer: Agent 1 (technical verifier). Scope: independently check the corrections made after the earlier independent review. The Phase 13 reports were treated as claims, not evidence. Everything below comes from `git diff`/`git show HEAD:`, source, lockfiles, the ledger CSV, and commands run in disposable containers. No deploy, commit, push, stash, reset or checkout was done. No `task-board-prod-*` container was touched. No `.env.prod` value was printed. Temporary images and containers were removed. Raw outputs are in the scratch dir `/tmp/claude-1000/s/163009519635/scratchpad/phaseA/`.

Repo state: branch `Prod-Sid`, HEAD `f47bfff4`, 64 uncommitted entries (unchanged by this review).

Verdict key: CONFIRMED / INCORRECT / UNVERIFIABLE (a single item can have more than one).

---

## Item 1 — telemetry `rollup_timezone` (prune.py / rollup.py / config.py / tests)

| Field | Finding |
|---|---|
| Files | `services/telemetry-svc/app/config.py` (+9, `_validate_rollup_timezone`, `re.fullmatch(r"[A-Za-z0-9_+\-/]{1,64}")`, lines ~190-197); `tests/test_rollup_timezone_validation.py` (new, untracked); `app/jobs/prune.py:124-144` and `app/jobs/rollup.py:33-43,120-122` are **unchanged vs HEAD** (`git diff --quiet HEAD -- app/jobs`). |
| Previous state | HEAD: `rollup_timezone: str = "UTC"` with no validation. `prune.py` interpolates `tz` into an f-string as `AT TIME ZONE '{tz}'` (quoted literal, **not** a bind parameter). `rollup.py` interpolates `_TZ = settings.rollup_timezone` the same way. The earlier ledger basis "bound parameter" for `prune.py:127` was wrong; the correction is right. |
| Current state | The charset check runs at `Settings()` construction, which fails startup for any value outside the allow-list. `\n` is rejected because `fullmatch` is used. Quotes, `;`, `)`, space, empty and >64 chars are rejected. Other uses of the setting are safe: `prune.py:272,289` and `reconcile_store.py:385` bind `:tz`; `ZoneInfo(...)` is used elsewhere. |
| Reasoning | `AT TIME ZONE '<x>'` cannot take a bind parameter in this form. Restricting the value to `[A-Za-z0-9_+-/]` removes quote and statement breakout. The source is operator env (`ROLLUP_TIMEZONE`), so the severity was low; validating at load is the correct fix. Not checked: whether the zone exists. A non-existent zone still passes the validator and fails later in SQL (robustness only). |
| Evidence I produced | (a) `tools/dev/python-svc-sandbox.sh telemetry-svc tests/test_rollup_timezone_validation.py -v -rs` -> **13 passed, 0 skipped** (pydantic present: pydantic 2.10.4, site cache `telemetry-svc-cp313` built 05:59 from the new pins, `pyjwt 2.15.0`, `otel-sdk 1.46.0`). (b) **Mutation check:** the same test file run against `git archive HEAD` of telemetry-svc (no validator) -> all 8 malformed/injection cases FAIL ("DID NOT RAISE"), the 5 valid cases pass. So the tests do detect the missing fix. (c) Full telemetry suite in the sandbox: **283 passed, 23 skipped, 0 failed** (counted from the dot output because `pytest.ini` suppresses the summary line). 21 skips need a live Postgres (`TELEMETRY_DATABASE_URL`, not provided by the sandbox). 2 skips are `test_otlp_logs.py` and `test_sessionizer_filtering.py`; see side finding. |
| Verdict | **CONFIRMED** (fix present, tested, mutation-sensitive). Ledger rows `prune.py:127`, `rollup.py:36`, `rollup.py:116` = FIXED_TESTED are supported. |
| Remaining uncertainty | The 21 DB-backed telemetry integration tests (including `test_prune_safety.py`, `test_rec_by_slot_rollup.py`) were not run, so the SQL text that now contains the validated tz was not executed against Postgres by me. The "37 tests in the targeted run" figure in the test report cannot be reproduced (I got 13 for the file, 283 for the suite). |
| Side finding (pre-existing) | `app.otlp_logs` and `app.sessionizer` do not exist in the tree (`ModuleNotFoundError`), so `tests/test_otlp_logs.py` and `tests/test_sessionizer_filtering.py` are skipped forever by `importorskip`. The skip reason ("deps not installed locally") is misleading. This is a silent coverage hole, not caused by this programme. |

## Item 2 — Dockerfile claims

Exact `git diff` content:

| File | Change vs HEAD |
|---|---|
| `apps/web/Dockerfile` | `COPY --chown=nginx:nginx`; `chown` of `version.json`; pre-create `/var/cache/nginx/{client,proxy,fastcgi,uwsgi,scgi}_temp`; `touch /var/run/nginx.pid`; `chown -R nginx:nginx` on those; `USER nginx`. |
| `infra/postgres/Dockerfile` | `+ USER postgres` (end of file). |
| `rust-services/docker/toolchain.Dockerfile` | `+ USER 1000:1000` (end of file). |

Ledger rows (CSV), matched by path:

| Path | Rows with a fixed status | Status in CSV |
|---|---|---|
| `apps/web/Dockerfile` | `trivy DS-0002`, `kics fd54f200` (line 136), `checkov CKV_DOCKER_3` | FIXED_TESTED x3 |
| `infra/postgres/Dockerfile` | `trivy DS-0002`, `kics fd54f200` (line 22), `checkov CKV_DOCKER_3` | FIXED_NOT_TESTED x3 |
| `rust-services/docker/toolchain.Dockerfile` | `trivy DS-0002`, `checkov CKV_DOCKER_3` (no kics row) | FIXED_NOT_TESTED x2 |

That is 5 FIXED_NOT_TESTED rows in total, which matches the CSV total (5) and Table B (high 3 + unknown 2). **Matches the stated intent.**

Technical evidence I produced:

* **apps/web (mechanism reproduced; full npm build not re-run).** I built a minimal image from the same pinned `nginx:1.27-alpine@sha256:65645c7b…` base with the exact `--chown`, `mkdir`/`touch`/`chown` and `USER nginx` lines. I ran it with the real `infra/nginx/default.conf` bind-mounted. Results: uid 101; `GET :8080/` and `/version.json` returned content; `127.0.0.1:80` -> connection refused. This independently confirms the Phase 11 mechanism and that the old port-80 probe would fail. It does **not** re-run the SPA build.
* **postgres (new evidence).** `docker build infra/postgres` succeeded and `Config.User=postgres`. A run with an anonymous named volume gave uid 70, `accepting connections`, and the log line `ready to accept connections`. A volume pre-initialised by the stock root-started entrypoint, then run under the new image, also reached `ready to accept connections`. **Failure mode found:** a bind-mounted PGDATA not owned by uid 70 fails with `initdb: could not change permissions of directory … Operation not permitted`. Prod uses the named volume `pgdata` (`docker-compose.prod.yml:664`), and **the prod compose does not reference this Dockerfile at all** (it uses the stock `postgres:17-alpine@sha256:dc17…`; the Dockerfile header says "NOT YET REFERENCED"). So there is no live effect today.
* **toolchain (not built; inference only).** `bliss-rust-toolchain:1.100.0` is absent locally (only `-lean` exists), and building it (cargo install) was out of scope. In the lean image run as `--user 1000:1000`, `/cargo` does not exist and `/work` is not writable. `toolchain.Dockerfile` sets `CARGO_HOME=/cargo` and `WORKDIR /work` without chown or mkdir, so a bare `docker run <image> cargo …` as the new default user needs bind mounts to work. That is a usability regression for ad-hoc runs, not a security issue. `tools/dev/cargo.sh` mounts `-v $root:/work -v $cache:/cargo --user $(id -u)`, so the documented path is unaffected.
* **Prior-session claim.** The Phase 10 documents (`<git-root>/docs/security/AXEBOM_PHASE_10_*_2026-12-28.md`, which were untracked; merged on 2026-12-30 into [AXEBOM_SCAN_REMEDIATION.md](AXEBOM_SCAN_REMEDIATION.md) and [CADDY_MIGRATION_PACKAGE.md](CADDY_MIGRATION_PACKAGE.md)) say postgres was built and run three times and toolchain was run. No artifacts were retained, and the Phase 13 reports' "not built or run in this session" is accurate. **The Dockerfile comment in `infra/postgres/Dockerfile` cites `docs/security/AXEBOM_PHASE_10_IMPLEMENTATION_REPORT_2026-12-28.md`, which is not in `Bliss-Work/docs/security/`** (it is one level up at the git root). That is a dangling reference.

| Verdict | Detail |
|---|---|
| apps/web FIXED_TESTED | **CONFIRMED** for the start-up mechanism (reproduced). |
| postgres FIXED_NOT_TESTED | **CONFIRMED** as a conservative status. I can now support FIXED_TESTED for the three rows (build, start, `uid=70`, accept connections, named volume), with the explicit caveat about non-uid-70 bind mounts. Not changed: the ledger is the coordinator's file. |
| toolchain FIXED_NOT_TESTED | **CONFIRMED** (UNVERIFIABLE for the exact image). |
| Statement "B15 … not built or run" | CONFIRMED for this session; superseded for postgres by the above. |

## Item 3 — ws-gateway `store.go` TLS guard

| Field | Finding |
|---|---|
| Diff | `services/ws-gateway/internal/store/store.go` +16: inside the rediss branch, `if REDIS_TLS_SKIP_VERIFY == "1" { if isProductionEnv() { return error } InsecureSkipVerify = true }`; `isProductionEnv()` lowercases and trims `TB_ENV` and returns true for `production` or `prod`. The new `tls_production_test.go` is untracked. Fail-closed with an error on `New()`. |
| Tests I ran | `golang:1.26-alpine` (go1.26.12), repo mounted read-only, default `-mod=readonly`: `go test -count=1 -v ./internal/store/...` -> `ok`; `go vet` rc=0. The new tests: 3 top-level (`Refuses…InProduction`, `Allows…OutsideProduction`, `ProductionWithoutSkipVerifyStillWorks`) and 8 subtests (`production`, `prod`, `PRODUCTION`, ` Prod `; `""`, `development`, `staging`, `test`), all PASS. Package totals: 13 PASS lines (includes 2 unrelated tests), 9 SKIP (need a live Redis), 0 FAIL. The "13 subtests" wording in the ledger row is therefore inaccurate (it is 11 new test results, 13 PASS lines package-wide). |
| Ledger row | `sast2:ff87ab8f` (`store.go:80`, opengrep tls-insecure-skip-verify) = BLOCKED_EXTERNAL with the basis "NO compose file sets TB_ENV for ws-gateway, so the guard is inert in prod". |
| **TB_ENV in compose — claim is INCORRECT** | `docker-compose.prod.yml` has no `TB_ENV:` line, true. But `ws-gateway` is defined with `<<: *svc-defaults` (line ~1397). `x-svc-defaults` supplies `env_file: - path: .env.prod` (lines 166-173). `.env.prod` contains `TB_ENV=production` (line 181; the key is present, 1 occurrence; `.env.prod.example:732` has it too). The compose comment at ~1414 states that the ws-gateway env_file is inherited from `x-svc-defaults` (`.env.prod` carries `WS_GATEWAY_INTERNAL_TOKEN`). So the production container does receive `TB_ENV=production` and the guard is **active**, not inert. Neither compose file nor `.env.prod` sets `REDIS_TLS_SKIP_VERIFY` (0 occurrences), so the unsafe flag is not set. The Rust gateway's own `TB_ENV` production refusal (`ws-gateway.rs:1377`) also relies on the same variable. The dev compose has `TB_ENV: staging` only for billing-svc. |
| Verdict | Code + tests: **CONFIRMED**. "Guard inert / needs TB_ENV passed (B14)": **INCORRECT**. The fix is to restate B14 as a verification step. |
| Remaining uncertainty | My TB_ENV conclusion is static (compose YAML + `.env.prod` key presence). `docker compose config` could not be rendered here (required variables unset), and I did not inspect any live container. The Go gateway test was not run against a real rediss server. Whether the running prod ws-gateway image is Go or Rust was not established. |

## Item 4 — `rust-services/Cargo.lock`

Method: `git show HEAD:` vs working copy, parsed with `tomllib` (416 packages in both); `cargo metadata --locked` and `cargo tree` in `bliss-rust-toolchain-lean:1.100.0` (cargo 1.100.0) with a *copy* of the cargo cache; OSV-Scanner (`ghcr.io/google/osv-scanner`) on HEAD and current lock.

| Change | Detail |
|---|---|
| Version swaps (3) | `email-encoding` 0.4.3 -> 0.4.4, `lettre` 0.11.24 -> 0.11.26, `serde_json` 1.0.154 -> 1.0.157. Checksums changed accordingly. |
| Edge changes (2) | `os_pipe 1.2.3`: `windows-sys 0.61.2` -> `0.48.0`; `tempfile 3.27.0`: `getrandom 0.4.3` -> `0.3.4`. |
| Added/removed packages | None beyond the 3 swaps (`removed`/`added` sets are exactly those 3). |

* **Why cargo chose them:** the manifests allow both. `os_pipe-1.2.3` declares `[target.cfg(windows)] windows-sys ">=0.28, <=0.61"` and `tempfile-3.27.0` declares `getrandom ">=0.3.0, <0.5"`. When `cargo update -p … --precise` re-resolved the unlocked graph, it picked a different already-present compatible semver-incompatible instance for those two edges. The resolver freedom is real, but *why* it flipped cannot be proven from here (UNVERIFIABLE; the report says "unexplained", which is honest).
* **Effect:** `os_pipe -> windows-sys 0.48.0` is `cfg(windows)` only, so it is not in the Linux build graph. `tempfile` is a dev-dependency only (`cargo tree -i tempfile@3.27.0 -e normal` prints nothing). `getrandom 0.3.4` was already used by 8 other crates.
* `cargo metadata --locked --offline` rc=0 (lock consistent with manifests).
* **Advisories:** OSV on the current lock: chrono 0.4.45 (RUSTSEC-2026-0543), libsqlite3-sys 0.30.1 (RUSTSEC-2026-0459), rsa 0.9.10 (GHSA-c38w-74pg-36hr, RUSTSEC-2023-0071), ttf-parser 0.25.1 (RUSTSEC-2026-0192). None of the 5 changed packages has an advisory. HEAD lock for comparison: lettre 0.11.24 (5 advisories) and serde_json 1.0.154 (3), which are cleared. `cargo tree -i rsa` / `-i libsqlite3-sys` print "nothing to print" (not in the compiled graph), confirming the reachability claim.
* **Verdict: CONFIRMED.** Exactly 3 version swaps + 2 edge changes. The dependency report's disclosure is accurate. Not re-run: the "1414 pass / 2 fail / 271 ignored" Rust workspace test result (UNVERIFIABLE by me; too heavy for this host's memory policy).

## Item 5 — Dependency report numbers vs manifests

| Claim | Actual (diff vs HEAD) | Verdict |
|---|---|---|
| grpc v1.83.2 | `google.golang.org/grpc` v1.83.2 in messaging-svc, notification-svc, ws-gateway (from v1.82.1) | CONFIRMED (dependency report). **Master ledger Table D still says "v1.83.1"** -> INCORRECT there. |
| pyjwt 2.13.0 -> 2.15.0 | HEAD pins `pyjwt[crypto]==2.13.0` in auth, billing, integrations, sticky, task, telemetry; now 2.15.0 in all six (6 services, as the ledger says). No other file pins pyjwt. | CONFIRMED |
| python-multipart 0.0.20 -> 0.0.37, pillow 12.3.0 -> 13.0.0 | auth-svc only | CONFIRMED |
| OTel sdk/exporter 1.44.0 -> 1.46.0, instrumentation 0.65b0 -> 0.67b0 "(auth, billing, email-worker, integrations, sticky, task, telemetry, shared/tracing)" | auth, email-worker (httpx+asyncpg only), integrations, sticky, task, telemetry, shared/tracing (api 1.46.0 in pyproject, sdk 1.46.0 in requirements-dev). **billing-svc has no OTel change** (only pyjwt). No remaining `1.44.0`/`0.65b0` pins anywhere. | **INCORRECT** (billing listed) |
| Go: klauspost v1.20.2, go-smtp v0.25.1, chi v5.5.0, OTel v1.47.0, otelhttp 0.70.0, x/sys v0.50.0, x/net v0.64.0, x/text v0.44.0, protobuf, httpsnoop, x/crypto, x/sync | All match go.mod diffs. Additional unreported moves: `logr 1.4.4`, `grpc-gateway/v2 2.30.0`, genproto, `otlp proto 1.11.0`, new `otel/log v1.47.0`, new indirect `kr/text v0.2.0`. | CONFIRMED (incomplete list, harmless) |
| x/crypto "v0.59.0 (Phase 10)" (ledger Table D) | v0.59.0 in region-bridge and shared/jwtauth, **v0.60.0 in messaging-svc, notification-svc, ws-gateway** | INCORRECT (imprecise) |
| x/sys "v0.50.0 everywhere" (Table D) | v0.50.0 in 6 modules, but `services/shared/authzver` is unchanged at v0.45.0 | INCORRECT ("everywhere") |
| Go base image digest `4d2cf55d…` = Go 1.26.12 | 5 Dockerfiles changed from `3ad57304…` to `4d2cf55d…`; `golang:1.26-alpine` reports go1.26.12; no Dockerfile left on the old digest | CONFIRMED |
| Not mentioned anywhere | All 8 modified `go.mod` change `go 1.26` -> `go 1.26.0` (toolchain tidy side effect) | UNREPORTED, harmless |
| `go mod verify` / `go mod tidy -diff` clean | Re-run by me on messaging-svc, notification-svc, region-bridge, sticky-relay, ws-gateway, shared/{kafkaauth,jwtauth,workermetrics}: "all modules verified"; tidy -diff produced no diff in the 3 modules I inspected in detail (the rest only printed `go: downloading`). | CONFIRMED |
| npm overrides: vite 6.4.6, parse5 8.1.1, semver 5.7.3/6.3.2/7.8.6, node-forge ^1.5.0 -> 1.6.0 | `package.json` diff and lock diff match: vite 6.4.5->6.4.6, parse5 8.1.0->8.1.1, node-forge 1.4.4->1.6.0, tiny-async-pool's semver 5.7.2->5.7.3, root `node_modules/semver` 6.3.1->7.8.6 with nested 6.3.2 copies. | CONFIRMED |
| "Lockfile delta contains only intended changes" | Also adds `deepmerge 4.3.1` nested under two `@react-native-community/cli*` packages (hoisting side effect), and removes ~25 nested semver 7.x copies (hoisted). `package.json` `description` was rewritten with `\u2014` escape (tool artifact, JSON-equivalent). | **INCORRECT** as stated (small unreported side effects) |
| OSV rows labelled `pyjwt@2.14.0` (4 rows) and report text "pyjwt moved from 2.13.0, not 2.14.0" | HEAD and the working tree have never pinned 2.14.0; HEAD is 2.13.0. The ledger category keeps the `@2.14.0` label from an intermediate scan. | UNVERIFIABLE (label unexplained) |

## Item 6 — nginx internal port assumptions

`Makefile:1148` is the only change in `Makefile` (one line, `git diff`): `wget -q -O /dev/null "http://127.0.0.1:8080$$p"`. It sits inside `deploy_verify_nginx_bundle` (1138-1150), run via `compose exec -T nginx sh -c '…'`. The probe passes in my reproduction; the old port-80 probe is refused. `infra/nginx/default.conf` is `listen 8080;` and the four Caddyfiles have 16 `nginx:80` -> `nginx:8080` replacements (10 + 5 + 1), nothing else changed there.

Search covered Makefile, Makefile.release, Jenkinsfile, scripts/, tools/, infra/, loadtest/, docker-compose*.yml (incl. rust.d), INFRASTRUCTURE.md, README, apps/web, and docs. Remaining port-80 assumptions:

| Hit | Type | Risk |
|---|---|---|
| `docs/TECHNICAL_AUDIT_AND_REMEDIATION.md:669` ("Caddy `http://:8088` -> `nginx:80`") | documentation | stale text only |
| `docs/performance/OPTIMISATION_2026-12.md:87` ("-> nginx:80") | documentation | stale text only |
| `docs/billing/DONATION/phase3/proposed/caddy-internal-csp-localhost.patch:9` (`reverse_proxy nginx:80` context line) | **a proposed patch** against the old Caddyfile | would fail to apply, or reintroduce `:80` if rebased blindly |
| `docs/production-readiness-audit/12_SERVICE_INVENTORY_AND_ARCHITECTURE.md:138` ("/downloads -> nginx") | doc, no port | none |
| `docs/security/AXEBOM_PHASE_10_REMEDIATION_LEDGER_*` (since merged into AXEBOM_SCAN_REMEDIATION.md), `…_IMPLEMENTATION_REPORT_*`, `…_PHASE_7B_*` (git-root docs) | historical text describing the change | none |

No executable file (Makefile targets, scripts, CI, compose healthchecks, observability configs, tests) still assumes nginx on port 80. The nginx compose healthcheck is file-based (`test -f /usr/share/nginx/html/index.html`, `docker-compose.prod.yml:43`), and `apps/web/Dockerfile` has no HEALTHCHECK or EXPOSE. Ordering hazard B16 stands: the running nginx bind-mounts `default.conf`, so any restart moves it to 8080 while the running Caddy still targets `:80`. No other port-80 consumer exists (the shared nginx-proxy reaches Caddy on `:8088`, not nginx). **Verdict: CONFIRMED** (the Makefile fix is correct and complete for executable code). Not run: `make prod-deploy` or the verify function against a live nginx.

## Item 7 — Ledger counts vs report numbers

Recomputed from `ledger/SECURITY_MASTER_LEDGER_2026-12-29.csv`: 20,235 rows; OPEN 19,625; FALSE_POSITIVE_VERIFIED 325; FIXED_TESTED 200; BLOCKED_EXTERNAL 68; NOT_REPRODUCIBLE 12; FIXED_NOT_TESTED 5. The sum is 20,235, and OPEN is 96.99% ("97%"). By kind: SAST 20,000 / SCA 183 / SCA-OSV 52. Matches: Table A, Table B (severity x status), Table C (all top-20 OPEN buckets), `*.summary.json` (`by_status`/`total` identical to recount), final reassessment, residual blockers, phase report, and the memory note `security-remediation-phase11-2026-12-29.md`. Cross-checks that also hold: 26 SAST FIXED_TESTED = 3 telemetry + 3 apps/web + 20 compose rows; 172 production secret FPs = 163 detect-secrets + 7 gitleaks + 2 trufflehog; 102 B608 FPs in `services/`; 17 B608 OPEN in `tools/` (20 total incl. tests); NEW-02 "13 cases" = 5 + 8.

Mismatches found:

| # | Where | Claim | Actual | Fix |
|---|---|---|---|---|
| 1 | Master ledger, "How records were dispositioned" | "SCA (AxeBOM 183 advisories, **43 groups**)" | Table D has 33 rows; the CSV has 32 distinct components (33 component+status pairs) | change 43 to 33 (or 32) |
| 2 | Master ledger Table D | `google.golang.org/grpc` "v1.83.1" | v1.83.2 | edit |
| 3 | Master ledger Table D | x/crypto "v0.59.0 (Phase 10)"; x/sys "v0.50.0 everywhere" | x/crypto v0.59.0 or v0.60.0 per module; authzver x/sys still v0.45.0 | edit |
| 4 | Dependency report remaining-8 table | libsqlite3-sys, rsa "NOT_REPRODUCIBLE / reachability" | CSV: FALSE_POSITIVE_VERIFIED (rsa 1+2 rows, libsqlite3-sys 1); all 12 NOT_REPRODUCIBLE rows are `exceljs` | align the wording |
| 5 | Master ledger ws-gateway row / table | "13 subtests pass, Phase 10" | 8 subtests + 3 parents = 11 new results (13 PASS lines package-wide) | edit; see Item 3 |
| 6 | CSV | "one row per finding" | `id` is not unique: 20,194 unique ids over 20,235 rows (29 SCA/SCA-OSV ids appear on several rows, e.g. one advisory across packages) | do not use `id` as a key; state it |
| 7 | CSV `evidence` column | `SECURITY_REMEDIATION_EVIDENCE.md#sql`, `SECURITY_DEPENDENCY_RECONCILIATION.md` | real files carry the `_2026-12-29` suffix | regenerate the evidence column with dated names |
| 8 | CSV, 2 rows | kafka-exporter `cap_drop ALL + no-new-privileges … started and ran in a disposable project`, FIXED_TESTED | the infra report says kafka-exporter **exited** (no Kafka); so it was never shown healthy | downgrade the 2 kafka-exporter rows to FIXED_NOT_TESTED |
| 9 | Ledger intro | "Regenerated by a script … no row is hand-edited" | the generator (`build_ledger.py`) lived in the scratchpad and is not in the repo (the memory note says it "may be gone") | commit it or drop the reproducibility claim |

Not reproducible by me: Rust 1414/2/271, per-service Python totals other than telemetry, npm suite totals, the 9/10 observability start (the compose diff itself is verified: only `cap_drop: [ALL]` + `security_opt: ["no-new-privileges:true"]` on 10 services and Grafana `Admin` -> `Viewer`).

## Item 8 — Other changes after the review / unreported

`git status`: 64 entries (47 modified, 17 untracked paths). Files whose mtime is after the earlier review window and which the Phase 13 reports describe: all dependency manifests, Dockerfiles, compose, Caddy/nginx, telemetry config + test, Makefile (06:25:53), ledger and reports.

Not described (or described only in passing) by any Phase 13 report:

| Item | Detail | Risk |
|---|---|---|
| `rust-services/ws-gateway/src/bin/ws-gateway.rs` | Moves the "refuse in production" check before the Redis TLS options are read (a 12-line reorder, mtime 2026-12-28 12:51, Phase 10). The reports mention only the Go guard. | Behaviour-preserving as read; not compiled by me. |
| `package.json` | `description` re-encoded with `\u2014`; JSON-equivalent. | cosmetic |
| `go.mod` x8 | `go 1.26` -> `go 1.26.0` | harmless |
| Untracked `<git-root>/axebom-…json` (170 MB) and `axebom-….pdf` (13 MB) | **not git-ignored** (`git check-ignore` returns nothing). The JSON is the raw scanner output, which includes secret-scanner finding payloads. | A careless `git add -A` on `Prod-Sid` (auto-deploys) would commit it. Add to `.gitignore` or move. |
| Untracked `<git-root>/docs/security/AXEBOM_PHASE_*_2026-12-28.md` (16 files; moved and merged on 2026-12-30 into `Bliss-Work/docs/security/AXEBOM_SCAN_REMEDIATION.md` and `CADDY_MIGRATION_PACKAGE.md`, outer directory removed) | Phase 5B-10 reports sit outside `Bliss-Work/docs/security/`; Dockerfile comments cite `docs/security/AXEBOM_PHASE_10_*` relative to `Bliss-Work/`, so the references dangle. | cosmetic / provenance |
| Docker side effects of this review | None left: one pre-existing container `test-pg` and the `bliss-itest-*` objects were not mine and were not touched. | — |

This review did not find any change that weakens TLS, auth or tenant checks. No secret value appears in the diffs I read.

---

## Incorrect claims found (exact fix needed)

1. **B14 and the ws-gateway ledger row `sast2:ff87ab8f` (also the sign-off "TB_ENV passed to ws-gateway", the phase report phase 8 row, the blockers table B14, and the `store.go` comment "No compose file in this repo sets TB_ENV for ws-gateway today").** False. `ws-gateway` inherits `env_file: .env.prod` from `x-svc-defaults`, and `.env.prod` has `TB_ENV=production`. Fix: re-word B14 as "confirm in staging (`docker compose config`/exec env) that TB_ENV=production reaches ws-gateway"; change the row to FIXED_TESTED (unit-tested guard) once confirmed, or to FIXED_NOT_TESTED until then; correct the `store.go` comment.
2. **Master ledger Table D: grpc "v1.83.1"** -> `v1.83.2`.
3. **Master ledger Table D: x/crypto "v0.59.0"** -> "v0.59.0 (region-bridge, jwtauth) / v0.60.0 (messaging, notification, ws-gateway)"; **x/sys "everywhere"** -> exclude `shared/authzver` (v0.45.0).
4. **Master ledger: "43 groups"** -> 33 rows (32 components).
5. **Dependency report: OTel bump list includes billing** -> remove billing (billing-svc only gained pyjwt 2.15.0). Also disclose: `go 1.26` -> `go 1.26.0` in 8 go.mod; new nested `deepmerge 4.3.1` in package-lock; the package.json description re-encoding; additional unlisted Go bumps.
6. **Dependency report "libsqlite3-sys, rsa … NOT_REPRODUCIBLE"** -> FALSE_POSITIVE_VERIFIED, to match the CSV.
7. **CSV `pyjwt@2.14.0` category (4 OSV rows)** -> explain the intermediate version or relabel to the version actually pinned at HEAD (2.13.0).
8. **Ledger ws-gateway basis "13 subtests pass"** -> "3 tests / 8 subtests (11 results), 9 package tests skipped without a live Redis".
9. **2 kafka-exporter rows FIXED_TESTED** -> FIXED_NOT_TESTED (the container exited in the disposable project, so it was never demonstrated healthy under `cap_drop ALL`).
10. **Dockerfile statements** — "not built or run" should name the scope ("not in this session"). Postgres rows may be upgraded to FIXED_TESTED based on the evidence in Item 2, limited to named volumes; the bind-mount failure mode and the fact that prod compose does not use this image must be recorded. Infra/blockers B15 should drop "existing root-owned data volumes … could break the postgres image" as a prod risk (this image is unused in prod compose).
11. **CSV `evidence` column and the master ledger header** reference undated filenames; use the dated names. Also commit or remove the claim about the ledger generator.
12. **Test report "37 tests in the targeted run"** -> 13 for `test_rollup_timezone_validation.py`; full suite 283 passed / 23 skipped (21 need Postgres; 2 permanently skipped because their target modules do not exist).
13. **Untracked raw scanner output at the git root (170 MB JSON, 13 MB PDF)** is not ignored; add it to `.gitignore` or relocate before any commit/push to `Prod-Sid`.
14. **Dockerfile comment references** (`infra/postgres/Dockerfile`, `apps/web/Dockerfile`) cite `docs/security/AXEBOM_PHASE_*` paths that exist only at the git root, not under `Bliss-Work/`.

## What I could not verify
* The live `ws-gateway` container environment (not inspected, by rule).
* `docker compose config` rendering (required variables unset here).
* Exact `toolchain.Dockerfile` image behaviour (not built).
* Rust workspace tests, the Python suites for services other than telemetry, the npm suites, and the 21 DB-backed telemetry tests.
* The full `apps/web` npm build (only the nginx non-root mechanism was reproduced).
* Why cargo flipped the two lock edges.
