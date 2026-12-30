# Final re-scan reconciliation (Agent H) - 2026-12-29 r2

> The triage report it compares against (`SECURITY_PHASE_E_SECRETS_TRIAGE_2026-12-29.md`) was merged into [SECURITY_REMEDIATION_PROGRAMME.md](SECURITY_REMEDIATION_PROGRAMME.md) section 5.3 on 2026-12-30.

> **Superseded numbers (final review A, F-4).** This file was written by the re-scan agent before the later gosec re-run and fixes. The ledger is authoritative: **668 groups (651 FALSE_POSITIVE_VERIFIED, 5 FIXED_TESTED, 11 BLOCKED_EXTERNAL, 1 OPEN)**; gosec ran over all 11 Go modules (35 issues, not "6 of 11 / 3 issues"); three of the originally OPEN rows were fixed afterwards (heredoc backticks x2, web Dockerfile chown) and the single remaining OPEN row is the `media_blobs` rw volume.

Scope: reconcile the final re-scan of the working-tree snapshot (raw outputs in `docs/security/scan-output-2026-12-29/`) against
`docs/security/ledger/SECURITY_MASTER_LEDGER_2026-12-29-r2.csv`. Read-only on source: the only files written are this report and
`docs/security/ledger/inputs/rescan_findings.json` (655 rows, picked up by `build_ledger.py` as kind `RESCAN`; verified by running the
builder into a scratch path: 0 rows rejected). No docker, no builds, no tests were run in this pass; all test claims below are
the ledger's earlier evidence, cited as such.

## Result

| | Rows |
|---|---:|
| Distinct (engine, rule, path) groups investigated | 655 |
| FALSE_POSITIVE_VERIFIED | 638 |
| BLOCKED_EXTERNAL (known upstream/owner items) | 11 |
| FIXED_TESTED (code changed by this programme addresses it; evidence = earlier ledger rows) | 2 |
| **OPEN (genuine, low severity, none exploitable)** | **4** |

No new high/medium security defect and no real credential was found. The 4 OPEN rows are hardening / correctness observations
(section "Real new issues"). Nothing was promoted by rule id alone; each group was read at the code (see Method).

## Per-scanner table

| Tool (version) | Scope / command (from the scan harness) | Raw | Unmatched hits -> groups | Dispositions |
|---|---|---:|---|---|
| bandit | whole Python tree, JSON | 8,774 | 35 -> 25 | 23 FP, 2 FIXED_TESTED |
| ruff `--select S` | Python tree, security rules only | 8,667 | 6,783 -> 527 | 527 FP |
| hadolint | every Dockerfile + `*.dockerignore` fed as input (84 raw) | 84 | 14 -> 14 | 14 FP |
| shellcheck (json1) | all `*.sh` | 274 | 46 -> 35 | 33 FP, 2 OPEN |
| kics v2.2.3 | 97 files (Docker, compose, CI) | 312 | 75 -> 8 (+1 split row) | 6 FP, 1 BLOCKED_EXTERNAL, 2 OPEN |
| gitleaks 8.30.1 (`--no-git`, redacted) | whole tree | 1,293 | 1,293 -> 34 | 34 FP |
| trivy 0.77.0 (fs: vuln+misconfig+secret) | whole tree | 11 vulns, 6 misconf, 0 secrets | 11 vulns -> 11 | 10 BLOCKED_EXTERNAL, 1 FP; the 6 misconfigs and 0 secrets already matched |
| gosec (latest, per module) | Go modules under `services/` | 3 | 0 (3/3 matched) | no new rule ids (no G703/G704/G705/G118/G124) appeared |
| osv-scanner 2.8.1 | lock files | 15 | 0 (15/15 already in `osv_new.json`) | - |

"Unmatched" = (rule, path) pair absent from the ledger (`new_findings.json.gz`) for the first five tools; for gitleaks, trivy,
gosec and osv I compared by (path, line) / package+advisory id myself.

## Why the unmatched findings were unmatched (cause analysis)

