# Phase E - test-code / docs SAST triage (Agent T) - 2026-12-29

Scope: ledger rows with kind=SAST, status OPEN, non-secret engines, category test/docs (i18n/asset has no such rows): **11,471 rows in 530 files**.
Dispositions: `docs/security/ledger/dispositions/agent_t_tests.jsonl` (11,471 lines; 0 rejected by `build_ledger.py`).
Result: **11,470 FALSE_POSITIVE_VERIFIED, 1 OPEN**. No ACCEPTED_RISK_APPROVED used. No repo file other than this report and the jsonl was written.

## Method
1. Computed the exact (engine, rule, category) table from the CSV (table below).
2. **Shipping proof per package** (sections `proof-*`): shows the file is not in any shipped artifact. Computed by script over all 32 Dockerfiles (`dockerproof.py`): for every Dockerfile the final stage's direct COPY/ADD sources were extracted and tested against all 530 row paths: **0 covered**. Final-stage `--from=build` sources are only `/out/<binary>`, `/opt/venv`, `apps/web/dist`, `/usr/bin/caddy`, graph-gw `/workspace/*` (no row there).
3. **Per-row predicate** (script `classify.py`, reads the actual working-tree line/statement of every row): a row is promoted only if the predicate passes; otherwise it stays OPEN. Predicates per rule are listed in "Rule predicates". Where the CSV line did not contain the construct (graudit line numbers) the +-1 window was checked; after widening patterns every graudit row matched at offset 0 (one row read by hand).
4. Whole-file scans of all 530 files for verify=False/InsecureSkipVerify/curl -k, shell=True/os.system, pickle/yaml.load/eval/exec/new Function, non-loopback http(s) URLs, and import-graph checks (below).
5. Hand review of every distinct hard-coded-credential line (186 B105/B106/B107), every subprocess/urlopen/0.0.0.0/mktemp row, all gosec rows, all shellcheck rows, all JS/TS rows.

