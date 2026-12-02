# Rust migration: status report (interim, NOT a completion report)

Status date 2026-11-28 05:50 UTC. Detail and evidence per service live in `RUST_COMPLETE_MIGRATION_AUDIT.md`; supporting reports: `RUST_MIGRATION_TEST_REPORT.md`, `RUST_MIGRATION_PARITY_REPORT.md`,
`RUST_MIGRATION_SECURITY_REPORT.md`, `RUST_MIGRATION_BLOCKERS.md`. Rules followed throughout the latest phase: no image or release builds, no commits, no pushes, no deployments; all changes local and uncommitted.

**Verdict: the migration is not complete.** Two services (messaging-svc external mail, graph-gw in the main tree) are unfinished, eight services have no differential-parity evidence, nothing has been deployed or verified in production, and load, rollback and real-provider testing have not been done.

## 1. Where each service stands

Stages: S source, C compiles, U unit tests, I real-infrastructure integration, P differential parity, D deployment configured, R running in production, V production behaviour verified. No service has V.

| Service | Legacy | S | C | U | I | P | D | R | Main gap |
|---|---|---|---|---|---|---|---|---|---|
| auth-svc | Python | yes | yes | yes | partial | no | yes* | no | no behavioural integration tests yet (agent writing them); no differential harness |
| billing-svc | Python | yes | yes | yes | yes (13/13) | no | yes* | no | differential harness not run |
| task-svc | Python | yes | yes | yes | yes (36/36) | no | yes* | no | differential harness not run; recurrence deadline rules 501 (D-T1) |
| notification-svc | Go | yes | yes | yes | yes | no | yes* | no | differential harness not run |
| messaging-svc | Go | **partial** | yes | yes | yes (33/33, core) | no | no (exception) | no | external mail ~17k Go lines: slices 1-2 of 6 in an agent worktree; Rust still refuses `EXTMAIL_ENABLED=true` (kept) |
| ws-gateway | Go | yes | yes | yes | yes (Redis) | no | overlay, opt-in | no | `healthcheck` compiled, never run in a container; singleton |
| email-worker | Python | yes | yes | yes | yes | no | yes | yes (health only) | differential not run |
| telemetry-svc | Python | yes | yes | yes | yes | no | yes | yes (health only) | differential not run |
| integrations-svc | Python | yes | yes | yes | yes | partial | yes | yes (health only) | 215 steps, 0 unexpected, **mock providers only** |
| sticky-svc | Python | yes | yes | yes | yes | partial | yes | yes (health only) | 17 pass, 1 classified difference |
| sticky-relay | Go | yes | yes | yes | yes | **yes** (26/26) | yes | yes (health only) | scripted sticky-svc, not the real one |
| doc-converter | Python | yes | yes | yes | no | no | yes | yes (health only) | its parity harness needs an image build |
| graph-gw | Node/TS | yes (worktree) | yes | yes (117) | n/a | partial | overlay unbuilt | no (Node) | not yet in the main tree; open: multipart/form-data (415), enum-literal strictness |
| region-bridge | Go | none | - | - | - | - | n/a | no | owner decision: investigate/plan only; retirement blocked on 3 checks |

`*` overlay present and in `RUST_DEFAULT_SERVICES`, uncommitted, nothing deployed. 10 services are Rust defaults on paper; production runs Rust images for six of them (health checks only); the other four run legacy images.

## 2. What was executed (exact results)

* Gates on the working tree: `fmt` (fixed one formatting drift, now clean), `check --workspace --locked --all-targets` pass, `clippy -D warnings` pass, `test --workspace` 1423 passed / 142 ignored / 1 failed, the failure being a stale migration-checksum reference (messaging 0049), now regenerated (+1 file, additive). Not re-run workspace-wide since; messaging-svc fmt/clippy re-run after a later edit pass.
* Real infrastructure (Postgres 17, Redis 7.4, Kafka 3.9, all throwaway): migration ledger on all 170 legacy files applies and matches Python checksums; RLS 13/13; crypto 13/13; Python `Cryptor` interop in both directions, 1,746 Rust-produced items verified, 0 mismatches; every service runner passes after fixing **test** defects (billing 13/13, task 36/36, messaging 33/33, telemetry, sticky, notification, email-worker, integrations, ws-gateway, shared crates). No service defect was found by these runs.
* Differential parity: sticky-relay 26/26; integrations-svc 215 steps, 210 identical, 5 registered differences (26 paths), 0 unexpected; sticky-svc 17 pass + 1 classified difference. graph-gw (agent): 265 requests x 5 configs against the real legacy Node gateway, 41 differences classified, 0 unexpected, two functional gaps listed below.
* Security (static + executed): see `RUST_MIGRATION_SECURITY_REPORT.md`: RLS, per-org crypto, SQL-injection review of all 34 dynamic-SQL sites (only constants/table lists/`$n` placeholders interpolated), legacy defects corrected. Large areas unverified (auth flows, SSRF, webhooks, rate limiting, audit logging).
* CI policy: `check-rust-first.sh` passes on the real tree; its self-test passes 11/11 (expired, missing, malformed, stale, duplicate, missing overlay, missing file). Not run on a GitHub runner.

