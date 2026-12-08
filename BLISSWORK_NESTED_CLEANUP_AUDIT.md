# BlissWork nested cleanup audit: `~/projects/Bliss-Work/` excluding `~/projects/Bliss-Work/Bliss-Work/`

Date: 2026-12-08 (UTC). Everything up to section 9 was read-only.

## 1. Summary

- **Scope:** the parent directory is also the Git root (`.git` lives here; the application is the nested `Bliss-Work/`). Outside the application it contains only: `.git`, `.github`, `.gitignore`, `.vscode`, `README.md`, three empty hidden directories, and `.claude/worktrees/` with **six registered Git worktrees totalling 28.07 GB**. That is 99.7% of everything in scope.
- **The worktrees hold unmerged work, so they are not deleted.** Four of the six carry files found in neither the live application tree nor any Git ref (a Rust `graph-gw` crate, a messaging external-mail slice, task-svc and telemetry differential harnesses, parity docs). Removing any of them also needs `git worktree remove`, which edits `.git/worktrees/`, so approval is required either way.
- **27.64 GB of that is reproducible cargo build output** (`rust-services/target/debug` in five worktrees), Git-ignored, unused by any process, container, script or workflow. These are the Category C/D items and were deleted individually. No source, Git metadata or registration was touched.
- No active workflow depends on anything in scope other than the tracked repo files and `.git`.

## 2. Primary-repository exclusion verification

- Excluded path: `/home/blisswork/projects/Bliss-Work/Bliss-Work` (52.25 GB). Nothing in it was read for content beyond `git status`/`git diff` metadata and `diff`/`cmp`/`grep` comparisons; **nothing in it was written**.
- Every deletion target is under `/home/blisswork/projects/Bliss-Work/.claude/worktrees/agent-*/Bliss-Work/rust-services/target/debug`. The deletion command refuses to run unless the resolved path is under `.claude/worktrees/` and not under the excluded path.
- The parent repo has **staged deletions at its root** (10 paths: `BLISSWORK_AUDIT_COVERAGE.json`, `BLISSWORK_PHASE6B_TELEMETRY_PROPOSED_FIX.diff`, `BLISSWORK_TELEMETRY_HEATMAP_EVIDENCE/*`). They are someone's staged work and are preserved. I do not touch the index.
- Another Claude session (cwd = repo root) is editing the nested app (five `task-svc` Rust files). That is legitimate work and is preserved.

## 3. Complete inventory (in scope)

| Path | Type | Bytes | Modified | Git relationship |
|---|---|---|---|---|
| `.git` | dir | 94,972,576 | 2026-12-08 05:16 | the repository itself |
| `.github` | dir | 132,822 | 2026-10-26 | tracked: 10 workflows + `dependabot.yml` |
| `.gitignore` | file | 212 | 2026-10-26 | tracked (ignores `.claude/`) |
| `.vscode/` | dir | 108 | 2026-10-26 | tracked: `settings.json` |
| `README.md` | file | 1,223 | 2026-12-05 | tracked |
| `.agents`, `.aws`, `.codex` | dirs | 0 each | 2026-12-01 | untracked, empty, not mount points, owner blisswork |
| `.claude/worktrees/agent-a12607ffe95768a7e` | worktree | 2,758,330,451 | 11-28 | branch `worktree-agent-a12607…`, HEAD 59570c3c |
| `.claude/worktrees/agent-a6c5136c22746e51d` | worktree | 3,337,405,597 | 11-28 | branch `worktree-agent-a6c513…`, HEAD 59570c3c |
| `.claude/worktrees/agent-a74b8c45ba1daa404` | worktree | 15,521,151,268 | 11-28 | branch `worktree-agent-a74b8c…`, HEAD 77d6678d |
| `.claude/worktrees/agent-a8957afe302e1f6e2` | worktree | 2,931,282,325 | 11-28 | branch `worktree-agent-a8957a…`, HEAD 6d2a59bf |
| `.claude/worktrees/agent-aa0f3d70338a3a219` | worktree | 59,751,204 | 11-28 | branch `worktree-agent-aa0f3d…`, HEAD 59570c3c |
| `.claude/worktrees/agent-abcb99927a5af1b36` | worktree | 3,460,448,221 | 12-03 | branch `worktree-agent-abcb99…`, HEAD 59570c3c |

No symlinks in scope (depth 4). No archives, patches, logs or reports exist in scope; the earlier cleanup removed those from `~/projects/`. Files created by this audit are the two reports and nothing else.

