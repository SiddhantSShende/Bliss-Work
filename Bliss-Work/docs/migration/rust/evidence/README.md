# Rust migration evidence — index

*Audience: engineers, auditors and the owner. Purpose: say what each evidence directory contains, which claim it supports, where it came from, whether it can be reproduced, and where it is preserved. Added 2026-12-07 from a read-only preservation audit of the same date; every fact below was re-checked against the files and backups on that date.*

> **Read this first.** Everything here is historical. It shows what was run, on which inputs, on the dates given. It does **not** show the state of the current source tree or of production. [`../MIGRATION_STATUS.md`](../MIGRATION_STATUS.md) is the status record; this directory only holds some of its evidence.

## 1. Three kinds of evidence

| Kind | Meaning | Travels with a clone? |
|---|---|---|
| **Tracked** | Committed to git. | Yes. |
| **Git-ignored** | Excluded by `*.log` and `logs/` (`Bliss-Work/.gitignore` lines 55-56). Exists in the working tree only. | **No.** |
| **External preservation archive** | A copy kept outside the repository. | No. Fetch separately. |

## 2. Directory inventory

| Directory | Milestone and date | What it holds | Key files | Source anchor | Preservation |
|---|---|---|---|---|---|
| `phase0/` | Shared-crate integration validation, 2026-11-17/18 | Transcripts of real-infrastructure runs (Postgres 17, Redis 7, Kafka 3.9, legacy-Python interop) and the workspace gate | `auth-live-tests.txt`, `authz-live-tests.txt`, `crypto-interop.txt`, `kafka-broker-tests.txt`, `redis-live-tests.txt`, `postgres-suites*.txt`, `workspace-tests.txt`, `quality-gates.txt` | None recorded in the directory | Tracked (9 files, first committed `ccc75ab8`) |
| `2026-11-25-validation/` | Validation gate before remediation, 2026-11-25 | The corrupt hand-edited `Cargo.lock` (finding F-X-01), a source manifest of the post-gate state, and a diff from the pre-validation backup | `Cargo.lock.handedited-corrupt`, `SOURCE_SHA256_after_gate.txt`, `changes-since-pre-validation-backup.diff` | Two backup archives (section 5) | Tracked (3 files, `14801cce`) |
| `2026-11-25-remediation/` | Rust build, certification, security and test evidence, 2026-11-25 | Per-service build and certification logs, `cargo deny`/`cargo audit` output, test summaries | `build-logs/`, `cert-logs/`, `logs/`, `SOURCE_SHA256_final.txt`, `changes-this-remediation-phase.diff` | `build-logs/source-manifest.{start,end}.sha256`, `SOURCE_SHA256_final.txt` | **12 tracked** (`14801cce`) + **78 git-ignored** (section 4) |
| `doc-converter/` | Document-converter parity and benchmarks, 2026-11-17 | Golden and live parity transcripts (62 scenarios), control run, original Python suite against Rust, security check, two benchmark runs | `parity-*.txt`, `parity-*.full.txt`, `bench-run{1,2}.json`, `security-check.txt`, `environment.txt` | None (see section 6) | Tracked (11 files, `ccc75ab8`) |
| `sticky-relay/` | Sticky-relay system parity, 2026-11-18 | Legacy and Rust outputs plus a comparison report for two scenarios, `system-parity-plain` and `system-parity-outage` | `*/report.txt`, `*/{legacy,rust}/{logs.jsonl,metrics.json,records.tsv,requests.jsonl}` | None recorded | Tracked (18 files, `ccc75ab8`) |
| `integrations-svc/differential/` | Integrations-service differential run, 2026-11-20 | Recorded results of 16 scenarios and 215 steps, legacy against Rust, with mock providers | `report.json`, `summary.txt`, `{legacy,rust}.json`, `*.phases.json`, `*.exitcode` | None recorded | **10 tracked** (`ccc75ab8`) + **2 git-ignored** service logs (section 4.3) |

Related, outside this directory: `../analysis/AUDIT_SOURCE_MANIFEST.sha256` (801 hashes of the source state that was audited).

## 3. Claim-to-evidence crosswalk

Line numbers are those of `MIGRATION_STATUS.md` on 2026-12-07; the section name is given because lines drift. The evidence below **supports** each statement as a record of that day's run. It does not restate or extend it.