| Cause | Where | Count |
|---|---|---|
| (a) same statement, different rule id/tool version | ruff `S1xx/S6xx` vs ledger bandit `B1xx/B6xx`; bandit B607 on old code; hadolint DL3066 on files whose USER line is new | 486 of 527 ruff groups have ledger coverage at the same line (+-1); 4 bandit; 2 hadolint |
| (b) code the original scan did not cover | new bandit/ruff/kics queries (kics "Shared Volumes", bandit B607) and untracked files | kics 59; 4 new test files |
| (c) code changed by this programme | `telemetry-svc` config/jobs (+10 lines shifted ledger line numbers), `apps/web` and `infra/postgres` Dockerfiles, new CI/guard scripts | see rows |
| (d) genuinely new | none above low severity (4 OPEN rows) | 4 |
| (e) path/line normalisation artefact | `.github/workflows/ci.yml` (kics 487f4be7: ledger line 447, now 465; harness prefixed `Bliss-Work/` to a git-root path) | 1 |

## Method

1. Re-derived the groups from the raw files: bandit (`filename` is relative to `Bliss-Work/`), ruff (`/src/` stripped), shellcheck, hadolint
   (line-delimited arrays), kics (`../../src/` stripped), gitleaks (`/src/` stripped; 1,293 findings in 33 files), trivy, gosec
   (split on `##MODULE`), osv.
2. **Shipping proof** (reused from `SECURITY_PHASE_E_TEST_CODE_TRIAGE_2026-12-29.md`, recomputed): re-parsed all 29 Dockerfiles
   (207 non-`--from` COPY/ADD instructions, per stage) and tested every unmatched path. Result: 39 files are covered by a final-stage COPY and every
   one is production `app/` code (handled individually below); **0 test files, 0 scripts/tools files are covered**. The only other
   non-final-stage copies of test directories are `services/shared/<pkg>` (build stage); all 15 shared pyprojects use explicit
   `py-modules` and requirements reference them non-editably (0 `-e` lines; checked), so tests never reach `/opt/venv`; `rust-services/` is copied
   into the cargo build stage, which builds binaries only (`--locked -p <svc>`; Phase E proof-rust-test) and each service has a
   `Dockerfile.dockerignore` listing `**/tests`.
3. **Ledger equivalence** (ruff -> bandit): for every ruff hit I looked up ledger rows on the same path with the corresponding bandit rule (S101=B101,
   S104=B104, ... S608=B608) within +-1 line; all 6,689 matched hits are FALSE_POSITIVE_VERIFIED in the ledger (6,583 test, 106 production).
4. **Reads**: every production (final-stage) hit not matched by line was read: telemetry/task/integrations `config.py` dev-default fields vs the guard that rejects them,
   `oauth.py` endpoint kwargs, `overload.py` cancel-and-reap `pass`, billing `packages.py` set-clause keys; the 11 shipped `S101` groups
   (all `assert x is not None`) and the `outbox-chaos.py` harness asserts. S105/S106/S107: a shape scan over all 132 hit lines (no provider-prefixed or PEM
   values; 9 high-entropy-looking strings = 8 `...MUST-NOT-LEAK` canaries + 1 dotted event-type name).
5. gitleaks: value shapes only (never printed). Redacted `Secret` fields were useless, so lines were read from the files with every token >= 24 chars masked;
   a membership test of all 174 line tokens against the 83 literal secret-named values of `.env.prod`, `.env` and `docker-compose.prod.yml`
   found 0 matches; Rust hits were confirmed inside `#[cfg(test)]` modules; the 4 `Sec-WebSocket-Key` hits equal the public RFC 6455 sample nonce.

## Findings by tool

### bandit (25 groups)
- B404/B603/B607 on the new untracked `scripts/check-prod-compose-env.py` (fixed `docker compose config` argv, synthetic env, mkdtemp 0700), the CI guard
  `scripts/check-retired-domains.py` + its test (fixed `git` argv), `scripts/reset_super_admin.py` (B607 on lines whose B603/S603/S607 were already FP).