## Proof table (shipping)
| id | applies to | evidence |
|---|---|---|
| <a id="proof-py-svc"></a>proof-py-svc | `services/{auth,task,telemetry,billing,email-worker,integrations,sticky}-svc/tests/**`, `services/doc-converter/tests/**` (10,467 rows) | Final-stage COPY only `app` + `migrations`: auth-svc/Dockerfile:66-67, task-svc:63-64, telemetry-svc:55-56, billing-svc:61-62, email-worker:49,52, integrations-svc:63-64, sticky-svc:66-67, doc-converter:32,35 (`app`, `profile-template`). Shared code arrives only via `COPY --from=build /opt/venv`. `find services/*/app -iname '*test*' -o -iname '*fixture*' -o -iname '*mock*' -o -name 'conftest*'` = empty; no `app/` or shared module imports `tests`/`conftest`/pytest/unittest (grep = empty). Per-service `.dockerignore` for auth-svc, task-svc, email-worker and integrations-svc also list `tests/` (the root `.dockerignore` does not; the COPY list is the proof). |
| <a id="proof-py-shared"></a>proof-py-shared | `services/shared/<pkg>/tests/**` (408 rows) | Every shared pyproject uses explicit `py-modules` (not find_packages) and requirements reference them non-editable (`../shared/<pkg>`, 0 `-e` lines). Computed: built all 15 wheels with `setuptools.build_meta.build_wheel` in a scratch copy; each wheel contains only its module file(s) (e.g. `crypto.py`, `resilience.py`+`resilient_limiter.py`), 0 files with `test` in the name. |
| <a id="proof-go-test"></a>proof-go-test | `*_test.go` in messaging-svc, notification-svc, ws-gateway (37 rows) | `go build ./cmd/...` (messaging-svc/Dockerfile:39-48, notification-svc:36-42, ws-gateway:43-48); final images copy only `/out` binaries (messaging 61-64, notification 55-56, ws-gateway 57-59); `_test.go` is never part of a non-test build. Computed transitive import closure of every `cmd/*` main package (`gograph.py`): 39/16/29/7 pkgs; the 4 non-`_test` packages that import `testing` (`messaging-svc/internal/extmail/{testtls,smtptest,exttest,imaptest}`) are in **no** closure and are imported only by `_test.go` files and each other. |
| <a id="proof-rust-test"></a>proof-rust-test | `rust-services/**/tests/**` (237 rows; py/sh/go oracle+parity+differential scripts and Rust IT dirs) | Dockerfiles: `cargo build --release --locked -p <svc>` (e.g. task-svc/Dockerfile:13) builds no test targets; final stage copies only `/out/<bin>` + migrations/profile-template. No non-test `.rs` has `#[path]`/`include_*!`/`mod` into `tests/` (grep empty). The `.py/.sh/main.go` files are not Cargo targets at all. Per-service `Dockerfile.dockerignore` also lists `**/tests`. |
| <a id="proof-js-mobile"></a>proof-js-mobile | `apps/mobile/**/__tests__` (18 rows) | Expo/Metro bundles the import graph from `./index` (package.json main); grep for non-test files importing `.test`/`__tests__` = empty; no `import.meta.glob`/`require.context` outside locale JSON. |
| <a id="proof-js-desktop"></a>proof-js-desktop | `apps/desktop/src/main/file-sink.test.ts` | electron-builder `files` = `out/**/*` (+package.json) only; `find apps/desktop/out -iname '*test*'` = empty. |
| <a id="proof-js-webpkg"></a>proof-js-webpkg | `packages/app/src/**/*.test.tsx?` (2 rows) | web image copies only `apps/web/dist` (apps/web/Dockerfile:138, built at :129 by Vite from the import graph; `import.meta.glob` only matches `./locales/*/*.json`); `find apps/web/dist -iname '*test*'`/`*spec*` = empty (774 files incl. desktop out). |
| <a id="proof-nocopy"></a>proof-nocopy | `scripts/tests`, `scripts/ci/*.test.mjs`, `tools/*/tests`, `infra/host/tests`, `loadtest/**`, `docs/**` (301 rows) | Not covered by any Dockerfile final-stage COPY (0/530 above). `loadtest/` and `docs/` are also in the root `.dockerignore`. Makefile/Jenkinsfile/compose/infra/scripts do not reference docs/billing/DONATION, docs/bug-audit, docs/optimisation, docs/migration/rust/evidence, docs/security/npm-remediation, docs/telemetry, loadtest/{provision,mint-tokens,step,ws-step,k6} (grep: only 2 comments). loadtest scripts default to `127.0.0.1` dev stack. |