| Claim in `MIGRATION_STATUS.md` | Evidence under `2026-11-25-remediation/` | What the evidence shows | Check made 2026-12-07 |
|---|---|---|---|
| **l.117**, "Last known results": 1271 passed / 0 failed / 132 ignored; check, clippy and fmt pass | `logs/test-summary-default-features.txt`, `logs/test-summary-all-features.txt`; `build-logs/results.tsv` | The summaries contain the per-suite `test result` lines. `results.tsv` lists every build/check run with its exit code and duration. | Re-tallied read-only: 129 suites, 1271 passed, 0 failed, 132 ignored (default features). The all-features file shows 28 failed, matching the "28 env-blocked" wording. `results.tsv`: 54 rows, all exit 0, each with a log. The clippy and fmt runs are **not** in this directory. |
| **l.124**, "Release build and images": 12 of 12 release builds plus 4 feature-configuration builds, 16/16; static ELF checks | `cert-logs/results.tsv`, `cert-logs/*.log`, `cert-logs/binary-verification.json` | 16 independent `cargo build --release --locked` runs, and the static checks of the resulting binaries | `results.tsv`: 16 rows, all exit 0, each with a log. The text says the binaries were "built and inspected, never started". |
| **l.130**, "Supply chain": `cargo deny` exit 0, `cargo audit` exit 0, RUSTSEC-2026-0592 fixed | `logs/cargo-deny-AFTER-fixes.log`, `logs/cargo-audit-AFTER-fixes.log` (and the `-BEFORE-fixes` pair) | Post-fix `cargo deny`: advisories, bans, licences and sources ok. Post-fix `cargo audit`: no errors; only the accepted `ttf-parser` warning. The BEFORE logs show the `url` 2.5.8 finding. | Read, not re-run. The advisory database was local and dated 2026-11-24, so the results can't be reproduced as of today. |
| **l.134**, "Lockfile history": recovered lock sha256 `c704153260f0aba5...` | `logs/Cargo.lock.sha256`, `build-logs/Cargo.lock.sha256.before`, `build-logs/Cargo.lock.sha256.after` | `after` and `logs/Cargo.lock.sha256` record `c7041532...`; `before` records `b55f6fdb...` | The `fde785e2...` hash in the same paragraph is **not** recorded in this directory. |

The corrupt lock described at l.134, l.432 and l.454 is held in `2026-11-25-validation/Cargo.lock.handedited-corrupt`. The report that once cited the remediation evidence by path (`FINAL_REMEDIATION_REPORT.md`) no longer exists; its content was merged into `MIGRATION_STATUS.md`.

## 4. Git-ignored files and their preservation

### 4.1 The 78 files under `2026-11-25-remediation/`

Excluded by `*.log` (70 files in `build-logs/` and `cert-logs/`) and `logs/` (8 files). Total **2,901,727 bytes**. They are in no git object, no other worktree and none of the host's other archives.

| Item | Value |
|---|---|
| Archive | `/home/blisswork/backups/rust-remediation-evidence-2026-11-25/blisswork-rust-remediation-evidence-2026-11-25.tar.gz` |
| Archive size / sha256 | 234,047 bytes / `a6a5b5ad5786e448a20fb36d86bd56cd5204fd1a8112166fb5f8711d098cfb5c` |
| Archive checksum file | `…tar.gz.sha256` (same directory) |
| Manifests (78 entries each) | `…manifest.tsv` (sha256, size, path) and `…manifest.sha256` (`sha256sum -c` format) |
| Verification | Listed, extracted and compared; all 78 contents match the manifest and the originals |
| Storage | `/dev/sda1`, ext4, physical disk `sda`, the same disk as the repository |

**This is same-disk protection only.** It guards against deleting or overwriting the working-tree files. It does **not** guard against loss of the disk or the host. No off-host copy exists yet.

To verify or restore (run from a scratch directory, **not** from inside the repository):

```
cd /home/blisswork/backups/rust-remediation-evidence-2026-11-25
sha256sum -c blisswork-rust-remediation-evidence-2026-11-25.tar.gz.sha256
mkdir /tmp/evidence-check && tar -xzf blisswork-rust-remediation-evidence-2026-11-25.tar.gz -C /tmp/evidence-check
(cd /tmp/evidence-check && sha256sum -c /home/blisswork/backups/rust-remediation-evidence-2026-11-25/blisswork-rust-remediation-evidence-2026-11-25.manifest.sha256)
```

Archive paths start with `Bliss-Work/docs/migration/rust/evidence/2026-11-25-remediation/`, so extracting at the repository root restores them in place.

### 4.2 Existing source archives (checksum sidecars added 2026-12-07)