- B101/B105/B106/B603/B404 in the three new test files (`scripts/tests/test_rewrap_crypto_keys_gates.py` - the regression test for the `rewrap-crypto-keys.py`
  assert-removal; `sticky-svc/tests/test_config_failclosed.py`; `telemetry-svc/tests/test_rollup_timezone_validation.py`): test constants / pytest asserts, not shipped.
- B608 `billing-svc/.../packages.py:118`: set-clause keys come from four literals, values bound (already FP as opengrep at 117).
- B608 `telemetry-svc/app/jobs/prune.py:128` and `rollup.py:37,117`: **FIXED_TESTED**. Only `settings.rollup_timezone` is interpolated (a bind parameter is not allowed in
  `AT TIME ZONE`); this programme added a startup validator (`^[A-Za-z0-9_+\-/]{1,64}$`) in `config.py`. Same lines are FIXED_TESTED in the ledger for opengrep
  (13 regression cases + suite). Not re-run in this pass.
- B607 in doc-converter test fixtures, `da02`/`donation-archive` test tooling: PATH-resolved `soffice`/`docker`/`git`, fixed argv, not shipped.

### ruff S (527 groups, 6,783 hits)
6,503 are `S101` (pytest asserts; 342 test files; 11 shipped app files whose asserts are `is not None` narrowing, none an auth/validation gate; 1 manually run chaos script). Remaining: S105/S106/S107 (test
constants or dev defaults guarded by fail-closed validators), S108/S110/S112/S311 (test or already-FP lines), S603/S607/S608 (fixed argv / internal table names).
Four shipped-code groups had no ledger line match and were read individually (basis in each row): telemetry `config.py` (S105 x2), integrations `oauth.py:121`
(S106), task-svc `overload.py:77` (S110), billing `packages.py:118` (S608). All FALSE_POSITIVE_VERIFIED.

### hadolint (14 groups)
- DL1000 x12: hadolint was run over `rust-services/*/Dockerfile.dockerignore` (BuildKit ignore files: `*` then `!path` patterns) and failed to parse them. Tool mis-scope, no instructions to lint.
- DL3066 x2 (`infra/postgres/Dockerfile:38 USER postgres`, `apps/web/Dockerfile:171 USER nginx`): the 13 sibling Dockerfiles with this hint are already FP. Here the USER line is this
  programme's non-root fix; trivy DS-0002 no longer reports these two files (nor the toolchain image), i.e. the fix is visible in the re-scan.

### shellcheck (35 groups)
- SC2337 x31 (`producer | grep -q` under pipefail), in 25 files: producers are tiny (compose service lists, `redis-cli ping`, one printf, 2.3 KB of unit text), SIGPIPE cannot occur in practice and a misfire is
  fail-closed in every non-test case. Reliability lint, FALSE_POSITIVE_VERIFIED as a security finding. Proposed (optional) hygiene fix: `grep -q` -> `grep >/dev/null` or a `<<<` here-string.
- SC2336 (cp -r), SC2005, SC2001, SC2015 (print-only `A && echo || {...}`), SC2143: style/portability, FP.
- SC2006 x2 files: **OPEN (low)**, see below.

### kics (8 groups + 1 split row)
- `8c978947` "Shared Volumes Between Containers" (INFO, new query; 49 prod + 10 dev hits): the query fires on every named volume. I parsed both compose files and counted mounts per source: dev file, every
  volume has exactly one mounting service; prod file, 16 hits are single-service volumes, 12 are the public Postgres CA mounted `:ro`, 16 are NATS cert/config files mounted `:ro` in one cluster, 2 are `web_dist`
  (rw only in `web-builder`, `:ro` in nginx at `docker-compose.prod.yml:314`) -> FALSE_POSITIVE_VERIFIED. The 4 `media_blobs` hits are a real rw share -> separate OPEN row `...#media_blobs-rw`.
- `487f4be7` generic password x3: `.github/workflows/ci.yml` (ephemeral MinIO `minioadmin` on the CI runner; same finding as ledger row at ci.yml:447, line moved to 465); dev `docker-compose.yml`
  lines 640 (Grafana, 127.0.0.1-only, `observability` profile) and 697 (`ws-load-postgres`, isolated network, no ports); prod compose uses a required `${...:?}` variable for Grafana. `make prod-*` uses `docker-compose.prod.yml` only (Makefile lines 95, 441).