## Counts per (engine, rule, category) and status
| engine | rule | category | FALSE_POSITIVE_VERIFIED | OPEN |
|---|---|---|---:|---:|
| bandit | bandit.B101 | test | 8191 | 0 |
| ruff-security | ruff-security.S101 | test | 1714 | 0 |
| graudit | graudit.python.sig46 | test | 567 | 0 |
| graudit | graudit.python.sig96 | test | 216 | 0 |
| bandit | bandit.B105 | test | 98 | 0 |
| bandit | bandit.B106 | test | 84 | 0 |
| graudit | graudit.python.sig106 | test | 43 | 0 |
| graudit | graudit.python.sig50 | test | 42 | 0 |
| bandit | bandit.B608 | test | 38 | 0 |
| graudit | graudit.js.sig44 | test | 27 | 0 |
| bandit | bandit.B603 | test | 25 | 0 |
| shellcheck | shellcheck.SC2016 | test | 24 | 0 |
| graudit | graudit.python.sig41 | test | 20 | 0 |
| gosec | gosec.G104 | test | 19 | 0 |
| graudit | graudit.python.sig68 | test | 19 | 0 |
| bandit | bandit.B404 | test | 16 | 0 |
| bandit | bandit.B311 | test | 16 | 0 |
| shellcheck | shellcheck.SC2086 | docs | 15 | 0 |
| shellcheck | shellcheck.SC2086 | test | 15 | 0 |
| shellcheck | shellcheck.SC2015 | test | 14 | 0 |
| shellcheck | shellcheck.SC2034 | test | 13 | 0 |
| graudit | graudit.typescript.sig22 | test | 12 | 0 |
| graudit | graudit.python.sig56 | test | 12 | 0 |
| shellcheck | shellcheck.SC2034 | docs | 11 | 0 |
| ruff-security | ruff-security.S603 | test | 11 | 0 |
| graudit | graudit.python.sig59 | test | 11 | 0 |
| bandit | bandit.B310 | test | 10 | 0 |
| graudit | graudit.js.sig44 | docs | 10 | 0 |
| graudit | graudit.python.sig39 | test | 10 | 0 |
| ruff-security | ruff-security.S310 | test | 9 | 0 |
| ruff-security | ruff-security.S607 | test | 8 | 0 |
| ruff-security | ruff-security.S311 | test | 8 | 0 |
| gosec | gosec.G101 | test | 7 | 0 |
| bandit | bandit.B108 | test | 7 | 0 |
| ruff-security | ruff-security.S608 | test | 7 | 0 |
| bandit | bandit.B110 | test | 6 | 0 |
| graudit | graudit.python.sig10 | test | 5 | 0 |
| shellcheck | shellcheck.SC2164 | test | 4 | 0 |
| bandit | bandit.B104 | test | 4 | 0 |
| gosec | gosec.G304 | test | 4 | 0 |
| bandit | bandit.B107 | test | 4 | 0 |
| ruff-security | ruff-security.S104 | test | 4 | 0 |
| graudit | graudit.js.sig59 | test | 4 | 0 |
| graudit | graudit.python.sig45 | test | 4 | 0 |
| opengrep | axebom.python.sql-string-building | test | 3 | 0 |
| bandit | bandit.B112 | test | 3 | 0 |
| graudit | graudit.python.sig39 | docs | 3 | 0 |
| graudit | graudit.python.sig96 | docs | 3 | 0 |
| graudit | graudit.js.sig62 | docs | 3 | 0 |
| graudit | graudit.python.sig62 | test | 3 | 0 |
| graudit | graudit.js.sig62 | test | 3 | 0 |
| shellcheck | shellcheck.SC2010 | docs | 2 | 0 |
| shellcheck | shellcheck.SC1090 | docs | 2 | 0 |
| shellcheck | shellcheck.SC2054 | docs | 2 | 0 |
| shellcheck | shellcheck.SC2155 | test | 2 | 0 |
| shellcheck | shellcheck.SC2155 | docs | 2 | 0 |
| gosec | gosec.G204 | test | 2 | 0 |
| gosec | gosec.G107 | test | 2 | 0 |
| shellcheck | shellcheck.SC1091 | docs | 2 | 0 |
| shellcheck | shellcheck.SC2015 | docs | 2 | 0 |
| shellcheck | shellcheck.SC2329 | test | 2 | 0 |
| shellcheck | shellcheck.SC2012 | test | 2 | 0 |
| graudit | graudit.js.sig52 | docs | 2 | 0 |
| graudit | graudit.js.sig51 | docs | 2 | 0 |
| graudit | graudit.python.sig68 | docs | 2 | 0 |
| graudit | graudit.python.sig50 | docs | 2 | 0 |
| graudit | graudit.python.sig22 | test | 2 | 0 |
| graudit | graudit.python.sig37 | test | 2 | 0 |
| shellcheck | shellcheck.SC2148 | docs | 1 | 0 |
| kics | kics.610e266e-6c12-4bca-9925-1ed0cd29742b | docs | 1 | 0 |
| kics | kics.698ed579-b239-4f8f-a388-baa4bcb13ef8 | docs | 1 | 0 |
| kics | kics.ce76b7d0-9e77-464d-b86f-c5c48e03e22d | docs | 1 | 0 |
| shellcheck | shellcheck.SC2120 | docs | 1 | 0 |
| shellcheck | shellcheck.SC1007 | docs | 1 | 0 |
| shellcheck | shellcheck.SC2046 | docs | 1 | 0 |
| shellcheck | shellcheck.SC2043 | test | 1 | 0 |
| semgrep | axebom.javascript.insecure-random-token | test | 1 | 0 |
| shellcheck | shellcheck.SC2024 | test | 1 | 0 |
| opengrep | axebom.javascript.eval-nonliteral | test | 1 | 0 |
| shellcheck | shellcheck.SC2154 | test | 1 | 0 |
| gosec | gosec.G306 | test | 1 | 0 |
| gosec | gosec.G301 | test | 1 | 0 |
| gosec | gosec.G117 | test | 1 | 0 |
| bandit | bandit.B306 | test | 0 | 1 |
| shellcheck | shellcheck.SC2119 | docs | 1 | 0 |
| shellcheck | shellcheck.SC2329 | docs | 1 | 0 |
| shellcheck | shellcheck.SC2012 | docs | 1 | 0 |
| graudit | graudit.typescript.sig13 | test | 1 | 0 |
| graudit | graudit.js.sig70 | test | 1 | 0 |
| graudit | graudit.python.sig52 | test | 1 | 0 |
| graudit | graudit.js.sig45 | docs | 1 | 0 |
| graudit | graudit.python.sig83 | test | 1 | 0 |
| graudit | graudit.python.sig17 | test | 1 | 0 |
| graudit | graudit.go.sig23 | test | 1 | 0 |
| graudit | graudit.python.sig78 | test | 1 | 0 |
| graudit | graudit.js.sig52 | test | 1 | 0 |

