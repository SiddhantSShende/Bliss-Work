# SECURITY PHASE E - PRODUCTION-CODE SAST TRIAGE (Agent P) - 2026-12-29

Scope: ledger rows with kind=SAST, category=prod, status OPEN, excluding secret detections and the coordinator-owned files
(docker-compose.prod.yml, apps/web/Dockerfile, infra/postgres/Dockerfile, rust-services/docker/toolchain.Dockerfile).
Result file: `ledger/dispositions/agent_p_prod.jsonl` (1516 records, 1 per row; `build_ledger.py` reports applied, rejected=0).
Nothing was deployed, restarted or built on the production VM; all containers were disposable (`bwtest-agentp-*`, one at a time).

## Totals recorded

| status | rows |
|---|---|
| FALSE_POSITIVE_VERIFIED | 1268 |
| FIXED_TESTED | 46 |
| FIXED_NOT_TESTED | 28 |
| BLOCKED_EXTERNAL (owner decision) | 62 |
| OPEN (real, unfixed) | 112 |

Per severity (status): high 12 rows = 10 FP, 2 OPEN. medium 282 = 97 FP, 27 FIXED_TESTED, 26 FIXED_NOT_TESTED, 62 BLOCKED_EXTERNAL, 70 OPEN.
low 352 = 299 FP, 13 FIXED_TESTED, 1 FIXED_NOT_TESTED, 39 OPEN. unknown 870 = 862 FP, 6 FIXED_TESTED, 1 FIXED_NOT_TESTED, 1 OPEN.

## Method
* Every rule was reduced to its distinct (file, rule) pairs; for each pair the matched line was read at HEAD (git show) and, where the rule is
  data-flow dependent, proven by script: Python `ast` (SQL strings: constant vs interpolated operands, variable provenance), `docker compose config`
  resolved models (merge-key/overlay hardening), shellcheck re-runs (`-x -P SCRIPTDIR`), hadolint re-runs, PyYAML parse of every dev-compose port.
* No disposition was derived from a rule id alone. graudit rows (713) are grep signatures: per-line classifiers were written per signature, lines that
  did not match a verified benign pattern were printed and read by hand (none were left unclassified).
* Line numbers in the CSV are the scan-commit (HEAD) lines; working-tree edits shift them, so evidence quotes the code, not only the number.

## Real defects found and fixed
1. `scripts/rewrap-crypto-keys.py` (bandit B101/ruff S101, 5 sites x 2 engines): the verify-before-commit gates of the KEK/blind-index re-wrap tool were
   `assert` statements. `python -O`/PYTHONOPTIMIZE strips them and an unverified re-wrap would commit. Replaced with `_require()` raising RuntimeError
   inside the transaction. Test `scripts/tests/test_rewrap_crypto_keys_gates.py` (5 tests; fake connection): 5 passed in python:3.13-slim; the same file run
   against the HEAD script FAILS (python-O case and no-assert case). FIXED_TESTED.