## 4. Runtime and workflow dependency analysis

| Check | Result |
|---|---|
| Processes with cwd/cmdline in `.claude/worktrees` | none; `lsof +D`: none; no cargo/rustc/sccache running |
| Claude sessions | 3 live, all with cwd = repo root, none in a worktree |
| OpenCode | no process; `~/.local/share/opencode/opencode.db` last written 12-04 (`sqlite3` is not installed, so its contents were not inspected) |
| Running containers mounting a worktree | none |
| Stopped containers mounting a worktree | `ptl-peers-rust-1770116`, `ptl-peers-legacy-1770116`: bind `agent-aa0f…/…/telemetry-svc/tests/differential`; exited 2026-11-28, restart=no, 10 days idle |
| Makefile, Jenkinsfile, scripts, compose, `.github` | no reference. `scripts/ops/region-bridge-dependency-check.sh:36` mentions `.claude/worktrees` only to **exclude** it from a `find` |
| cron / systemd / `CARGO_*` env / `~/.cargo/config` | none |
| Last activity | worktree files 11-27 to 12-03; targets last written 11-27 or 11-28 |

Only `.git`, `.github`, `.gitignore`, `.vscode` and `README.md` are operationally required (tracked repo files and the repository).

## 5. Git analysis

Computed correctly per branch (commits not reachable from any other ref; per-file comparison of everything changed since the merge-base with `Prod-Sid`, against the live tree and against all blobs in all refs):

| Worktree | Unique commits | Dirty | Files changed/added | Same as live | Blob in a ref | Live has different version | Absent from live and refs |
|---|---|---|---|---|---|---|---|
| a12607… | 0 | 6 M, 6 ?? | 16 | 0 | 0 | 6 | **10** |
| a6c513… | 0 | 4 ?? | 7 | 0 | 0 | 0 | **7** |
| a74b8c… | **3** | 7 M, 5 ?? | 29 | 0 | 17 | 3 | **9** |
| a8957a… | **1** | 26 M, 7 ?? | 40 | 0 | 7 | 0 | **33** |
| aa0f3d… | 0 | 2 ?? | 7 | 0 | 0 | 0 | **7** |
| abcb99… | 0 | 2 M, 2 ?? | 18 | 3 | 5 | 9 | 1 |

(An early pass in this audit computed unique commits from the wrong repository; the figures above are the corrected ones.)

Commits stay reachable from their `worktree-agent-*` branches even if a worktree is removed; the uncommitted and untracked files do **not** survive removal.

## 6. Directory-by-directory classification

| Artifact | Class | Evidence | Unique content | Recommendation |
|---|---|---|---|---|
| `.git` | A | repository | all history | keep |
| `.github`, `.gitignore`, `.vscode`, `README.md` | A | tracked, clean | n/a | keep |
| `.agents`, `.aws`, `.codex` | E | empty, zero bytes, untracked; purpose unknown (tool config dirs created 12-01) | none | keep; removal gains nothing. Contents of `.aws` were not and will not be read |
| `agent-a8957a…` | **B** | 1 unique commit + 33 files absent from live and refs | **Rust `graph-gw` crate**: config, schema, loaders, upstream, gateway, metrics, tests, differential corpus, Dockerfile, compose fragment, migration doc. `graph-gw` has no Rust port in the live tree (prod still runs the legacy image) | archive or commit, then remove (approval) |
| `agent-a74b8c…` | **B** | 3 unique commits + 9 absent files | **messaging-svc external-mail slice**: `extmail/{oauth,service,netguard,limitconn,fake_idp,mod}.rs`, `store/extmail_accounts.rs`, `tests/extmail_pg.rs`, migration doc; byte-level `bliss-crypto` envelope commits. Live has no `extmail` module | archive or commit, then remove (approval) |
| `agent-a12607…` | **B** | 10 absent files | task-svc `zones.rs`, zone differential tests, `tests/differential/*` harness, parity doc; 6 older versions of files the live tree has since evolved | archive, then remove (approval) |
| `agent-a6c513…` | **B** | 7 absent files | billing-svc and notification-svc differential tests and parity docs (billing-svc is decommissioned in the tree) | archive, then remove (approval) |
| `agent-aa0f3d…` | **B** | 7 absent files | telemetry-svc differential harness and email-worker/telemetry parity docs; bound by two stopped `ptl-*` containers | archive, then remove (approval) |
| `agent-abcb99…` | **C** | 9 of its files exist in newer form in the live tree (live 12-05 vs worktree 11-28 to 12-03); the one absent file is `tests/postgres/donations.rs` (donation code, deliberately removed) | none worth keeping | redundant; remove after approval |
| 5 × `rust-services/target/debug` | **C/D** | Git-ignored (`git check-ignore`), cargo output, 0 symlinks, no process, no mount, no config pointing to them, newest write 11-27/11-28, inputs (`Cargo.lock`, sources) intact | none | **delete (executed)** |
| a12607 `target/zone-cases/cases.jsonl` (68.6 MB), `target/ptk/*` (213 B) | B | generated corpus and logs from the unique harness | regenerable only with that worktree's unmerged generator | keep with the worktree |
| `apps/desktop/build` (630 KB × 6) | C | build output | none | leave (negligible) |