## 3. Known behavioural differences (all classified; none is an unexplained regression so far)

| Where | Difference | Class | Sign-off |
|---|---|---|---|
| integrations-svc D-I1 | garbage connection id: legacy 500, Rust 404 | legacy defect corrected | open |
| integrations-svc D-I2 / D-I5 | `Retry-After` on 2xx; invalid Content-Length body text | expected (framework) | open |
| integrations-svc D-I4 | health/readiness while Redis down: legacy 500, Rust 200 | intentional improvement | open |
| sticky-svc / integrations D-I7 | malformed UUID claim string: legacy 500, Rust 401 | legacy defect corrected / hardening | open |
| sticky-svc `invalid_org` DIFF | integer claim: older legacy image 500 vs Rust 401; current repo HEAD returns 401 too | artifact of an old image | not re-run (needs a build) |
| messaging-svc meeting presence | Rust keeps the stale/untimed-join guard; Prod-Sid Go lacks it, the unmerged branch `meeting-reconciliation-review-2026-11-26` has it | Rust aligned with the approved branch | owner: merge the branch or not |
| graph-gw | multipart/form-data 415 (legacy parses it); enum string literal accepted outside production; V8-specific error wording; upstream error bodies capped at 1 MiB | functional gap (being closed) / regression low risk / expected / intentional hardening | open |
| Rate limiting (D-06) | different bucket model; counters not shared in a mixed fleet | expected | open |

## 4. Blocked work

* **Image builds** (all prohibited, and service-image builds on this host were denied by the permission layer): container startup/health of the Rust images for auth, billing, task, notification, ws-gateway, graph-gw; doc-converter parity; sticky-svc differential against a legacy image built from HEAD.
* **Real providers** (Google/Microsoft OAuth, IMAP/SMTP, Razorpay, AEIV, Slack, LiveKit): no credentials or sandboxes; mock/fake evidence only.
* **region-bridge retirement**: the other host (`communication.rnrtechs.com`, IPv6-only VPS) is unreachable from here; owner intent for multi-region unknown; DLQ/stream data unchecked.
* **GitHub-runner verification** of the new CI job: nothing may be pushed.
* **Host stability**: the VM was powered off by the hypervisor twice (2026-11-27 11:11 and 2026-11-28 05:10 UTC) shortly after parallel build/test load on a ballooned, swapless host. Production recovered healthy both times. A memory guard was added to `tools/dev/cargo.sh`; agents now run one at a time. Moving verification off this host is recommended (`RUST_MIGRATION_BLOCKERS.md` section E).

## 5. Work in flight (agent worktrees, all uncommitted except three pre-rule commits)

| Work | State | Notes |
|---|---|---|
| auth-svc integration tests | running (sole active agent) | ~86 tests written earlier, 14 failing in the last run (test/harness defects), 21 never compiled, flows/RBAC/donation suites unwritten |
| messaging-svc external mail | paused | slices 1-2 of 6; 3 local commits made before the no-commit rule (not pushed) |
| graph-gw follow-up | paused | 33 changed files + 1 pre-rule commit; follow-up (multipart, enum rule, frontend documents, concurrent tenants) not finished; not yet copied into the main tree |
| differential harnesses: billing+notification, task-svc, telemetry+email-worker | paused | inventories written for five services; no scenario driver has run |

## 6. Files this work changed in the main tree (uncommitted; other sessions' edits excluded)