Neither had a checksum when created. The sidecar proves integrity from 2026-12-07 onward, not since creation.

| Archive in `/home/blisswork/backups/` | sha256 | Matches |
|---|---|---|
| `rust-migration-wc-pre-validation-20261125T065805Z.tar.gz` | `16eb944c18b15e6a8e73ec851f503e6002f461e882fe2c5ddebdb6be65aea49a` | `../analysis/AUDIT_SOURCE_MANIFEST.sha256`, 801 of 801 entries |
| `rust-migration-wc-pre-remediation-20261125T073630Z.tar.gz` | `ceee8084ee847aec0528e93695657ea8aec8dd8294fd0d1e17b61c825a890fbb` | `2026-11-25-validation/SOURCE_SHA256_after_gate.txt`, 499 of 499 entries |

### 4.3 Two further ignored files, not part of the 78-file archive

`integrations-svc/differential/legacy.service.log` (sha256 `880ee59c2111ed42978ca2e192c5da70b030a48c237a99d54a3b6fa19dfcfc9b`) and `rust.service.log` (`d2b69fceab7e0e81eefd7a99b64252e8598c33ee309513d2f8ef1cf70d40a813`). Byte-identical copies are in four archives in `/home/blisswork/backups/` and `/home/blisswork/handoff/` (same disk).

## 5. Provenance and reproducibility

| Group | Producer | Source revision or manifest | Exact reproduction possible? | Original source state available? |
|---|---|---|---|---|
| `phase0/` | `crates/bliss-{auth,authz}/tests/run-live-tests.sh`, `bliss-kafka/tests/run-broker-tests.sh`, `bliss-db/tests/run-db-tests.sh`, `bliss-redis/tests/run-redis-tests.sh`, plus a crypto interop run against the legacy auth-svc image | None recorded | **No.** The scripts exist, but they need container images and throwaway Postgres, Redis and Kafka, and nothing ties the transcripts to a source revision. Not re-run. | No manifest or revision recorded |
| `2026-11-25-validation/` | Backup diff and manifest generated during the validation gate | Pre-validation tarball and `AUDIT_SOURCE_MANIFEST.sha256`; post-gate tarball and `SOURCE_SHA256_after_gate.txt` | **Content yes, bytes no.** The diff can be recomputed from the two archives, but its headers hold absolute scratch paths of a removed session, so it would not be byte-identical. Not attempted. | **Yes** (both archives, same disk) |
| `2026-11-25-remediation/` | `cert-logs/cert.sh` and `verify.py` (hard-coded paths to `/home/blisswork/work/rust-migration-wc`, which no longer exists); the build-log driver script was not saved; `logs/test-stats.py` | Start and end source manifests; `SOURCE_SHA256_final.txt` | **No.** Final source state is in neither archive (101 entries of `SOURCE_SHA256_final.txt` differ from today's tree); the `b55f6fdb…` lock behind `build-logs/00-metadata.log` is not in git or either archive; `cargo audit` and `cargo deny` used an advisory database dated 2026-11-24. | **Partly.** The `c7041532…` lock is in git history. The final tree is not available as a snapshot. |
| `doc-converter/` | `rust-services/doc-converter/tests/parity` with `tools/parity-runner`; `environment.txt` was captured on the production host in isolated containers | None. `MIGRATION_STATUS.md` (l.35, l.384) records that the run was not tied to a revision hash and that the harness always builds images. | **No** | No |
| `sticky-relay/` | `rust-services/sticky-relay/tests/parity/run-system-parity.sh`, which writes to `rust-services/.parity-out` (git-ignored); these files are copies | None recorded | **No.** Needs both images and a Kafka broker. A later re-run on 2026-11-27 is recorded in `MIGRATION_STATUS.md`; its outputs are **not** stored here. | No |
| `integrations-svc/differential/` | `rust-services/integrations-svc/tests/differential/run-differential.sh` (writes to `$DIFF_OUT`) | None recorded | **No.** Needs both images plus Postgres, Redis and Kafka; service logs are non-deterministic. | No |

Result snapshots as recorded (not re-run): sticky-relay `system-parity-plain/report.txt` 26 PASS / 0 FAIL, `system-parity-outage/report.txt` 9 PASS / 0 FAIL; integrations differential `summary.txt` 16 scenarios, 215 steps, 210 identical, 26 accepted differences, 0 unexpected; doc-converter parity 62 scenarios, 62 passed (3 with accepted differences).