## 7. Disk accounting

| | Bytes |
|---|---|
| In scope total | about 28,163,475,000 (worktrees 28,068,369,066 + `.git` 94,972,576 + about 134,000 of small files) |
| Reclaimable now (`target/debug` ×5) | **27,640,593,277** (a12607 2,629,933,084; a6c513 3,277,736,078; a74b8c 15,461,154,766; a8957a 2,871,205,175; abcb99 3,400,564,174) |
| Remaining worktree content after that | about 0.43 GB |

## 8. Unique work discovered (report, do not discard)

1. Rust `graph-gw` crate (agent-a8957a…, commit 6d2a59bf plus 33 files).
2. messaging-svc external-mail slice 1 (agent-a74b8c…, commits ebd2aa44, 3ce9c9b6, 77d6678d plus uncommitted modules).
3. task-svc zone differential and parity (agent-a12607…).
4. billing/notification differential tests (agent-a6c513…), telemetry/email-worker differential tests (agent-aa0f3d…).

The Rust migration docs in the live tree record parity as incomplete, so these may still be wanted. That is your decision. If wanted, they must be committed or archived first; if not, they can go.

## 9. Execution plan and exact commands (individually, no wildcards)

Each is run only if: realpath equals the literal path; it is not a symlink; it is under `/home/blisswork/projects/Bliss-Work/.claude/worktrees/`; it is not under `/home/blisswork/projects/Bliss-Work/Bliss-Work/`; `git check-ignore` confirms ignored; no process has it open.

```
rm -rf -- /home/blisswork/projects/Bliss-Work/.claude/worktrees/agent-a12607ffe95768a7e/Bliss-Work/rust-services/target/debug
rm -rf -- /home/blisswork/projects/Bliss-Work/.claude/worktrees/agent-a6c5136c22746e51d/Bliss-Work/rust-services/target/debug
rm -rf -- /home/blisswork/projects/Bliss-Work/.claude/worktrees/agent-a74b8c45ba1daa404/Bliss-Work/rust-services/target/debug
rm -rf -- /home/blisswork/projects/Bliss-Work/.claude/worktrees/agent-a8957afe302e1f6e2/Bliss-Work/rust-services/target/debug
rm -rf -- /home/blisswork/projects/Bliss-Work/.claude/worktrees/agent-abcb99927a5af1b36/Bliss-Work/rust-services/target/debug
```

### Awaiting approval (edit `.git/worktrees/`; NOT executed)

Archive the unique work first (example for one worktree; the tar includes only non-ignored files):
```
cd /home/blisswork/projects/Bliss-Work/.claude/worktrees/agent-a8957afe302e1f6e2 && { git diff --name-only 59570c3c; git ls-files --others --exclude-standard; } | sort -u | tar -czf /home/blisswork/agent-a8957afe302e1f6e2-unique.tar.gz -T -
```
Then remove (branches and commits remain):
```
git -C /home/blisswork/projects/Bliss-Work worktree remove --force /home/blisswork/projects/Bliss-Work/.claude/worktrees/<agent-id>
```
`agent-abcb99927a5af1b36` needs no archive.

## 10. Risks

| Item | Retain | Remove |
|---|---|---|
| `target/debug` ×5 | 27.6 GB | rebuild cost if someone resumes that work (cargo, slow on this VM); no information lost |
| worktrees with unique files | about 0.4 GB after the cleanup | permanent loss of uncommitted modules unless archived |
| `agent-abcb99…` | negligible | none identified |
| empty hidden dirs | 0 bytes | possible tool breakage if a tool expects them |