- `3e2d3b2f` `.livekit-test-override.yml:30`: LiveKit `--dev` key pair, loopback port, not referenced by Makefile/compose/CI.
- `965a08d7` apt version pins on `rust-services/docker/toolchain.Dockerfile` (10 packages): BLOCKED_EXTERNAL, same owner policy as the 26 ledger rows.
- `b03a748a` HEALTHCHECK missing on the same toolchain image (`docker run --rm` build tool): FP.
- `aa93e17f` `COPY --chown` in `apps/web/Dockerfile`: **OPEN (low)**, see below.

### gitleaks (34 groups, 1,293 hits): all FALSE_POSITIVE_VERIFIED
- 1,193 `jwt` in `rust-services/crates/bliss-auth/tests/data/python_golden.json` (one 701 KB line): 1,016 decode as JWTs; of 657 EdDSA tokens with kid k1/k2/k3, 388 verify under Ed25519 keys derived
  from `sha256(kid)` (throwaway seeds; the rest are deliberately tampered cases), iss `task-board` (dev issuer). Generated by `tests/gen_goldens.sh`; never built into an image.
- 30 `relay_golden.json` (JSON key name `key`, UUID values; 30/30 lines already in the ledger), 13 `py_migration_checksums.json` (sha256 of public SQL), 24 in two donation `.patch` files (1-char placeholders), 5 in an old Rust diff
  (PEM format strings), plus 27 single-line hits: RFC 6455 nonces, test constants in `#[cfg(test)]`/`*_test.go`/`tests/`, file-name literals (`ed25519_private.pem`), and prose in docs.
- Compared with `SECURITY_PHASE_E_SECRETS_TRIAGE_2026-12-29.md`: same classes of values; no new class, no production-corpus hit.

### trivy (11 vulns)
css-what (3 CVEs) and domutils (6): react-native-svg -> css-select ^5 pin, fix needs css-select 7 -> BLOCKED_EXTERNAL. pillow `CVE-2026-137940`: no fixed release, ImageMath not imported -> BLOCKED_EXTERNAL.
rsa `CVE-2023-49092` (= RUSTSEC-2023-0071): ledger FP basis "cargo tree -i rsa: nothing to print; lockfile-only, never compiled". Misconfigs: DS-0026 x5 and DS-0002 (caddy) all match existing `trivy-config` rows; 0 secrets.

### gosec / osv
gosec produced 3 issues (G101 `fcm.go:34`, G304 `workermetrics.go:53`, G404 `backoff.go:60`), all already FALSE_POSITIVE_VERIFIED at the same lines; none of the newer rule ids appeared. osv: 15 findings, all in `inputs/osv_new.json` (no new package).

## Real new issues (all OPEN, low, none exploitable, nothing edited)

| # | File:line | Severity | Issue | Proposed fix |
|---|---|---|---|---|
| 1 | `apps/web/Dockerfile:138,150` (kics aa93e17f) | low (defence in depth) | `COPY --chown=nginx:nginx dist` + `chown nginx version.json`, added with `USER nginx`. With nginx-owned files a compromised nginx worker could rewrite the served bundle inside the container. Neutralised in default prod by the `:ro` `web_dist` mount (compose:314); live only in image-pull mode (`WEB_DIST_TARGET`), and the nginx service has no `read_only: true`. The Rust images already took the opposite (root-owned) approach per ledger. | Remove `--chown` from the dist COPY and the `version.json` chown (keep chown only for `/var/cache/nginx` and the pid file); optionally `read_only: true` + tmpfs. |
| 2 | `docker-compose.prod.yml` ~1174 / ~1967 (kics 8c978947, split row) | low (INFO) | `media_blobs` (chat attachment blobs) is mounted rw by `messaging-svc` and, under profile `recording`, by the vendor `livekit-egress` (headless Chrome). A compromised egress could read/overwrite all attachments. Documented intent; only with `MEDIA_BACKEND=fs` + recording profile. | Dedicated recordings volume for egress (`RECORDINGS_EGRESS_ROOT`), `:ro` for messaging-svc; or `MEDIA_BACKEND=s3` and drop the mount. |
| 3 | `infra/host/nats-gateway-allowlist.sh:103,105` (SC2006) | low (functional) | Backticks inside the unquoted heredoc `cat <<NOTE` run `crossregion` and `ports:` as commands (stderr noise; words missing from the printed instructions). Fixed words only, not attacker-controlled. | Escape the backticks or use `<<'NOTE'`. |
| 4 | `scripts/gen-nats-certs.sh:142` (SC2006) | low (functional) | Same defect in `cat <<EOF`. | Same. |

