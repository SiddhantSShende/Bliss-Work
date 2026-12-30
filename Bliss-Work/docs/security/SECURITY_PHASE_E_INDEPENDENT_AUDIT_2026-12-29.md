# Phase E independent adversarial audit of the bulk dispositions (Agent R)

Date: 2026-12-29. Scope: agent_s_secrets (6,600 rows), agent_t_tests (11,471), agent_p_prod (1,516) in
`docs/security/ledger/dispositions/*.jsonl`, plus ledger integrity. Strictly read-only on the repo (no edits, no
docker, no builds, nothing executed against production). Scratch: `/tmp/claude-1000/s/163009519635/scratchpad/agent_r/`
(scripts: `s1.py s2.py s3.py s4.py t1.py t2.py p2b.py`). Secret values were never printed (first 4 chars + length at most,
mostly only length/entropy).

## Headline

| Output | Rows examined | Disagreements | Real credential / real defect found | Estimated error rate (95 % upper bound) | Recommendation |
|---|---|---|---|---|---|
| agent_s (secrets) | 641 sampled + 4 bulk groups scripted over all 5,527 rows + whole-repo literal check | 0 | 0 | 0 / 641 sampled (<= 0.5 %); bulk groups 0 / 2,106 scripted | ACCEPT, no row re-opened |
| agent_t (test code) | 250 sampled (150 proportional seed 12 + 100 non-assert seed 12) + full Dockerfile proof | 0 | 0 | 0 / 250 (<= 1.2 %) | ACCEPT; one methodological caveat (graph-gw) |
| agent_p (prod) | 62 medium/high FP + 384 graudit `.execute` rows re-parsed + all 74 FIXED rows (diffs + tests read) | 0 wrong verdicts; 14 over-labelled FIXED_TESTED | 0 | 0 / 446 FP rows; 0 / 74 fixes incorrect | ACCEPT FP/FIXED; re-label 14 kics rows (below) |
| ledger integrity | all 20,244 CSV rows | 0 policy violations | CSV is OLDER than builder script (24 rows + 4 NEW rows) | n/a | REGENERATE CSV before sign-off |

No agent disposition touched a row that the coordinator's builder had already closed: running a copy of
`build_ledger.py` with an empty `dispositions/` directory and intersecting its non-OPEN rows with all 19,588 disposition
keys gives 0 overlaps (applied=19588, rejected=0 in a full rebuild).

## 1. Secrets (agent_s)

Population: 6,600 rows (detect-secrets 6,578 [hex 3,987; base64 1,798; secret-keyword 642; basic-auth 118; private-key 4;
aws 2; jwt 1], gitleaks generic-api-key 24, trufflehog 22, kics 2). Rows outside a tests/fixtures/docs/i18n directory: 111
(109 are `*_test.go`/`*.test.ts` files, 2 are `docker-compose.prod.yml`).

Sample (seed 11, `random.Random(11)`): all 173 rows of private-key, aws, json-web-token, basic-auth, gitleaks, trufflehog,
kics rules; all 111 non-test-directory rows; 406 rule-proportional stratified rows; union = 641 rows over 167 files.
Independent method (no agent_s code): read the flagged line at git HEAD (scan commit) and working tree (identical for 639
of 641; the other 2 are the compose rows, HEAD used); extracted candidate tokens; Shannon entropy; hex/base64 decode
(digest-sized? ASCII? DER?); exact occurrence counts in all non-test source/config files; exact-value match against every
value in `.env` and `.env.prod`.

Whole-repo reverse check (stronger than per-row): every `.env.prod` value of length >= 10 (78 values) was searched in all
5,344 tracked/untracked files. 26 matched, all non-secret configuration (domains, issuer, key-path names, broker host,
URLs). Zero secret-bearing values (POSTGRES_PASSWORD 48 chars, *_DATABASE_URL, *_INTERNAL_TOKEN 64 chars, DATA_MASTER_*,
RAZORPAY etc.) occur anywhere in the repository. The `.env` (dev) POSTGRES_PASSWORD (16 chars) is the documented dev default
and appears in 32 files (docker-compose.yml, `.env.example`, `app/config.py` defaults, tests); `config.py` refuses it in
production (`"taskboard_dev_pw" in database_url` check, config.py:336, and test_config_failclosed.py).

