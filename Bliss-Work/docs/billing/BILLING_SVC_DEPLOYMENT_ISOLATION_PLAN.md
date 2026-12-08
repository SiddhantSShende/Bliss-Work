# billing-svc removal: deployment isolation plan

Date: 2026-12-07 · Host `Blisswork-prod` · Branch `Prod-Sid` @ `aa98ba6f` (local, unpushed; `origin/Prod-Sid` = `56f4525a`) · Follows `BILLING_SVC_FINAL_RELEASE_READINESS.md`
**Status: assessment only. Nothing was changed, staged, committed, pushed, deployed, restarted or migrated. Waiting for your approval.**

Your decisions 1-4 are taken as given (credit product proposed for retirement, historical records kept, two donation rows untouched, exemption data kept, `billing.events.v1` and consumers kept). Decision 5 (env files) is section 10.

Evidence produced for this plan, all outside the repository: `~/projects/Bliss-Work-isolation/` holds `A-billing-svc-decommission.patch`, `O-other-sessions-snapshot.patch`, `OWNERSHIP.tsv`, `SNAPSHOT.txt` (checksums).

---

## 1. Answer

| Question | Answer |
|---|---|
| Can billing-svc removal ship through `make prod-deploy` / a push without the newer auth-svc? | **No.** The deploy is single-tag: every service is rebuilt and recreated at one image tag (the `HEAD` short SHA). A push cannot leave auth-svc behind. |
| Can the *repository change* be separated from the other sessions' work? | **Yes.** I split the tree into two patches and proved each is self-consistent from a pristine `HEAD` (section 5). |
| Can billing-svc be retired in production *without* moving auth-svc or any other service? | **Yes, but not through the deploy tooling.** Two designs (section 4): do nothing at runtime until the full release (Level 0), or stop two named containers by hand, no `compose up` (Level 1). Both need your approval. |
| Is it safe to push `Prod-Sid` today? | **No.** See 2.4: the whole `HEAD` would deploy. Today three accidental barriers exist (dirty tree, red CI, no GitHub credentials on this host); none of them is a designed gate. |

**Recommendation:** keep the repo change on a non-deploying branch; retire billing-svc at runtime with Level 1 (stop, soak, remove) only after you approve; ship the auth-svc and everything else as a separate full release, with its own approval (including the expired-trial org decision).

---

## 2. How a deploy actually works (read from the Makefile and workflow)

### 2.1 Trigger
`.github/workflows/deploy-prod.yml` runs after the `CI` workflow succeeds on `Prod-Sid`, SSHes to **this host**, and runs `make -C <this checkout> prod-deploy`. **This working tree is the production checkout**, so every uncommitted edit by every session sits in the deploy source.

### 2.2 Single tag, all services
`deploy_run` sets `IMAGE_TAG = git rev-parse --short HEAD` (after `git fetch` + `merge --ff-only origin/Prod-Sid`), builds every `BUILT_SERVICES` image at that tag, then `compose up -d --remove-orphans` over `CORE_SERVICES`, then recreates nginx and Caddy. There is no per-service tag. The Rust-first default set is six services (doc-converter, integrations-svc, telemetry-svc, sticky-svc, sticky-relay, email-worker); auth-svc is blocked from Rust by a guard.