Optional hygiene (not a defect): the 31 SC2337 sites; the 14 `Dockerfile.dockerignore` files should be excluded from the hadolint input list so DL1000 stops appearing.

## Known scan limitations

- **gosec is incomplete.** `gosec.json` contains markers for only 6 of the 11 Go modules (sticky-relay, shared/workermetrics, shared/internalauth, shared/backoff, region-bridge, notification-svc). The run stopped
  before `messaging-svc`, `ws-gateway`, `shared/authzver`, `shared/jwtauth`, `shared/kafkaauth` (the two largest Go modules). Three of the six scanned modules (sticky-relay, internalauth, region-bridge) returned an empty body; with `-quiet`
  that means either "no issues" or a silent failure (stderr was discarded with `2>/dev/null`; dependencies are fetched per module and may have been missing), and I cannot tell which. gosec was
  not re-run here (no Go toolchain/docker allowed). The ledger's original gosec rows (56) still stand for the unscanned modules, but they are NOT re-confirmed by this re-scan.
- **ruff** ran only `--select S`; no other lint classes. **bandit** reports `-O`-sensitive asserts only as B101 (no data-flow).
- Engines of the original scan that were **not re-run**: detect-secrets, graudit, opengrep/semgrep, checkov, trufflehog and AxeBOM-SCA. Their ledger rows are carried forward unchanged; the re-scan therefore
  cannot confirm that edits made after their run did not introduce new hits of those kinds (e.g. new `*.py` secrets that only detect-secrets would see). gitleaks (re-run) is the only secret engine here.
- **osv-scanner and trivy** report against the advisory database snapshot present at scan time; the snapshot date is not recorded in the raw output, so "0 new" means "0 new as of that snapshot".
  trivy produced a `gomod` result with 0 vulns; Cargo/pip findings depend on lock files only (no resolver run).
- **kics** has a path-normalisation quirk for git-root files (`.github/...` gets a `Bliss-Work/` prefix in `new_findings`), already handled for the one affected row.
- gitleaks used `--redact` (the `Secret` field is masked), so token values were re-read from the files; Fingerprints in the raw JSON are file:rule:line and unstable under edits.
- Many dispositions rest on line-level reading of shape (test constants), not on running the code. Test claims (telemetry validator, rewrap gate) cite earlier ledger evidence and were **not re-executed** in this pass.

## What could not be reconciled (honest statement)

1. gosec coverage for 5 modules and the empty-body ambiguity above.
2. Whether the 4 OPEN items are acceptable is an owner decision; I only established they are low severity and non-exploitable as written (#2 depends on whether the `recording` profile is enabled in production, which I did not inspect on the prod host).
3. Line numbers of ledger rows from the original scan have drifted in files edited since (e.g. telemetry `config.py`, `ci.yml`); I matched by statement, not by exact line, for those. Future ledger rebuilds should re-key those rows.
4. The `rsa` and `pillow` dispositions repeat the ledger's own basis; I re-read `Cargo.lock` but did not re-run `cargo tree`, and did not check pillow's import graph again.
5. The detect-secrets/graudit/opengrep/checkov/trufflehog populations were not re-scanned (see limitations), so total ledger coverage of the working tree after the programme's edits is established for the nine tools above only.
6. The instructions referenced a shared safety/evidence file (`scratchpad/agent_common.txt`) that did not exist at run time; I applied the safety rules stated in the task text (read-only, no docker/heavy jobs, no secret values printed, `python3 -I`).