2. `services/auth-svc/app/overload.py:182` (graudit sig41): the 503 body was built by `%`-formatting the client X-Request-ID with only quote/backslash stripping;
   control characters produced invalid JSON and 8-bit/control bytes were echoed into the response header. Now printable-ASCII filter + json.dumps. Test:
   `tools/dev/python-svc-sandbox.sh auth-svc tests/test_overload.py`: 15 passed incl. new `test_control_and_8bit_bytes_in_request_id_are_dropped_not_echoed`.
   FIXED_TESTED. (Not exploitable beyond the caller's own response; robustness/defence in depth.)
3. `scripts/ops/region-bridge-dependency-check.sh:71` (SC2119/SC2120): documented `--kafka`/`--nats` options were silently ignored (`checks` called without
   `"$@"`), so the "do NOT retire region-bridge" check under-reported. Fixed; ran with both flags: sections now execute and stop at the `:?` guards. FIXED_TESTED.
4. Hardening edits: `docker-compose.yml` dev `x-svc-defaults` now `cap_drop: [ALL]` + `no-new-privileges` (12 app-tier services; doc-converter gets
   security_opt) - resolved model verified, dev stack NOT started => FIXED_NOT_TESTED (24+1 kics rows). Seven Python Dockerfiles: pip pinned to
   26.1.2 (the pip already in the digest-pinned base) + `--no-cache-dir`; hadolint DL3013 cleared, `pip install --dry-run -r requirements.txt` resolves in the
   pinned base for all 7 services; image NOT built => FIXED_TESTED for the lint/resolution, noted as not built. `codeql.yml` top-level `permissions: contents: read`
   (FIXED_NOT_TESTED). `ws-gateway/Dockerfile` RUN layers merged (hadolint DL3059 cleared, not built).
5. Lint-level script fixes verified by shellcheck re-run + `bash -n` (FIXED_TESTED): SC2155 x3 (docker-user-allowlist.sh, desktop-release-macos-local.sh,
   migrate-blobs-to-s3.sh), unused vars/loop counters (create-topics.sh, selftest, pg-role lab, itest-infra.sh, check-media-disk.sh, python-test.sh), SC2043
   (render-livekit-recording-config.sh, run without REDIS_PASSWORD prints the same message). `scripts/publish-desktop.sh:204` `rm -rf "${BACKUP:?}/${old:?}"`
   (SC2115) is FIXED_NOT_TESTED: a runtime test of the rm loop was refused by the harness safety check and was not run.

## Items verified as NOT vulnerabilities (highlights)
* bandit B608 x17 in `tools/donation-archive/donation_archive.py` (read individually, AST dump of every f-string): identifiers come from the module constant TABLES / DB
  catalog and pass through `qi()` quoting; predicates are static strings; every value is a bound parameter; archive-supplied column names must exist in the live table.
* ruff S608 x51 + graudit `.execute(` x427 (auth-svc admin and others): 364 statements are constant strings; the dynamic ones concatenate only static fragments
  (`ws`, `where`, `src`, `_STATUS_SQL`, `_COLS`, ...) whose provenance was traced; values are bound. `purge_orgs` iterates a 24-element tuple of literals.
* extmail OAuth callback open-redirect: destination = operator `EXTMAIL_WEB_BASE` + server-stored path validated by `safeRedirect`; a no-DB table test of the real function passed
  (the repo's DB-gated test skips here). G304 x4: all path builders validate (uuid + sha regex, allowlists); `go test ./internal/blob` ok.
* G101/G117/G505, jinja2 autoescape (text/plain halves only; render check shows HTML escaped, text raw), B311 (CAPTCHA image noise only; answer uses `secrets`), kics merge-key
  false positives (docker-compose.rust.d x10 services and rust-services/*/deploy overlays resolved against docker-compose.prod.yml: cap_drop ALL, no-new-privileges,
  healthcheck present), dev-compose "secrets" (documented dev defaults; all 36 dev services publish only on 127.0.0.1; `.env.prod` overrides the shared internal tokens).

## Left OPEN (112) and why
* infra/caddy/Dockerfile (3: kics fd54f200, trivy DS-0002, checkov CKV_DOCKER_3): caddy runs as root in the container. Mitigated in compose (cap_drop ALL + NET_BIND_SERVICE, no-new-privileges)
  but a non-root edge needs setcap and ownership change of the `caddy_data` volume (ACME account/certs); untestable on the prod VM. Needs an operator-run staging migration.
* kics 'Chown Flag Exists' (39): `COPY --chown` makes shipped binaries owned by the runtime user. Mitigated at runtime (read_only: true, cap_drop ALL for every consuming service, verified from the resolved
  prod model) but not changed because it needs an image build/start to validate permissions.
* Dev/test compose hardening gaps (55 in docker-compose.yml infra/observability/ws-load/staging services, 9 in rust-services/ws-gateway/deploy/docker-compose.redrive.yml, 6 in infra/livekit/.livekit-test-override.yml): lack cap_drop/no-new-privileges/healthcheck. Real but
  low exposure (loopback-only dev stack); cannot be proven never used in a deployed environment (`make up` can start the dev stack on this host), and capability needs of stock images cannot be established without starting them.

## BLOCKED_EXTERNAL (62) - owner decision, not a hidden blocker
Dockerfile OS-package pinning (hadolint DL3008/DL3018 + kics 965a08d7/d3499f6d): 26 apt + 5 apk installs x2 engines. Pinning exact versions breaks builds whenever Debian/Alpine rotates a version out; leaving them
unpinned relies on digest-pinned bases + scheduled rebuilds. Needs an owner policy decision (pin vs accept); no engineering action is pending.

## Coordinator notes / limits
* Images were never built and the dev stack never started; any FIXED_NOT_TESTED / "not built" claim above stays unverified at runtime.
* kics, bandit and ruff were not re-run (not available as images here); hadolint, shellcheck, `docker compose config`, ast checks and the pytest/go runs above were.
* Observations not recorded as findings: `multiproc.py` leader lock opens a file in the per-process state dir under /tmp without O_NOFOLLOW (container-private tmpfs; no other local users);
  `scripts/render-livekit-recording-config.sh` and `region-bridge-dependency-check.sh` were executed once during testing (read-only/diagnostic paths).
* Rows for the four coordinator-owned files were left untouched; the ledger CSV and build_ledger.py were not edited.

## Per-(engine, rule, severity) disposition table
| engine | rule | sev | total | FP | FIXED_TESTED | FIXED_NOT_TESTED | BLOCKED_EXTERNAL | OPEN |
|---|---|---|---|---|---|---|---|---|
| bandit | B101 | low | 54 | 49 | 5 | 0 | 0 | 0 |
| bandit | B103 | medium | 1 | 1 | 0 | 0 | 0 | 0 |
| bandit | B104 | medium | 3 | 3 | 0 | 0 | 0 | 0 |
| bandit | B105 | low | 12 | 12 | 0 | 0 | 0 | 0 |
| bandit | B106 | low | 1 | 1 | 0 | 0 | 0 | 0 |
| bandit | B107 | low | 1 | 1 | 0 | 0 | 0 | 0 |
| bandit | B110 | low | 10 | 10 | 0 | 0 | 0 | 0 |
| bandit | B112 | low | 2 | 2 | 0 | 0 | 0 | 0 |
| bandit | B311 | low | 58 | 58 | 0 | 0 | 0 | 0 |
| bandit | B404 | low | 7 | 7 | 0 | 0 | 0 | 0 |
| bandit | B603 | low | 11 | 11 | 0 | 0 | 0 | 0 |
| bandit | B608 | medium | 17 | 17 | 0 | 0 | 0 | 0 |
| checkov | CKV2_GHA_1 | unknown | 1 | 0 | 0 | 1 | 0 | 0 |
| checkov | CKV_DOCKER_2 | unknown | 2 | 2 | 0 | 0 | 0 | 0 |
| checkov | CKV_DOCKER_3 | unknown | 1 | 0 | 0 | 0 | 0 | 1 |
| checkov | CKV_DOCKER_7 | unknown | 1 | 1 | 0 | 0 | 0 | 0 |
| checkov | CKV_GHA_7 | unknown | 2 | 2 | 0 | 0 | 0 | 0 |
| gosec | G101 | high | 2 | 2 | 0 | 0 | 0 | 0 |
| gosec | G104 | low | 3 | 3 | 0 | 0 | 0 | 0 |
| gosec | G117 | medium | 1 | 1 | 0 | 0 | 0 | 0 |
| gosec | G304 | medium | 4 | 4 | 0 | 0 | 0 | 0 |
| gosec | G505 | medium | 1 | 1 | 0 | 0 | 0 | 0 |
| graudit | js.sig27 | unknown | 43 | 43 | 0 | 0 | 0 | 0 |
| graudit | js.sig28 | unknown | 1 | 1 | 0 | 0 | 0 | 0 |
| graudit | js.sig31 | unknown | 1 | 1 | 0 | 0 | 0 | 0 |
| graudit | js.sig44 | unknown | 13 | 13 | 0 | 0 | 0 | 0 |
| graudit | js.sig48 | unknown | 9 | 9 | 0 | 0 | 0 | 0 |
| graudit | js.sig52 | unknown | 1 | 1 | 0 | 0 | 0 | 0 |
| graudit | js.sig56 | unknown | 2 | 2 | 0 | 0 | 0 | 0 |
| graudit | js.sig59 | unknown | 7 | 7 | 0 | 0 | 0 | 0 |
| graudit | js.sig61 | unknown | 1 | 1 | 0 | 0 | 0 | 0 |
| graudit | js.sig62 | unknown | 8 | 8 | 0 | 0 | 0 | 0 |
| graudit | js.sig68 | unknown | 2 | 2 | 0 | 0 | 0 | 0 |
| graudit | js.sig70 | unknown | 5 | 5 | 0 | 0 | 0 | 0 |
| graudit | js.sig9 | unknown | 1 | 1 | 0 | 0 | 0 | 0 |
| graudit | python.sig106 | unknown | 35 | 35 | 0 | 0 | 0 | 0 |
| graudit | python.sig17 | unknown | 1 | 1 | 0 | 0 | 0 | 0 |
| graudit | python.sig22 | unknown | 1 | 1 | 0 | 0 | 0 | 0 |
| graudit | python.sig23 | unknown | 3 | 3 | 0 | 0 | 0 | 0 |
| graudit | python.sig35 | unknown | 2 | 2 | 0 | 0 | 0 | 0 |
| graudit | python.sig39 | unknown | 4 | 4 | 0 | 0 | 0 | 0 |
| graudit | python.sig41 | unknown | 20 | 19 | 1 | 0 | 0 | 0 |
| graudit | python.sig45 | unknown | 4 | 4 | 0 | 0 | 0 | 0 |
| graudit | python.sig49 | unknown | 2 | 2 | 0 | 0 | 0 | 0 |
| graudit | python.sig50 | unknown | 23 | 23 | 0 | 0 | 0 | 0 |
| graudit | python.sig51 | unknown | 4 | 4 | 0 | 0 | 0 | 0 |
| graudit | python.sig52 | unknown | 4 | 4 | 0 | 0 | 0 | 0 |
| graudit | python.sig53 | unknown | 1 | 1 | 0 | 0 | 0 | 0 |
| graudit | python.sig56 | unknown | 1 | 1 | 0 | 0 | 0 | 0 |
| graudit | python.sig59 | unknown | 2 | 2 | 0 | 0 | 0 | 0 |
| graudit | python.sig60 | unknown | 1 | 1 | 0 | 0 | 0 | 0 |
| graudit | python.sig61 | unknown | 3 | 3 | 0 | 0 | 0 | 0 |
| graudit | python.sig62 | unknown | 26 | 26 | 0 | 0 | 0 | 0 |
| graudit | python.sig68 | unknown | 44 | 44 | 0 | 0 | 0 | 0 |
| graudit | python.sig7 | unknown | 1 | 1 | 0 | 0 | 0 | 0 |
| graudit | python.sig70 | unknown | 2 | 2 | 0 | 0 | 0 | 0 |
| graudit | python.sig78 | unknown | 7 | 7 | 0 | 0 | 0 | 0 |
| graudit | python.sig96 | unknown | 427 | 427 | 0 | 0 | 0 | 0 |
| graudit | typescript.sig25 | unknown | 1 | 1 | 0 | 0 | 0 | 0 |
| hadolint | DL3008 | medium | 26 | 0 | 0 | 0 | 26 | 0 |
| hadolint | DL3013 | medium | 7 | 0 | 7 | 0 | 0 | 0 |
| hadolint | DL3018 | medium | 5 | 0 | 0 | 0 | 5 | 0 |
| hadolint | DL3025 | medium | 6 | 6 | 0 | 0 | 0 | 0 |
| hadolint | DL3059 | low | 5 | 4 | 0 | 1 | 0 | 0 |
| hadolint | DL3066 | low | 26 | 26 | 0 | 0 | 0 | 0 |
| hadolint | DL4006 | medium | 1 | 1 | 0 | 0 | 0 | 0 |
| kics | 02d9c71f | medium | 7 | 0 | 7 | 0 | 0 | 0 |
| kics | 487f4be7 | high | 1 | 1 | 0 | 0 | 0 | 0 |
| kics | 610e266e | medium | 61 | 20 | 0 | 13 | 0 | 28 |
| kics | 698ed579 | medium | 23 | 10 | 0 | 0 | 0 | 13 |
| kics | 965a08d7 | medium | 26 | 0 | 0 | 0 | 26 | 0 |
| kics | aa93e17f | low | 39 | 0 | 0 | 0 | 0 | 39 |
| kics | b03a748a | low | 2 | 2 | 0 | 0 | 0 | 0 |
| kics | baee238e | high | 7 | 7 | 0 | 0 | 0 | 0 |
| kics | ce76b7d0 | medium | 61 | 20 | 0 | 12 | 0 | 29 |
| kics | d3499f6d | medium | 5 | 0 | 0 | 0 | 5 | 0 |
| kics | f2f903fb | low | 7 | 0 | 7 | 0 | 0 | 0 |
| kics | fd54f200 | high | 1 | 0 | 0 | 0 | 0 | 1 |
| opengrep | go.open-redirect-request | medium | 1 | 1 | 0 | 0 | 0 | 0 |
| opengrep | python.jinja2-autoescape | medium | 2 | 2 | 0 | 0 | 0 | 0 |
| ruff-security | S101 | unknown | 25 | 20 | 5 | 0 | 0 | 0 |
| ruff-security | S104 | unknown | 1 | 1 | 0 | 0 | 0 | 0 |
| ruff-security | S105 | unknown | 2 | 2 | 0 | 0 | 0 | 0 |
| ruff-security | S110 | unknown | 1 | 1 | 0 | 0 | 0 | 0 |
| ruff-security | S310 | unknown | 4 | 4 | 0 | 0 | 0 | 0 |
| ruff-security | S311 | unknown | 56 | 56 | 0 | 0 | 0 | 0 |
| ruff-security | S603 | unknown | 7 | 7 | 0 | 0 | 0 | 0 |
| ruff-security | S607 | unknown | 3 | 3 | 0 | 0 | 0 | 0 |
| ruff-security | S608 | unknown | 51 | 51 | 0 | 0 | 0 | 0 |
| shellcheck | SC1007 | medium | 1 | 1 | 0 | 0 | 0 | 0 |
| shellcheck | SC1090 | medium | 2 | 2 | 0 | 0 | 0 | 0 |
| shellcheck | SC1091 | low | 22 | 22 | 0 | 0 | 0 | 0 |
| shellcheck | SC2012 | low | 5 | 5 | 0 | 0 | 0 | 0 |
| shellcheck | SC2013 | low | 2 | 2 | 0 | 0 | 0 | 0 |
| shellcheck | SC2015 | low | 43 | 43 | 0 | 0 | 0 | 0 |
| shellcheck | SC2016 | low | 24 | 24 | 0 | 0 | 0 | 0 |
| shellcheck | SC2034 | medium | 10 | 2 | 8 | 0 | 0 | 0 |
| shellcheck | SC2043 | medium | 1 | 0 | 1 | 0 | 0 | 0 |
| shellcheck | SC2054 | medium | 1 | 1 | 0 | 0 | 0 | 0 |
| shellcheck | SC2086 | low | 13 | 13 | 0 | 0 | 0 | 0 |
| shellcheck | SC2115 | medium | 1 | 0 | 0 | 1 | 0 | 0 |
| shellcheck | SC2119 | low | 1 | 0 | 1 | 0 | 0 | 0 |
| shellcheck | SC2120 | medium | 1 | 0 | 1 | 0 | 0 | 0 |
| shellcheck | SC2155 | medium | 3 | 0 | 3 | 0 | 0 | 0 |
| shellcheck | SC2206 | medium | 2 | 2 | 0 | 0 | 0 | 0 |
| shellcheck | SC2295 | low | 1 | 1 | 0 | 0 | 0 | 0 |
| shellcheck | SC2329 | low | 1 | 1 | 0 | 0 | 0 | 0 |
| shellcheck | SC3045 | medium | 2 | 2 | 0 | 0 | 0 | 0 |
| trivy-config | DS-0002 | high | 1 | 0 | 0 | 0 | 0 | 1 |
| trivy-config | DS-0026 | low | 2 | 2 | 0 | 0 | 0 | 0 |