Deployment/CI: `Makefile`, `.github/workflows/rust-services.yml`, `docker-compose.rust.d/{auth-svc,billing-svc,notification-svc,task-svc,ws-gateway}.yml` (new), `scripts/ci/check-rust-first.sh` and `.test.sh` (new), `docs/migration/rust/RUST_APPROVED_EXCEPTIONS.txt` (new).
Rust source: `ws-gateway/src/bin/ws-gateway.rs` (healthcheck), `messaging-svc/src/store/calls_sweep.rs` (no-time wrapper aligned with the approved branch), `cargo fmt -p messaging-svc` (`calls_api.rs`, `calls_sweeper.rs`, `config.rs`, `livekit.rs`, `main.rs`, `metrics.rs`).
Tests/tooling: `billing-svc/tests/postgres.rs`, `task-svc/tests/{consumer,deadlines,participants,reassign}.rs` and its runner, `telemetry-svc/tests/timeline.rs` and its runner, `messaging-svc/tests/meeting_pg.rs`, `crates/bliss-db/tests/data/py_migration_checksums.json`, `tools/dev/cargo.sh` (memory guard), `tools/dev/itest-infra.sh` (new).
Docs: `docs/deployment/rust-first.md`, `docs/migration/rust/{MIGRATION_STATUS.md, RUST_COMPLETE_MIGRATION_AUDIT.md, RUST_MIGRATION_{PARITY,TEST,SECURITY,BLOCKERS,FINAL_STATUS}_REPORT/*.md, region-bridge-retirement-evidence.md}`.
Not mine and untouched: `packages/**`, `auth-svc/src/{captcha,security,validate,service}.rs`, `routes/{auth,orgs}.rs`, `services/**`, Caddyfiles, HTML shells, `BLISSWORK_*_REPORT.md`. `donations.md` at the repo root shows as deleted since 09:57 UTC on 2026-11-27; not by this work and not restored.

## 7. Decisions needed from the owner

1. Meeting-presence guard: merge the `meeting-reconciliation-review-2026-11-26` Go branch (then Rust and Go agree), or drop the guard from Rust. Rust currently keeps it.
2. Sign-off on D-I1..D-I10, D-06, D-I7, D-T1 (table above).
3. region-bridge: confirm intent and check the other host before any retirement.
4. Whether ws-gateway joins `RUST_DEFAULT_SERVICES`.
5. Where to run the remaining verification (a separate host, or swap and a balloon floor on this VM), and permission for image builds if they must happen here.
6. Whether the pre-rule worktree commits (graph-gw 1, external mail 3) are acceptable to leave on their local branches.
7. Whether `donations.md` should be restored (`git checkout -- donations.md`).

## 8. Exact next steps

1. Let the auth-svc test agent finish; classify every failure against the Python; then resume the paused agents one at a time (graph-gw, external mail, then the three differential harnesses).
2. Copy graph-gw into the main tree (uncommitted) once its follow-up is done; re-run the workspace gates.
3. Finish external mail slices 3-6; keep the `EXTMAIL_ENABLED` refusal until all of it is implemented and validated.
4. Write differential drivers for auth, billing, task, notification, messaging, ws-gateway, telemetry, email-worker; classify every difference.
5. Design and run load/concurrency tests and a non-production rollback rehearsal on isolated infrastructure, ideally off this host.
6. Re-run the full workspace gates and update every report; only then consider a completion claim.

## 9. Update 2026-11-28 (after the owner's six decisions)

Still **not complete**. Applied since section 1-8 were written (details in `RUST_MIGRATION_BLOCKERS.md` sections F-H and `RUST_MIGRATION_DIFFERENCES_REVIEW.md`):

* `donations.md` restored (single path); local Go aligned with the reviewed meeting-reconciliation branch and a Rust concurrency regression test added: **neither has been executed yet**.
* The differences were reviewed one by one. Missing functionality is no longer treated as an acceptable difference: D-T1 (recurrence deadline rules return 501), D-I6 (Vault KEK not wired in integrations, task and telemetry although `bliss-crypto` already has it) and D-I8 (OTel export) are **remediation items, queued**. D-06 was measured against the real slowapi; the rollout now drains legacy replicas before starting Rust for rate-limited services (a short outage per service instead of a mixed fleet with double limits). That Makefile change is syntax-checked only and was never executed.
* region-bridge: not retired. This VM shows no use; the other VPS is reachable on 443 but SSH was not attempted without a username, so its processes, NATS streams and the production Kafka/DLQ remain **unchecked**; a read-only checker script is ready for the operator.
* ws-gateway: stays opt-in; the validation plan is recorded and everything that needs an image is marked blocked.
* No separate verification host exists for me to use; heavy work continues one job at a time on this VM under the memory guard.
* Work in progress: the auth-svc integration tests (single running agent). Paused: graph-gw follow-up, external mail, three differential harnesses; queue order in `RUST_MIGRATION_BLOCKERS.md` H.