Per category (sample, all benign by my own rules):
- 137 rows: lockfile / SHA manifest hashes (npm SRI, Cargo checksum, `.sha256` manifests flagged as "PhraseAccessToken").
- 188 rows: hex strings of digest size (16/20/28/32/48/64 bytes) in bliss-crypto interop vectors / golden data;
  4 giant base64 golden fixtures (2,668..8,876 chars, e2.0..2.9) that triggered the "aws-access-key" rows.
- 52 further entropy rows: KDF test passphrases passed to `NewDevKEKProvider("...-test-passphrase", 0123456789abcdef)`,
  `testSecret` constants, test refresh-token/device-token constants (43/30 chars), crypto vectors. The 16 bliss-crypto and
  messaging-svc literals that also occur in non-test files occur only inside `#[cfg(test)]` modules or are the sequential
  alphabet `0123456789abcdef` (agent_s's "not in non-test index" wording is slightly loose here, verdict unaffected).
- 87 secret-keyword rows: 66 placeholder/low-entropy by rule, 21 individually read (e.g. `Str0ng!Passw0rd#1`, `Correct-Horse-9-Battery!`,
  `plaintext-title-MUST-NOT-LEAK`, `p\r\nA1 LOGOUT` IMAP-injection fixture); none present in any non-test file or `.env.prod`.
- 118 basic-auth rows: 63 placeholder-word passwords, 37 one-to-seven-character literals (`p`, `x`, `sa...`, `sc...`),
  16 the dev default above, 2 coincidental substring hits (`postgres`, `taskboard` usernames equal to `.env.prod` host/user).
  0 prod credentials. (trufflehog "Postgres" 16 rows: `$admin_pw`/`$app_pw` shell variables generated per run.)
- JWT (`ws-gateway/internal/wsticket/service_test.go:27`): payload `{"sub":"u1"}`, signature literally `"signature"`; no `exp`; not
  verifiable by any key. Production Ed25519 public key (`keys/ed25519_public.pem`, readable) occurs in 0 repository files;
  the private key is 0600 uid 10001, git-ignored (`keys/*.pem`), unreadable to me by design, and its public half is absent
  from the repo, so no committed JWT/JWKS/PEM can be tied to it.
- PEM: only 4 `private-key` rows, all `format!("-----BEGIN PRIVATE KEY-----\n{b64}...")` templates or the string `AAAA`
  (auth-svc `tests/postgres/common.rs:175` generates the key at test time with `ring`). `git grep BEGIN.*PRIVATE KEY`
  hits 4 files, none with a key body. No certificate/JWKS under infra/ matches any committed key.
- 2 compose rows: HEAD line 1108 `EXTMAIL_AUTH_INTERNAL_TOKEN: ${AUTH_INTERNAL_TOKEN:-}` and 1756
  `GF_SECURITY_ADMIN_PASSWORD: "${GRAFANA_ADMIN_PASSWORD:?...}"` are variable references (agent_s correctly used HEAD).

Bulk groups re-proven by script over ALL rows of the group (not only the sample): 1,734/1,734 npm baseline `integrity` rows
base64-decode to exactly 20/32/48/64 bytes (SRI); 372/372 Cargo rows are `checksum = "<64 hex>"` lines; 3,421/3,421
"interop corpus" rows lie in `bliss-crypto/tests/data/{python,rust}_generated.json`, whose KEK `passphrase`/`salt`/
`blind_index_secret` fields are `py-int...`/`blind-...` test labels (not equal to any `.env.prod` value).

Disagreements: none. Real-credential candidates: none. Observations (not re-openings): the dev DB password is a committed,
documented default (fail-closed in production by config guards); `.env` (dev) is untracked.

## 2. Test code (agent_t)

"Not shipped" proof, independently re-derived (`t1.py`): all 33 Dockerfile-family files under Bliss-Work/ (services/*,
rust-services/*, apps/web, infra/caddy, infra/postgres, rust-services/docker/toolchain.Dockerfile [dev toolchain; agent_t counted 32]).
- Go services (messaging, notification, ws-gateway, sticky-relay, region-bridge): final stage copies only built binaries.
- 11 Rust Dockerfiles: final stage = binary (+ `services/<svc>/migrations`, `doc-converter/profile-template`); no test dir.
- 8 Python services: final stage = `/opt/venv` + `services/<svc>/app` + `migrations`; scripted walk of every host-context
  COPY source found 0 files matching tests/__tests__/testing/fixtures/e2e/mocks/`test_*.py`/`*_test.*`/conftest. Shared libs
  enter the venv as wheels; every `services/shared/*/pyproject.toml` uses `py-modules = [...]` and the on-disk `build/lib`
  of all 15 packages contains only the module file(s) (SOURCES.txt lists tests, the wheel does not). No app module imports a
  test helper (`grep` for `tests`/`conftest` imports in `services/*/app`: only `noqa re-export for tests` comments).
- apps/web: final = `apps/web/dist` (Vite import graph); `apps/web/public` has no test/fixture file. Desktop electron-builder
  `files` = `out/**/*`, `package.json` (+ koffi excludes); mobile: Metro bundles the import graph, no `assetBundlePatterns`.
- `rust-services/email-worker/src/lib.rs:39 pub mod testkit;` is under `#[cfg(test)]`. No `include_str!/include_bytes!/go:embed`
  of tests/fixtures in non-test code.
- `.dockerignore` excludes `docs/`, `loadtest/`, `*.md`, `.env*`, `keys/`, `*.pem`.
- Caveat (method hole, no row impact): `services/graph-gw/Dockerfile` (in docker-compose.prod.yml) copies
  `/workspace/packages/shared` and `/workspace/services/graph-gw` FROM the build stage into the runtime image, so
  `*.test.ts` files under packages/shared and graph-gw ARE present in that image. agent_t's basis ("0 of the row paths
  covered by any final-stage direct COPY") only considers direct COPY. No agent_t row is in those paths; 12 agent_s rows are
  (packages/shared test files with fake values; verdict unchanged, but the "not shipped" reasoning must not be reused for them).
- Only 117 of 11,471 agent_t rows are in files not named like tests; all are under docs/ (evidence/bench/proposal scripts),
  loadtest/ or `infra/host/tests`; none is referenced by Makefile, Jenkinsfile, .github, compose, systemd or scripts
  (`git grep` of the directory names: only a comment in docker-compose.prod.yml mentions `loadtest/ws-step.sh`).

Sample 1 (seed 12, 150 rows from the 11,224-row pool of bandit B101/B105/B106/B107/B108/B311/B603/B607, ruff S*, graudit):
read the flagged line at HEAD. 143 are `assert` statements in pytest files (B101/S101/sig46), the other 7 are SQL-text helpers in
integration tests, a B106 keyword arg, a B311 seeded RNG, a B105 empty-token fixture and `sys.path.insert`. 0 disagreements. Sample 2 (seed 12, 100 rows excluding `assert`, from the
779 non-assert rows of B105/B106/B108/B310/B311/B404/B603/B607/B608/S3xx/S6xx/graudit): hard-coded test tokens
(`e2e-task-token`, `xoxb-good`, `app-test-pw`), f-string SQL on fixed table names in tests, `random.Random(7)` seeds,
`subprocess.run(["docker", ...])` in generators, `urllib` against local stubs. 0 disagreements; none of the files is
imported by production code.

## 3. Production rows (agent_p)

FALSE_POSITIVE re-verification (62 medium/high rows + 384 scripted):
- All 32 bandit/gosec/opengrep medium/high rows read at the flagged line and the basis checked in code: gosec G101 (public OAuth
  token URLs), G304 x4 (fixed/validated paths), G505 (coturn mandates HMAC-SHA1), G117 (JWT only inside AES-GCM plaintext),
  B103/B104 (dev/test stubs; doc-converter bind is on an `internal: true` network), B608 x17 in `tools/donation-archive`
  (every interpolation is `qi()`-quoted or a static predicate in the constant `TABLES`; verified `qi`, `table_sql`,
  `where_sql`, and the two `where` strings), jinja2 `autoescape=False` (`_text_env` used only for text/plain halves),
  open redirect `extmail.go:327` (verified `safeRedirect`: must start `/`, not `//`, no `\`/control chars, parsed host/scheme
  empty; `EXTMAIL_WEB_BASE` required in production).
- 30 further kics-high / hadolint / shellcheck-medium / checkov rows read; kics compose "secret" rows resolved to HEAD lines
  (dev tokens `dev-root`, `dev-internal-token-sticky`; `.env.prod` has 64-char STICKY/WS_GATEWAY/AUTH/TASK/MESSAGING/
  INTEGRATIONS tokens and sticky-svc `config.py:73` fails closed if unset; neither dev literal occurs in prod config).
- 384 graudit `.execute(` rows (all agent_p rows saying "AST ... execute"): re-parsed with `ast` at HEAD: 365 are string
  literals; 18 add only `ws`/`cur`/`src`/`where`/`_STATUS_SQL`, which I traced to constant fragments with bound parameters
  (`billing._ws`, `telemetry._source_filter`, `authdata` clause lists); 1 unparseable file. No tainted fragment.
- 111 rows `captcha_image.py` (`random` module): answer string is `secrets.choice` in `captcha_service._generate_value` and
  compared with `compare_digest`; `random` only draws noise/layout. Verified.

FIXED rows (74 = 46 FIXED_TESTED + 28 FIXED_NOT_TESTED), diffs read from the working tree:
- `scripts/rewrap-crypto-keys.py` B101/S101 (10 rows): 5 `assert` -> `_require()` raising RuntimeError inside the transaction.
  New `scripts/tests/test_rewrap_crypto_keys_gates.py` drives `migrate_db()` with a fake connection, tampered vs good blind
  index, with and without `python -O`, plus an AST no-assert check. Genuine test of the defect. Correct; no behaviour change
  on the success path.
- `services/auth-svc/app/overload.py` graudit sig41: request id reduced to printable ASCII, body built with `json.dumps`;
  test `test_control_and_8bit_bytes_in_request_id_are_dropped_not_echoed` asserts strict-JSON and header/body equality.
  Behaviour note: ids with non-ASCII/control bytes are now stripped (previously echoed raw); quotes/backslashes now kept and escaped.
  No authz/API contract change.
- 11 shell edits (SC2034/SC2155/SC2115/SC2043/SC2119-2120): all `bash -n` OK (re-run by me), semantics checked by reading
  (`itest-infra.sh pw()` function, `check-media-disk.sh read` `_`, removed `REPO_ROOT`/`dev_req_file`/`new` have no other uses,
  `${BACKUP:?}/${old:?}` guards). Behaviour change to flag: `region-bridge-dependency-check.sh:71 checks "$@"` makes
  `--kafka/--nats` actually run and hit the `${KAFKA_CONTAINER:?}` guards (ops script; the agent documented it).
- 7 Dockerfiles `pip install --no-cache-dir "pip==26.1.2"` (21 rows) and `ws-gateway` DL3059 merge; dev compose
  `cap_drop: [ALL]` + `no-new-privileges` on the 12 app-tier services merging `x-svc-defaults` (all non-root images; dev
  stack not started); codeql.yml top-level `permissions: contents: read` (YAML parses). Correct as written.
- Caveats on labels, not on correctness: (a) the 14 rows `kics.02d9c71f...` and `kics.f2f903fb...` (7 Dockerfiles x 2) are
  FIXED_TESTED although the basis itself says kics was not re-run and no image was built; I recommend FIXED_NOT_TESTED for these 14
  (hadolint + `pip install --dry-run` are real but are not the scanner that raised them). (b) "26.1.2 is the pip already shipped in the
  base" concerns the system pip; in a `python -m venv` the pip is the ensurepip-bundled one, so the pin can change the venv pip
  version. Not verifiable without docker; low risk. (c) 117 FP rows and 13 FIXED_TESTED shellcheck rows use free-text evidence
  ("code line read at HEAD", "shellcheck rerun clean") that names no stored artifact.

BLOCKED_EXTERNAL (62 rows, hadolint DL3008/DL3018 and kics 965a08d7/d3499f6d): genuine owner policy (exact apt/apk pins vs
rebuild breakage); evidence is the text "owner decision: Dockerfile package-pinning policy", not a file. Acceptable; the
decision itself must be recorded in the risk register. Not an approved risk.

## 4. Ledger integrity (CSV, 20,244 rows)

- Statuses all in the allowed set; ACCEPTED_RISK_APPROVED = 0; every non-OPEN row (20,077) has non-empty basis and evidence;
  every OPEN row has a basis.
- Evidence references: 19,885 non-OPEN rows cite an existing file under docs/security/ or the repo; 62 are the owner-decision
  text above; 130 are free text (117 agent_p FP, 13 agent_p shellcheck FIXED). 0 cite a missing file.
- Coordinator rows (docker-compose.prod.yml, apps/web/Dockerfile, infra/postgres/Dockerfile, toolchain, NEW-*): NOT overwritten by
  agent dispositions (0 key overlap; coordinator.jsonl last in sort order, key e2e_pg_pipeline.py:59 B306 is also an agent_t OPEN row
  and correctly ends FIXED_NOT_TESTED; fix read: `mkdtemp` private dir, `rmdir` after use).
- DEFECT: the committed CSV/summary (08:34:57) is older than `build_ledger.py` (08:37:29). A fresh rebuild with the current script
  and all dispositions gives 20,248 rows: FALSE_POSITIVE_VERIFIED 19,670, FIXED_TESTED 298, FIXED_NOT_TESTED 30, BLOCKED_EXTERNAL 95,
  NOT_REPRODUCIBLE 12, OPEN 143 (CSV: 19,664 / 287 / 30 / 84 / 12 / 167; total 20,244). 25 rows differ: 24 docker-compose.prod.yml
  coordinator rows that the CSV still shows OPEN (kics 1c1325ff, 698ed579, 451d79dc, bc2908f3, 071a71ff at lines 237, 315, 354, 385,
  447, 535, 900, 1561-1698) and NEW-06 (line/path), plus NEW-10..NEW-13 missing from the CSV. Reports citing CSV counts must be
  re-reconciled after regenerating. Also note 3 agent rows carry `line: "None"` (trivy DS-0002/DS-0026): the builder accepts them
  (applied=19588, rejected=0) but they are fragile to key matching.

## Rows to re-open

None. Optional re-labels (no re-open): the 14 kics 02d9c71f/f2f903fb Dockerfile rows -> FIXED_NOT_TESTED.
Mandatory before final reconciliation: regenerate the CSV from the current builder and re-run the report reconciliation.

## Limits of this audit

Sample-based: 0 errors in 641 + 250 + 446 only bounds each error rate to about 0.5 % / 1.2 % / 0.7 % at 95 % confidence for
the sampled populations. Not verified: container behaviour (no docker allowed), the effect of pins on the real venv pip, whether
`git history` (earlier commits) contains credentials removed from HEAD (scan rows reflect HEAD; a separate history scan exists
at `scratchpad/gitleaks_history.json` and was not re-assessed here), content of the unreadable private key. The 5,527 bulk-group
rows were proven structurally by script, not read one by one.