## Rule predicates (what each bulk disposition verified per row)
<a id="rule-bandit-b101"></a><a id="rule-ruff-security-s101"></a>
- **B101/S101 (9,905)**: the row's line is an `assert` statement (script: 9,905/9,905 match `^\s*assert\b`); files are pytest/unittest modules (`test_*.py`, 2 `conftest.py`) or test tooling (`owner_world.py`, `gen_python_corpus.py`, `compare_system.py`) under the unshipped trees above.
- **B105/B106/B107 (186)**: statement window checked for real-secret formats (AKIA, ghp_, sk_live, rzp_live, xox*, PEM, JWT, AIza) and high-entropy tokens; all literals read by hand (`app-test-pw`, `Str0ng!Passw0rd#1`, `hunter2-SECRET`, `SECRET-CANARY-...`, `*-test-token`, `dev-internal-token` negative cases for fail-closed config tests, SimpleNamespace/dict fixtures). 5 literals flagged by entropy (`aeiv-test-secret-0123...`, `blisswork-test-secret-0123...`, `py-interop-passphrase-1`, `sälz-ünï-...`, `s3cr3t-Tok_EN-...` redaction canary) were read and name themselves as test values. gosec G101/G117 likewise (G117 push_test.go: key generated by `rsa.GenerateKey` at test time, line 40).
- **B608/S608/axebom sql-string-building (48)**: interpolated names are table/column loop vars or test-built `SET` clauses from constant dicts (`{table}`, `{t}`, `{sets}`, `{ago}`), values bound (`:o`) or test-generated UUIDs; script rejected any interpolation mentioning request/body/payload/params/query/header names (0 hits); all run against disposable test databases. (da02 e2e: generated ids into `docker exec psql` on a throwaway container.)
- **B603/B404/S603/S607 (60)**: no `shell=True`/`os.system`/`os.popen` in any of the files (script); argv are lists of literals (`docker`, `git`, `strings`, `soffice`, `sys.executable`) + test paths.
- **B311/S311 (24)**: all are seeded `random.Random(<int|seed>)` used for reproducible corpus/fuzz ordering; none produces tokens/keys.
- **B310/S310 (19)**: loopback (`127.0.0.1:{port}` in test_log_redaction, test_worker_metrics_live) or docker `--internal` network aliases (`sticky-python:8008`, `svc:8005`, `fake-<impl>:8081`); run scripts confirmed to create `docker network create --internal`.
- **B104/S104 (8)**: 0.0.0.0 binds of test fake servers (fake_provider.py, mock_sticky_svc.py, jwt_fixture_server.py), launched only from run-differential.sh / run-system-parity.sh on `--internal` networks (script check that the run script contains `--internal` and names the file).
- **B108 (7)**: test_inimage.py runs inside a throwaway container, uses `tempfile.mkdtemp` (0700, random); gen_parity_assets.py `/tmp/canary_macro` is a string embedded in a generated malicious test document.
- **B110/B112 (9)**: broad except in oracle/harness scripts, deliberate (expected timeout, import fallback, skip malformed corpus case).
- **gosec (37)**: all in `_test.go`; G104 unchecked `Close()`, G304/G306/G301 test file I/O (reading own source files, `t.TempDir()`), G204 test exec of `os.Args[0]`/`zip`, G107 `http.Get(url)` where url is a local `httptest.NewServer` (outbox_metrics_live_db_test.go:103,123).
- **graudit (1,038 rows)**: each row's matching construct located (offset 0) and read (per signature: `assert (await ...)`, `.execute(` with the SQL rule above, `open(`/`urlopen(`, `.startswith(`, `.replace(`, `.mkdir/.unlink`, `JSON.parse`, `readFileSync`, `createHash`, ...). `graudit.python.sig37` (2 rows: `verify_signature: False`) are tests decoding tokens they just minted.
- **shellcheck (124)**: lint/style (SC2086/SC2016/SC2015/SC2034/SC2164/...) in operator harness scripts or proposal docs; variables are script-local or operator-set and no untrusted input reaches them. SC2164: 3 are `cd "$(dirname ...)"`, 1 is a constant path in a past-run docs log script. SC2016 in security_check.sh is intentional single-quoting of probe code evaluated inside the container. SC1090 in donation-reconcile-run.sh/donation-watchdog.sh: sources an operator env file; scripts are marked PROPOSED/not installed (donation feature removed).
- **kics (3)**: `docs/billing/DONATION/phase3/proposed/docker-compose.billing-dark.yml` is a 1-key override (image only) of a removed feature, marked "PROPOSED (not applied)", referenced by nothing; hardening keys are inherited from the base compose when merged.
- **opengrep `eval-nonliteral` themeInit.test.ts:16**: `new Function(source)()` evaluates the repo's own `apps/web|desktop/.../theme-init.js` read at lines 10-13, not external data. **semgrep `insecure-random-token` websockets.js:67**: `Math.random` picks an index into a pre-minted TOKENS array, no token derived from it.