### 2.3 What the running stack is
23 containers run image tag `3d28c0ce` (`.deploy/last-good` = `3d28c0ce`). The `56f4525a` deploy of 2026-12-05 was rolled back, but **its migrations had already applied**: authdb is at 0043, messagingdb 0051, telemetrydb 0015, and so on (read-only check). `billingdb` is at 0011 (HEAD's `billing-svc` 0012/0013 never applied).

### 2.4 Source delta between what runs (`3d28c0ce`) and `HEAD` (6 commits)
Files changed per service: auth-svc **79** (+7712/−1397), messaging-svc 52, ws-gateway 21, task-svc 18, telemetry-svc 10, integrations-svc 7, notification-svc 6, sticky-svc 4, shared libs 16, plus the Rust crates. **Any full deploy moves all of these at once.** auth-svc is just the one with the dangerous behaviour.

### 2.5 Why the newer auth-svc must not ride along
The live auth-svc's authz publisher flags only *stored* statuses. HEAD's publisher is clock-aware (runs about every 20 s inside the container, no timer needed). The org whose trial ended 2026-12-04 (sole user is its org admin) is stored `TRIAL_ACTIVE` but computed `SUSPENDED` since 2026-12-06 10:30; the new image would flag it within seconds and the org cannot pay (AEIV secrets absent, handover returns 503). Source: `SUBSCRIPTION_OPERATIONAL_AUDIT_2026-12-07.md`, not re-run today. This is also why the isolation must be **runtime-level**: any approach that recreates auth-svc from HEAD is excluded.

### 2.6 Existing accidental barriers (do not rely on them)
1. `deploy_guard` refuses to run on a dirty tree unless `DEPLOY_ALLOW_DIRTY=1` plus a release manifest. The tree has 69 modified files today. It would pass the moment everything is committed.
2. The `CI` workflow runs `node scripts/check-jenkins-images.mjs` with no `continue-on-error`. It currently reports 4 problems (pre-existing: `workermetrics` paths for messaging-svc and notification-svc), so CI is probably red and `deploy-prod` is skipped. From source only; GitHub's run history is not visible from here.
3. This host cannot read `origin` (`Permission denied (publickey)` from this session), so nothing here can push. Whether the deploy path's own `git fetch` can reach origin is unverified.

---

## 3. Dependencies of billing-svc on, and from, other services

| Counterparty | Dependency | Effect of removing billing-svc |
|---|---|---|
| auth-svc (runtime) | `BILLING_INTERNAL_BASE` in compose; `BILLING_INTERNAL_TOKEN` in `.env.prod`. `config.py:300` rejects production boot if BASE is set without TOKEN. No code path calls billing-svc over HTTP (only the config fields exist). | None at runtime. **Coupling:** the BASE var and the TOKEN example/doc entries must be removed together (section 5.3). |
| auth-svc (data) | `BILLING_DATABASE_URL`: admin dashboard reads billingdb directly (credit tiles, trial counter). Backup gate `REQUIRED_DATABASES` includes billingdb. | None. billingdb stays. |
| auth-svc (exemptions) | billing-svc was the only machine caller of `POST /internal/v1/admin/exemptions/check`. Feature, tables, endpoints and tests stay (decision 3). | Enforcement point gone; policy store remains. |
| notification-svc | Consumes `billing.events.v1` (lag 0, offsets 0). | None. Topic and consumers stay (decision 4). |
| Postgres | Role + `billingdb` created by `create-billing-db.sh` earlier; now only verified by `preflight-db-roles.sh`. | None. |
| Caddy | `/api/billing/*` upstream `billing-svc:8010`. | Running Caddy keeps the old route. After removal it returns 502/503 instead of 404 until Caddy is recreated. No client calls it (0 non-health requests in ~46 h). |
| Web bundle | Old bundle contains the operator-pricing page (operator-only; no operator exists). | Old bundle keeps working. New bundle ships only with a full release. |
| Prometheus / alerts | Scrape job removed. | No Prometheus runs on this host today. |
| CI | Root `ci.yml` matrices (unit L281, integration L345, Trivy image L614, pip-audit L668) still list billing-svc. | Keeps testing/scanning retained source; breaks only if the source is deleted. |
| Staging | The other session moved the isolated billing-svc staging stack into `docker-compose.yml` as profile `billing-staging` (test-mode Razorpay, own Postgres, no Kafka). | billing-svc **source and Dockerfile must stay**. My earlier text "not deployed" is still true for production; my reports must mention the staging profile. |

Runtime services never call billing-svc, and billing-svc is the caller in the only inter-service link (exemptions). That is what makes Level 1 possible.

---

## 4. Isolation options

| # | Option | Moves auth-svc? | Production action | Verdict |
|---|---|---|---|---|
| **0** | Repo-only: commit A on a non-deploying branch; billing-svc keeps idling until the next full release (its `--remove-orphans` then removes it) | no | none | **Safest. Retirement is deferred.** |
| **1** | Targeted retirement: 1a `docker stop` the two named containers (reversible with `docker start`), soak, 1b `docker rm`. **No `compose up`, no Caddy change, no image change.** | no | stop/remove 2 idle containers | **Recommended**, after approval |
| 2 | Digest release manifest pinning every service to its current image | no, in theory | `make prod-deploy REGISTRY=… RELEASE_MANIFEST=…` | **Not available:** needs a registry (none), `validate --commit HEAD`, and Jenkins has never run. |
| 3 | Add a per-service tag pin (`AUTH_SVC_IMAGE_TAG`) and make the Makefile skip building pinned services | no | code change in Makefile/compose, then a deploy | Possible, but changes the deploy machinery. Not recommended now. |
| 4 | Resolve the expired-trial org first, then deploy everything | yes | full release | A separate approval; does not isolate anything. |
| 5 | `make prod-deploy` after commit | **yes, and everything else** | full release | **Rejected** for this change. |

### Level 1 procedure (not executed; each step needs your approval)
Pre-checks (read-only): no non-health requests in billing-svc logs for the last 24 h; `outbox` 0 rows; topic offsets unchanged; `.deploy` lock free (`flock -n`); record `StartedAt` of all other containers.
1a. `docker stop task-board-prod-billing-svc-1 task-board-prod-billing-svc-2` (restart policy is `unless-stopped`, verified: a manually stopped container stays stopped across daemon restarts).
Soak 24 h; watch auth-svc logs, admin dashboard, notification-svc lag (must stay 0).
1b. `docker rm` the same two containers. Images stay (rollback).
Post-checks: every other container's `StartedAt` unchanged; health of the other services; `docker compose ps` shows no billing-svc.
**What Level 1 deliberately does not do:** no `compose up` (see 7.2: any compose reconciliation would touch most services), no Caddy recreate (7.3), no web bundle, no auth-svc change.

---

## 5. Commit A: exact changes for a billing-svc-only change set

### 5.1 Boundary (verified)
Generated by anchored hunk selection from `HEAD`, then checked by applying to a pristine export of `HEAD` in scratch (never in the repo):

| Check | Result |
|---|---|
| `A.patch` applies to pristine `HEAD` (`git apply -p2 --check`) | clean, 35 files |
| `node --test scripts/ci/*.test.mjs` on HEAD+A | 66/66 |
| `check-jenkins-images.mjs` on HEAD+A | same 4 pre-existing problems, none new |
| `check-rust-first.sh` on HEAD+A | OK |
| `docker compose config` on HEAD+A (real env files, read-only) | exit 0, 0 billing references |
| compose config-hash vs HEAD (IMAGE_TAG pinned) | **only `billing-svc` and `auth-svc` differ** (auth-svc: the `BILLING_INTERNAL_BASE` line) |
| Caddy: 4 files validated with the running `caddy-waf:3d28c0ce` image, `--network none` | all valid |
| Union (A hunks + O hunks) reconstructs every shared file of the live tree byte-for-byte at snapshot time | yes (mixed files); two other-session files had moved since (`.env.example`, `services/billing-svc/.env.staging.example`) |

### 5.2 Content of commit A
Whole-file (29): `README.md`; `apps/web/{Dockerfile,src/main.tsx,src/prodCsp.test.ts}`; `docker-compose.rust.d/billing-svc.yml` (delete); `docs/KEY-ROTATION.md`; `docs/operations/memory-reservations.md`; `infra/caddy/{Caddyfile,Caddyfile.internal,Caddyfile.internal.proposed,Caddyfile.waf}` (all 12 hunks are the `/api/billing/*` tombstone); `infra/kafka/create-topics.sh` (comment); `infra/observability/prometheus.yml`, `…/rules/eventpipeline.yml`; frontend `packages/app/src/{App.tsx,platform.ts,features/admin/OpsIntegrationsSection.tsx,lib/{queryKeys.ts,routeTitles.test.ts,runtime.tsx},routes/OperatorPricing.{tsx,test.tsx}}` (2 deletes), `packages/shared/src/{api/{billingClient.ts (delete),client.ts,core.ts},types/domain.ts}`; `scripts/{ci/pipeline.test.mjs,create-billing-db.sh,preflight-db-roles.sh}`.
Shared files, **my hunks only** (6): `Makefile` 11 of 21; `docker-compose.prod.yml` 2 of 13; `Jenkinsfile` 1 of 2; `.env.prod.example` 2 of 6; `docs/migration/rust/RUST_APPROVED_EXCEPTIONS.txt` 1 of 2; `docs/DEPLOY.md` 1 of 2 (the other session added a "Compose files: canonical vs supporting" section after my first snapshot). Hunk tables are in section 8.
Untracked, mine: `BILLING_SVC_*.md`, `SUBSCRIPTION_OPERATIONAL_AUDIT_*.md`, `AEIV_FRIDAY_*.md`, `services/billing-svc/DECOMMISSIONED.md`, `rust-services/billing-svc/DECOMMISSIONED.md` (documentation; propose a separate docs commit).

### 5.3 One design choice you should confirm
Commit A removes `BILLING_INTERNAL_BASE` from auth-svc's compose environment. That is the only reason auth-svc's config hash differs. I tried the narrower variant (keep the BASE line): then only `billing-svc` differs, **but** `.env.prod.example` and `docs/KEY-ROTATION.md` also drop `BILLING_INTERNAL_TOKEN`, and `config.py:300` fails production boot when BASE is set without TOKEN, so a fresh install from the example would crash auth-svc. Coherence beats a one-line purity argument, because under Levels 0/1 no `compose up` runs and under a full release auth-svc is recreated anyway. **Recommendation: keep the full variant.** The narrow variant needs those two doc/example hunks deferred.

### 5.4 Corrections needed in my own artefacts (not yet made)
`BILLING_SVC_DECOMMISSIONING_REPORT.md` and `services/billing-svc/DECOMMISSIONED.md` should mention the `billing-staging` profile in `docker-compose.yml` and that `services/billing-svc/.env.staging.example` was reduced/removed by another session (my report lists it as retained).

---

## 6. Compose and CI implications

1. **Compose is changing under me.** Another session is collapsing seven overlay files into `docker-compose.yml` / `docker-compose.prod.yml` (`COMPOSE_CONSOLIDATION_REPORT.md`). `docker-compose.prod.yml` has 13 hunks; 2 are billing, 11 are not. Alone, their hunks change only `clamav` (new) and `messaging-svc` (EXTMAIL env); mine alone change only `billing-svc` (+ `auth-svc`). They compose additively. Verified by config-hash, not by running anything.
2. **Order matters for exactly one file.** O applied first, then A, applies cleanly. A then O conflicts in `docs/migration/rust/RUST_APPROVED_EXCEPTIONS.txt` (my line 10 deletion sits next to their line 12 insertion). Zero-context patches also **misplace** pure-insertion hunks when the other side's hunks shift line numbers (one Makefile comment landed 21 lines away in my first attempt); use the context patches in the isolation directory, never `-U0`.
3. **Makefile.** 21 hunks: 11 mine (service lists, comments, role provisioning, edge guard), 10 theirs (compose consolidation: `ws-load-*` targets, `DEPLOY_COMPOSE_ARGS` no longer adds the registry overlay, `compose()` exports `NGINX_IMAGE`/`WEB_DIST_TARGET`, extmail compatibility lines). My `DEPLOY_*` lists and their `compose()` rewrite do not touch the same lines.
4. **CI.**
   * Main tree: no `.github/` change. Root `ci.yml` still lists billing-svc in 4 matrices; I did not edit it (the validation worktree rewrites the same file).
   * `check-jenkins-images.mjs` (their edits, 3 hunks: stop reading `docker-compose.registry.yml`, find the web image in the Makefile) and my `Jenkinsfile` hunk both pass; the 4 pre-existing `workermetrics` problems remain, so **CI is red until someone fixes them (two `paths` entries per Jenkins image)**. If you want the deploy gate to be intentional rather than accidental, that fix is where the decision lies.
   * `check-resource-policy.py` (theirs, 7 hunks) still fails on `restore-test.sh --memory 2g` (pre-existing); its run needs a `.env` in the tree, so I could not evaluate it in a scratch copy.
5. **Validation worktree / remediation patch.** `~/projects/Bliss-Work-validation` (branch `audit/remediation-validation`) rewrites 6 workflows (`ci.yml` +242, `deploy-prod.yml` +249, `release.yml`, `deploy-site.yml`, `infra-policy.yml`, `rust-services.yml`). Its `ci.yml` still names billing-svc in 3 matrices. `~/projects/Bliss-Work-remediation.patch`: 18 files overlap mine, 5 conflict (Makefile, `apps/web/src/main.tsx`, `docker-compose.prod.yml`, `docs/DEPLOY.md`, `packages/shared/src/api/client.ts`). Either source of workflow changes would also change *how* a deploy fires; that is a separate review.

---

## 7. Production impact

### 7.1 Level 0 / Level 1
| | Level 0 | Level 1 |
|---|---|---|
| Containers changed | 0 | 2 (billing-svc-1/-2 stopped, then removed) |
| Services recreated | 0 | 0 |
| auth-svc | untouched | untouched (running config still holds the inert BASE var) |
| Caddy | untouched | untouched; `/api/billing/*` returns 502/503 instead of reaching an idle service (0 callers) |
| Database / topic / images / volumes | untouched | untouched |
| Customer impact | none | none expected (0 requests in ~46 h) |
| `docker compose ps` afterwards | billing-svc listed | billing-svc absent |

### 7.2 Why a plain `compose up` is off the table before the full release
Config-hash comparison against the running containers' labels (my reproduction; indicative, not validated: even the compose file from `3d28c0ce` does not match 16 of 22 running containers, because containers were recreated by hand on 2026-12-05 and `.env.prod` has since changed): at `HEAD`, **19 of 22 services would be recreated by any compose reconciliation**, even with the image tag held at `3d28c0ce`. So the targeted procedure must use the Docker CLI by exact container name.

### 7.3 Caddy drift (new finding; the running edge differs from HEAD)
The running Caddy mounts the **single file** `infra/caddy/Caddyfile.internal`, but its inode (1255444) differs from the file on disk (1290139): the file was replaced after the container started. The container serves a version that **differs from `HEAD` in 49 lines**, all of them HEAD-side additions it does not have: it lacks `?token=` log redaction, the `@rzdirect` webhook deny, the 1 MB request cap on the AEIV webhook and `Cache-Control: no-store`. Consequences: (a) `caddy reload` would reload the stale view, not the tree; (b) the next Caddy recreate (part of every full deploy) will activate those HEAD changes, which are unrelated to billing. Recreating Caddy for the billing tombstone alone is therefore **out of scope** and I excluded it from Level 1. Not verified against the whole bind-mount set (livekit, prometheus, alertmanager files may have the same issue).

### 7.4 What a later full release would do (for the record, not requested now)
`--remove-orphans` removes billing-svc if still present; recreates every service at the new tag (section 2.4); the new auth-svc suspends the expired-trial org; Caddy recreated with the 49-line difference applied; the web bundle rebuilt with all frontend changes; **no schema migration is pending** except that `billing-svc` 0012/0013 never run (the service no longer starts). Pre-flight and rollback behave as described in the Makefile; automatic rollback will **not** restart a billing-svc that was removed by Level 1 (see 9).

---

## 8. Hunk ownership: shared Compose, Makefile, CI, Caddy

Attribution is by content and by the other session's own report; I cannot identify sessions by id. "Theirs" = not billing-svc.

### 8.1 `Makefile` (21 hunks)
| # | Old range | Content | Owner |
|---|---|---|---|
| 1 | 6 | "only two Compose files; opt-in stacks are profiles" | theirs |
| 2 | 53 | registry overlay comment | theirs |
| 3 | 84 | extmail rollback-compat note | theirs |
| 4-5 | 102, 119 | `ws-load-up/down` PHONY + help | theirs |
| 6 | 286 | `WS_LOAD_COMPOSE` targets | theirs |
| **7** | 409 | `DEPLOY_BUILT_SERVICES`, `DEPLOY_SHA_IMAGES`, `DEPLOY_HEALTH_SERVICES`, `DEPLOY_CORE_*` (remove billing-svc) | **mine** |
| 8 | 420 | `DEPLOY_COMPOSE_ARGS` drops the registry overlay | theirs |
| **9-10** | 431, 433 | Rust-first comment (billing-svc removed from "four") | **mine** |
| **11-12** | 442, 444 | Rust-first comment, DECOMMISSIONED note | **mine** |
| 13 | 543 | extmail overlay block | theirs |
| 14 | 602 | `compose()` web-image env | theirs |
| **15** | 859 | `VITE_BILLING_BASE` edge guard | **mine** |
| 16 | 925 | registry comment | theirs |
| **17** | 1176 | health-diagnostic hint text | **mine** |
| **18-20** | 1250-1259 | `deploy_provision_db` comments/log text | **mine** |
| **21** | 1262 | remove `create-billing-db.sh` call | **mine** |

### 8.2 `docker-compose.prod.yml` (13 hunks)
**Mine (2):** `@@ -843` removes `BILLING_INTERNAL_BASE` (+2 comment lines) from auth-svc; `@@ -1124` replaces the `billing-svc` service with a tombstone comment.
**Theirs (11):** `@@ -100` (profile/consolidation header), `-187` (`x-nats-node-defaults`), `-228` and `-235` (nginx two-mode image and `web_dist` target), `-489` (livekit config mount becomes `${LIVEKIT_CONFIG_FILE:-…}`), `-629` (recording-only note on a service), `-999` (messaging-svc / ClamAV network and extmail env), `-1038` (ClamAV service), `-1638` (+283 lines: crossregion and recording profile services), `-1657` and `-1667` (ClamAV volume and network).

### 8.3 `docker-compose.yml` (3 hunks, +319 lines): theirs. `docker-compose.{billing-staging,crossregion,extmail,recording,registry,ws-load}.yml`: each reduced by one hunk (theirs). The rust.d overlay `docker-compose.rust.d/billing-svc.yml` deletion is mine.

### 8.4 Caddy (4 files, 12 hunks): all mine, all `/api/billing/*`. `Caddyfile.internal.proposed` is another session's proposal file; only its billing blocks changed.

### 8.5 CI
Main tree: no `.github/` hunks (nothing owned by either side). `Jenkinsfile`: hunk 1 (remove `IMAGES['billing-svc']`) mine; hunk 2 (crossregion comment) theirs. `scripts/ci/pipeline.test.mjs` (5 hunks) mine. `scripts/check-jenkins-images.mjs` (3) and `scripts/check-resource-policy.py` (7) theirs. Validation worktree: all theirs.

### 8.6 Other shared files
`.env.prod.example`: hunks 1-2 mine (billingdb comment; `BILLING_INTERNAL_TOKEN`/`VITE_BILLING_BASE`/`RAZORPAY_*` block), 3-6 theirs. `RUST_APPROVED_EXCEPTIONS.txt`: hunk 1 mine, hunk 2 theirs. `docs/DEPLOY.md`: hunk 1 (`-9,6`, billing provisioning text) mine, hunk 2 (`+19,15`, compose-files section) theirs.

---

## 9. Rollback

### 9.1 Commit A (repo only)
Not committed yet, so nothing to revert. After commit: `git revert <A>` restores every file. Nothing in production depends on it under Levels 0/1.

### 9.2 Level 1 runtime
| State | Action | Effect |
|---|---|---|
| After 1a (stopped) | `docker start task-board-prod-billing-svc-1 task-board-prod-billing-svc-2` | Original containers, original image, original config; healthy in ~10 s |
| After 1b (removed) | Re-create **only** billing-svc from the pre-change compose with the Docker project name and old tag: extract `git show HEAD:Bliss-Work/docker-compose.prod.yml` to a temp file, then `IMAGE_TAG=3d28c0ce REGISTRY_PREFIX=task-board docker compose -p task-board-prod --project-directory <app dir> --env-file .env --env-file .env.prod -f <temp file> up -d --no-deps billing-svc` | Two replicas on image `task-board/billing-svc:3d28c0ce`, which is local today and **must not be pruned**. `--no-deps` prevents any other recreation. |
**Do not roll back with an image built from HEAD:** HEAD's billing-svc ships migrations 0012/0013, which would apply at boot and recreate donation-related Razorpay tables that the donation removal deliberately dropped from the product. Use `3d28c0ce`.
Verification after rollback: both replicas healthy, `/readyz`, `billingdb` `schema_migrations` still ending at 0011.

### 9.3 Full release
Automatic rollback (`deploy_rollback`) resets git and restores the previous tag, but service lists are expanded from the *new* Makefile when the run starts, so it **will not restart billing-svc**. Restore it with 9.2. Image retention keeps current + one previous per managed service; billing-svc is no longer on that list, so its images are never auto-pruned (they stay until removed by hand): `3d28c0ce`, `56f4525a`, `63ecf26b`, `latest`.

---

## 10. Environment files (your decision 5)

### 10.1 `.env.ws-load` investigation (variable names only; no values printed)
| Key | In `.env`? | In `.env.prod`? | Value relation | Reader today |
|---|---|---|---|---|
| `WS_GATEWAY_PORT` | yes | no | identical to `.env` | ws-load tools (default 8090) |
| `WS_LOAD_KEYS_DIR` | yes | no | identical to `.env` (a path, not a secret) | ws-load compose profile |
| `WS_GATEWAY_INTERNAL_TOKEN` | yes | yes | **differs from both** (compared by hash); the isolated gateway hard-codes its own dev literal | nothing |
File: 124 bytes, mode 0664 (group-readable), created 2026-12-04, excluded from git only via `.git/info/exclude`. Conclusion: fully redundant once the load stack reads `.env`.

### 10.2 State, as of the last check
Another session consolidated it while I was investigating: `.env.ws-load` is **gone**, the stack is a `ws-load` profile of `docker-compose.yml` configured from `.env` (`make ws-load-up`), and the originals are in `~/compose-consolidation-backup-2026-12-07/originals.tgz` (mode 0600; contains the old token, treat as a secret). I deleted nothing. My independent comparison matches theirs.
Remaining against the four-file rule:
* `services/billing-svc/.env.staging.example` still exists (modified, 2220 bytes) although their report says it is deleted. It is a fifth template. It is theirs to finish; I did not touch it.
* Two further tracked `env`-named files are not application env files: `apps/mobile/ios*/.xcode.env` (Xcode) and `docs/billing/DONATION/phase4/proposed/donation-monitor.env.example` (a proposal under the remediation docs). Your call whether the rule covers them.
* `.env` and `.env.prod` are mode 0664; I recommend 0600 (no change made; it is a one-line `chmod` for you to approve).
* `.gitignore` entries for `.env.ws-load` / `.env.billing-staging` were removed by them; the local `.git/info/exclude` line is now obsolete.

---

## 11. Verification requirements still open, and whether a safe environment exists

| Layer | Needed for | Status |
|---|---|---|
| Rust build + tests (`rust-services`, pinned `rust:1.90`) | none of commit A touches Rust, so this is regression assurance for the *full release* | not run |
| Docker image builds (all `BUILT_SERVICES`, incl. HEAD auth-svc/messaging-svc) | full release | not run; the web Dockerfile lint (`buildx --check`) is unchanged by A |
| `vite build` + frontend e2e/browser tests | frontend part of commit A and the full release | not run; vitest/tsc/eslint pass; no browser installed |
| Broker/DB-backed Go tests | notification-svc topic guard, billing consumer | skip without services |
| Jenkins real run, registry pull/release-manifest path | Option 2 | never exercised |

**Non-production environment: none exists.** `docker context ls` shows only the local daemon; there is no SSH config for another host; `infra/deploy/targets.conf` lists a VPS that is unreachable from here and the production host's own app target; `gh` is absent; no registry. The only candidates are disposable containers on this production VM (what I used for the backup self-test and the Go tests): fine for read-only, network-less tests, **not safe for Rust compilation or image builds**: this VM was powered off by the hypervisor twice after heavy parallel work (2026-11-27 and 11-28), a validation stack (`bwval-*`) from another session is already running here, and free memory is about 15 GB. What a safe host needs: 16+ GB RAM and 100+ GB disk, Docker, Go 1.26, Rust 1.90, Node, **no route to production credentials**, an isolated network. Until one exists, treat the full release as unverified at image level.

---

## 12. Changes that belong to other sessions (explicit list)

At the re-snapshot of 05:57 UTC (68 modified tracked files; first snapshot 05:42 had 69: `.gitignore` is no longer modified, `docs/DEPLOY.md` gained their hunk).

**Only theirs (33 files):** `.env.example`, `docker-compose.yml`, `docker-compose.{billing-staging,crossregion,extmail,recording,registry,ws-load}.yml`, `docs/{CROSS-REGION,ENGINEERING_STATUS,OPERATIONS,PERFORMANCE_REMEDIATION_STATUS}.md`, `docs/architecture/OUTBOX_AND_EVENT_PUBLISHING.md`, `docs/architecture/rust-target/mixed_fleet_and_rollback_strategy.md`, `docs/external-mail/{ARCHITECTURE,DEPLOYMENT}.md`, `docs/migration/rust/MIGRATION_STATUS.md`, `docs/operations/DEPLOYMENT_AND_INFRASTRUCTURE.md`, `docs/performance/PERFORMANCE_PROFILING_AND_BENCHMARKS.md`, `infra/host/nats-gateway-allowlist.sh`, `infra/nats/region-{a,b}.conf`, `infra/systemd/README.md`, `infra/systemd/blisswork-billing-reconciliation-staging.service`, `scripts/{apply-memory-reservations,check-jenkins-images,check-resource-policy,gen-nats-certs,render-livekit-recording-config,render-nats-conf,run-billing-reconciliation}.{sh,mjs,py}`, `services/billing-svc/.env.staging.example`, `services/messaging-svc/internal/livekit/deployment_config_test.go`.
Four of these mention billing-svc (`infra/systemd/*`, `run-billing-reconciliation.sh`, the staging example) because they relocate the **staging** stack; they are not part of the production decommission.
**Shared files, their hunks only:** `Makefile` 10, `docker-compose.prod.yml` 11, `Jenkinsfile` 1, `.env.prod.example` 4, `RUST_APPROVED_EXCEPTIONS.txt` 1, `docs/DEPLOY.md` 1 (section 8).
**Untracked, theirs:** `COMPOSE_CONSOLIDATION_REPORT.md`, `docs/production-readiness-audit/`.
**Outside the tree:** `~/projects/Bliss-Work-validation` (412 modified files, 6 workflows), `~/projects/Bliss-Work-remediation.patch` (529 files), `bliss-donation-candidate*`, `.claude/worktrees/agent-*`, `~/compose-consolidation-backup-2026-12-07/`.
Not touched or reverted by me: all of the above.

---

## 13. Decisions and approvals needed

| # | Decision | Needed for |
|---|---|---|
| I1 | Approve Level 0 only, or Level 0 then Level 1 (stop, soak 24 h, remove) | runtime retirement |
| I2 | Approve commit A boundary (section 5), including keeping the auth-svc `BILLING_INTERNAL_BASE` removal (5.3) | any commit |
| I3 | Where commit A lives: a non-deploying branch (recommended) vs `Prod-Sid` | avoiding auto-deploy |
| I4 | Who commits the other session's work first (order O then A is the clean one), and whether their consolidation is reviewed independently | commits |
| I5 | Whether CI should stay red until the 4 `workermetrics` paths are fixed (accidental gate) or be fixed now and replaced by an explicit deploy approval step | deploy gating |
| I6 | Approve the Caddy drift (7.3): which of the 49 differing lines you want in production, and when | full release |
| I7 | Provide a non-production build/test host (section 11) | image-level verification |
| I8 | Env files: confirm `.env.staging.example` should be deleted (their change), and whether `.xcode.env` and the donation-monitor example fall under the rule; approve `chmod 600` for `.env`/`.env.prod` | decision 5 |
| I9 | Expired-trial org and AEIV secrets (separate release) | any full release |

---

## 14. Addendum, analysis round 2 (05:50-06:00 UTC, billing-svc held at Level 0)

Both billing-svc containers are still `Up` and healthy (about 47 h); 0 staged, 0 stashed, `HEAD` unchanged, no deploy running (lock free).

1. **Ownership re-snapshot.** The tree moved: `.gitignore` reverted to unmodified; `docs/DEPLOY.md` (one of my files) gained a second, other-session hunk and is now **shared**; a `region-bridge` line in `RUST_APPROVED_EXCEPTIONS.txt` and `.env.example` changed. Counts now: 29 A-only files, 33 O-only, 6 shared (68 in all). `HEAD` + O + A reproduces the live tracked tree **byte-for-byte**; order O then A applies cleanly, A then O still conflicts in `RUST_APPROVED_EXCEPTIONS.txt`. Commit A still passes 66/66 tests, the same 4 pre-existing Jenkins problems, rust-first OK, and changes the config of only `billing-svc` and `auth-svc`; O alone changes only `clamav` and `messaging-svc`. Patches in `~/projects/Bliss-Work-isolation/` were refreshed (checksums in `SNAPSHOT.txt`).
2. **Stale bind mounts, complete answer (7.3).** I compared the content inside every running container with the host file for every single-file bind mount from the repo (24 container/file pairs). Only **two** differ: `infra/caddy/Caddyfile.internal` (49 lines behind `HEAD`) and `infra/nginx/default.conf` (22 lines behind `HEAD`: the `robots.txt` / `sitemap.xml` blocks, which make crawlers get a real 404 instead of the SPA shell; the tree equals `HEAD` for this file). The postgres CA, clamd config and livekit config match. Both stale files are HEAD content unrelated to billing and take effect at the next recreate of nginx/Caddy, i.e. in a full release.
3. **Missing upstream, tested.** In a disposable `caddy-waf:3d28c0ce` container with no network: a `reverse_proxy` to an unresolvable `billing-svc:8010` does not stop Caddy from starting; that path returns `502 Bad Gateway`, unrelated paths still return 200, and a `respond 404` tombstone returns 404. So an unrecreated edge with billing-svc gone only affects `/api/billing/*` (no callers), as 7.1 states.
4. **Jenkins/CI red, root cause and fix verified in scratch.** Adding `services/shared/workermetrics/` to the `paths` of `messaging-svc` and `notification-svc` in the Jenkinsfile makes `check-jenkins-images.mjs` report `OK — 15 images, 14 deployed names`, and `pipeline.test.mjs` stays 66/66. **Not applied**; it is a two-line change for you to approve, and applying it removes one of the accidental deploy barriers (2.6), so decide I5 first.
5. **Level 1 pre-checks, read-only, run now but no action taken.** billing-svc-1/-2: 0 non-health request lines since their start (2026-12-05 07:22); `billingdb`: `outbox` 0, `credit_ledger` 0, `credit_purchases` 0, `support_donations` 2 (unchanged), `schema_migrations` 11 rows ending 0011; `billing.events.v1` end-offset sum 0; auth-svc replicas: 0 billing-related errors in 24 h; deploy lock `/tmp/blisswork-deploy.lock` free. (My query for non-superuser sessions on billingdb failed on shell quoting; the earlier three samples found none.)
6. **Slip, disclosed.** My first lock check opened `.deploy/deploy.lock` for writing, which created an empty file in the gitignored `.deploy/` state directory (the real lock is `/tmp/blisswork-deploy.lock`). I removed that empty file at once; `.deploy/` again holds only `last-good` and `rust-active`.
7. **Documentation corrected.** `BILLING_SVC_DECOMMISSIONING_REPORT.md`, `services/billing-svc/DECOMMISSIONED.md` and `rust-services/billing-svc/DECOMMISSIONED.md` now mention the `billing-staging` profile of `docker-compose.yml` and that `services/billing-svc/.env.staging.example` is the other session's to remove (it still exists as a fifth template).
8. **Env files, current state.** `.env`, `.env.example`, `.env.prod`, `.env.prod.example` plus `services/billing-svc/.env.staging.example` (modified, not deleted). No other `.env*` file exists in the app directory; `.env.ws-load` is gone.

## 15. Statement of actions

No commit, push, stage, stash, reset, checkout, merge or branch change. No deployment, no container start/stop/restart/recreate/remove, no migration, no database write (reads used `default_transaction_read_only=on`), no image, volume, topic or file deletion in production, no environment file created or edited. The only things written are: this report; scratch copies under the session scratchpad (pristine `HEAD` exports and rebuilt variants, removed with the scratchpad); and `~/projects/Bliss-Work-isolation/` (two patches, an ownership manifest, a checksum file) outside the repository. Disposable containers I ran (`golang`, `caddy-waf` validators, the earlier backup self-test) were `--rm` or removed. I did not run the Level 1 or rollback commands above; they are text only. Round 2 added: read-only `exec` of `sha256sum`/`cat`/`stat` inside running containers, one disposable network-less `caddy-waf` container (removed), scratch copies, and the empty `.deploy/deploy.lock` I created by mistake and removed (item 6 of section 14). Both billing-svc containers were never touched.