## Found NOT test-only / noteworthy
1. **bandit.B306 (OPEN, low)** `tools/da02-historical-access/tests/e2e_pg_pipeline.py:59` `tempfile.mktemp(suffix=".json")` - predictable-name TOCTOU in a developer e2e harness. Not shipped; fix = `tempfile.mkstemp`/`NamedTemporaryFile`. Left OPEN (I was read-only).
2. **Test helper Go packages in the production tree (not in any scanner row, recorded for the ledger)**: `services/messaging-svc/internal/extmail/{testtls,smtptest,exttest,imaptest}` are non-`_test` files importing `testing`/`httptest`, and `messaging-svc/Dockerfile:31` COPYs the whole module into the build stage. Computed import closure of all 5 messaging cmds shows none is linked, so no helper (e.g. self-signed TLS) is in the binary; hygiene only (could be renamed `*_test.go`/moved to an `internal/.../testutil` build-tagged dir).
3. `rust-services/doc-converter/tests/security_check.sh` and `services/doc-converter/tests/security_check.sh` deliberately probe 1.1.1.1:443 / 8.8.8.8:53 from inside a no-egress container to assert they are unreachable (real attempts, expected to fail); run via throwaway containers on `--internal` networks.
4. No `verify=False`/`InsecureSkipVerify`/`curl -k` outside a comment (ws-gateway origin_e2e_test.go:17 comment), no `pickle`/`yaml.load`/`eval` on external data, no non-loopback network call (all external-looking URLs are string constants asserted against or `httpx.MockTransport`/monkeypatched clients; `auth-svc/tests/aeiv_sim.py` uses `MockTransport`).

## Rows left OPEN
- 1: bandit.B306 above.

## Limits / unverified
- Line numbers: predicates read the current working tree; the scan predates uncommitted edits, so rows were validated by construct presence at (or, for none in the end, within 1 line of) the stated line.
- "Shipped" is shown for Docker images, Electron `files`, Metro/Vite import graphs and Go/Cargo build targets from configuration and local computation; I did not build the images or run `expo export`/`electron-builder` (Docker not used). Built `apps/web/dist` and `apps/desktop/out` already on disk were inspected for test files (none).
- Shellcheck/kics/graudit rows are lint-class; the FALSE_POSITIVE_VERIFIED basis is "not shipped + operator/dev input only", not a claim the scripts are lint-clean.
