# Docker Compose consolidation and environment cleanup — final report

Date: 2026-12-07 · Host: this production VM (`Blisswork-prod`) · Branch `Prod-Sid` · **Nothing was committed, pushed, deployed, restarted, stopped or recreated.** Working tree only; other sessions' uncommitted changes (billing-svc decommission, donation removal, audit remediation) were preserved — every edit was surgical, and the default production configuration was proven identical to the pre-change one (section 9).

**Outcome: PARTIALLY COMPLETE.** The 8 root Compose files are now 2 and the env files are exactly 4, both configurations validate, and the default production configuration is byte-for-byte equivalent after resolution. It is not COMPLETE for three reasons the owner must decide (section 10): (1) the Rust-first deploy fragments (`docker-compose.rust.d/*.yml` and others) are Compose YAML files that I deliberately did not fold; (2) call recording's Redis publish cannot be a profile and is a documented manual step; (3) registry/pull-mode was re-expressed with variables and has only been tested with stubs.

Backup of every deleted/changed-by-me original (compose files, `.env.ws-load`, staging env template, Makefile, Jenkinsfile, `.gitignore`, `docker-compose.rust.d/`): `~/compose-consolidation-backup-2026-12-07/originals.tgz` (mode 0600, SHA-256s in `sha256.txt` next to it). `.env.ws-load` held only a dev literal, a path and a port.

---

## 1. Original inventory

### The 8 Compose files (all in `Bliss-Work/`)

| # | File | Lines | Role | Invoked by |
|---|---|---|---|---|
| 1 | `docker-compose.yml` | 604 | dev stack, project `task-board`, 27 services (4 profiles: `kms`, `crossregion`, `observability`) | `make dev-*`, `npm run up/down`, CI e2e (`ci.yml`), `.env` |
| 2 | `docker-compose.prod.yml` | 1632 | production, project `task-board-prod`, 32 services (+`delivery-svc` profile `routed`) | `make prod-*`/`prod-deploy`, ~12 `scripts/*.sh`, systemd units, `COMPOSE_FILE=` |
| 3 | `docker-compose.extmail.yml` | 96 | ClamAV + messaging-svc `EXTMAIL_*` env + network `extmail-scan` + volume `clamav_db` | **layered on every deploy** by Makefile `rust_apply_args`/`PROD_COMPOSE` whenever present (its own header wrongly says "opt-in"); `clamav` is in `DEPLOY_CORE_SERVICES` and is running |
| 4 | `docker-compose.registry.yml` | 61 | pull mode: nginx serves the web bundle from `${REGISTRY_PREFIX}/web:${IMAGE_TAG}`, web-builder behind profile `host-build` (`!reset`/`!override`) | Makefile `DEPLOY_COMPOSE_ARGS` when `REGISTRY`/`PRELOADED` set; `check-jenkins-images.mjs`; `check-resource-policy.py` |
| 5 | `docker-compose.recording.yml` | 137 | call recording: `livekit-egress`, loopback Redis publish, livekit config swap | by hand only; docs/OPERATIONS.md §11 |
| 6 | `docker-compose.crossregion.yml` | 214 | 3-node NATS JetStream + `region-bridge` | by hand only; docs/CROSS-REGION.md |
| 7 | `docker-compose.billing-staging.yml` | 174 | isolated Razorpay test-mode stack (own Postgres + billing-svc) | by hand; `scripts/run-billing-reconciliation.sh` (+ its systemd unit) default `COMPOSE_FILE` |
| 8 | `docker-compose.ws-load.yml` | 139 | throwaway WebSocket load stack, project `ws-load-test` (7 services, network `ws-test`) | by hand; `rust-services/tools/ws-load/*` (address `ws-load-test-<name>-1`, refuse any other project) |

### Compose YAML outside those 8 (NOT folded — see section 10, risk R1)

`docker-compose.rust.d/*.yml` (10 per-service Rust overrides, layered by `make prod-deploy`), `rust-services/*/deploy/docker-compose.rust.yml` (10; corrected in the final verification, this said 11), `rust-services/ws-gateway/deploy/docker-compose.redrive.yml`, `rust-services/doc-converter/tests/parity/docker-compose.parity.yml`, and the archived proposal `docs/billing/DONATION/phase3/proposed/docker-compose.billing-dark.yml`.

### Env files

`.env`, `.env.example`, `.env.prod`, `.env.prod.example`, **`.env.ws-load`**; plus the documented-but-absent `.env.billing-staging` (gitignored) and its template `services/billing-svc/.env.staging.example` (a service-level template, not a root env file; see section 11, finding B).

### Searched

Dockerfiles, `*.sh`, `*.mjs/*.py/*.ts/*.go` tests, Makefile, Makefile.release, Jenkinsfile, `.github/workflows/*`, systemd units, `package.json` scripts, `infra/`, `docs/`. No PowerShell/batch files reference Compose. Full per-service/profile/network/volume/healthcheck inventory was produced by parsing every file and diffing resolved output (`docker compose config --format json`) before and after.

---

## 2. Final structure

```
docker-compose.yml        dev stack (unchanged default) + opt-in profiles:
                            ws-load          7 ws-load-* services, network ws-test, volume ws_load_pgdata
                            billing-staging  billing-staging-postgres, billing-svc-staging, network billing-staging
                            kms, observability, crossregion   (already there)
docker-compose.prod.yml   production, run ALONE as project task-board-prod (unchanged invocation):
                            always on: clamav + messaging-svc EXTMAIL_* env/network (was extmail overlay)
                            nginx: pull mode via NGINX_IMAGE / WEB_DIST_TARGET (was registry overlay)
                            livekit: config selectable via LIVEKIT_CONFIG_FILE
                            profile recording:   livekit-egress
                            profile crossregion: nats-a-1/2/3, region-bridge (+3 jetstream volumes)
                            profile routed:      delivery-svc (already there)
```
Production is deployed from `docker-compose.prod.yml` alone (as before); `-f docker-compose.yml -f docker-compose.prod.yml` also validates but is a syntactic merge only — it is not a deployable topology (dev services with the same names merge into prod's) and nothing uses it.

---

## 3. Consolidation decisions

| Overlay | Decision | Why |
|---|---|---|
| extmail | Folded in **unconditionally** | The deploy always layered it; the resolved default config is identical to the old `prod + extmail`. Folding it under a profile would have *removed* the running `clamav` container on the next deploy. |
| registry | Variables, default = host-build | A single file cannot `!reset`/`!override`. `nginx.image: ${NGINX_IMAGE:-<pinned nginx>}` and `web_dist:${WEB_DIST_TARGET:-/usr/share/nginx/html}`; Makefile `compose()` exports both only when `PULL_MODE=1`, moving the mount to an unread path so it cannot shadow the baked bundle. The deploy already starts nginx with `--no-deps` and never names web-builder, so web-builder's dependency edge is harmless. `check-jenkins-images.mjs` now reads the web image name from the Makefile. |
| recording | Profile `recording` + `LIVEKIT_CONFIG_FILE` | New service is profile-gated; the livekit config mount became a variable (default = tracked file; verified identical). **Redis loopback publish is a commented `ports:` block** on `redis`: it changes a running stateful container, which a profile cannot express and which this file's own comments forbid doing as a side effect. |
| crossregion | Profile `crossregion` | Only new services; resolved config equals the old overlay apart from the `profiles` key. |
| billing-staging | Profile in `docker-compose.yml` | Isolated stack; its network and volume keep their explicit names. `${…}` without default changed to `${…:-}` so config renders without warnings (Postgres still refuses an empty password). Wrapper script sets `COMPOSE_PROFILES=billing-staging`. |
| ws-load | Profile in `docker-compose.yml`; services renamed `ws-load-*` | The dev file already has `postgres`, `redis`, `kafka`, `messaging-svc`, `ws-gateway`, `pgdata`. Hostnames are preserved as network aliases; **`container_name` pins `ws-load-test-<old name>-1`** and the gateway image keeps the tag `ws-load-test-ws-gateway:latest`, so the load tools work unchanged under `-p ws-load-test`. Volume key renamed but pinned to the existing name `ws-load-test_pgdata` (data re-attaches). |

Conflicts resolved: required variable `WS_LOAD_KEYS_DIR:?` would break every dev command (interpolation ignores profiles) → default `${HOME}/ws-load-test-keys`, bind with `create_host_path: false` so a missing key dir fails instead of creating a root-owned directory. Services without a profile are always enabled, so a bare `up` would start the dev stack — the documented invocations (and `make ws-load-up`) name the entry services. `docker compose down -v` on the default dev project cannot reach the profile-only volumes (verified with `--dry-run`).

---

## 4. `.env.ws-load` — variable by variable

| Variable | Purpose / consumer | Class | Elsewhere? | Disposition |
|---|---|---|---|---|
| `WS_LOAD_KEYS_DIR` | host path of throwaway test keys; bind source of the jwks container (was `:?` required) | load-test-only, **not a secret** (a path outside the repo) | no | **Moved to `.env`** (real value, copied verbatim, never printed) and documented as a commented placeholder in `.env.example`. Not in `.env.prod*`: nothing in production reads it. |
| `WS_GATEWAY_PORT` | loopback host port of the gateway; also read by the ws-load tools (default 8090) | shared | **Yes** — `.env` and `.env.example` already define it, same value `8090` | No change (no duplicate). The ws-load gateway uses the same variable; do not run it together with the dev ws-gateway (same port, same as before). |
| `WS_GATEWAY_INTERNAL_TOKEN` | no consumer: the isolated gateway hard-codes the literal `dev-internal-token-sticky` (identical to this value); no tool reads it | dev literal, treated as a secret | **Yes, with a conflicting value** in `.env` and `.env.prod` | **Not merged — no legitimate destination.** Merging would have overridden the dev/prod token or put the load literal where it could be substituted. The isolated stack must never hold a real token, so the literal stays in the service definition. |

`.env.ws-load` removed. No replacement env file created. `.gitignore` rules for `/.env.ws-load` and `.env.billing-staging` removed (neither file exists or is permitted any more).
Billing-staging variables (`BILLING_STAGING_*`, `RAZORPAY_*`, `BILLING_INTERNAL_TOKEN`) from the retired `.env.billing-staging`/`services/billing-svc/.env.staging.example` were folded into `.env.example` as commented placeholders (no values). The template `services/billing-svc/.env.staging.example` was first deleted and then **restored in the final verification** (section 11, finding B); exactly four env files remain at the repository root.

---

## 5. Files modified

**Modified by this task:** `docker-compose.yml`, `docker-compose.prod.yml`, `.env` (untracked; one variable appended), `.env.example`, `.env.prod.example` (comments + one commented variable `LIVEKIT_CONFIG_FILE`; `.env.prod` **untouched**), `.gitignore`, `Makefile`, `Jenkinsfile` (comment), `scripts/{check-resource-policy.py, check-jenkins-images.mjs, apply-memory-reservations.sh, run-billing-reconciliation.sh, render-livekit-recording-config.sh, render-nats-conf.sh, gen-nats-certs.sh}`, `infra/host/nats-gateway-allowlist.sh`, `infra/nats/region-{a,b}.conf` (comments), `infra/systemd/README.md`, `infra/systemd/blisswork-billing-reconciliation-staging.service` (comment), `services/messaging-svc/internal/livekit/deployment_config_test.go` (comment), `docs/migration/rust/RUST_APPROVED_EXCEPTIONS.txt` (+1 line, see R6), docs: `OPERATIONS.md`, `CROSS-REGION.md`, `ENGINEERING_STATUS.md`, `PERFORMANCE_REMEDIATION_STATUS.md`, `external-mail/{DEPLOYMENT,ARCHITECTURE}.md`, `operations/DEPLOYMENT_AND_INFRASTRUCTURE.md`, `performance/PERFORMANCE_PROFILING_AND_BENCHMARKS.md`, `architecture/OUTBOX_AND_EVENT_PUBLISHING.md`, `architecture/rust-target/mixed_fleet_and_rollback_strategy.md`, `migration/rust/MIGRATION_STATUS.md`. `docker-compose.prod.yml`, `Makefile`, `Jenkinsfile`, `.env.prod.example`, `prometheus.yml` etc. were already modified by other sessions; their changes are intact.

New: this report.

## 6. Files deleted (7)

`docker-compose.{billing-staging,registry,extmail,ws-load,recording,crossregion}.yml`, `.env.ws-load` (originals in the backup tarball). `services/billing-svc/.env.staging.example` was deleted at first and is **restored** (section 11, finding B), so it is no longer in this list.

---

## 7. Scripts and CI/CD references updated

- **Makefile:** `DEPLOY_COMPOSE_ARGS` no longer adds the registry file; `compose()` exports `NGINX_IMAGE`/`WEB_DIST_TARGET` in pull mode (idiom tested under `set -u`, both modes); new `ws-load-up` / `ws-load-down` targets (+help, `.PHONY`).
- **Kept on purpose (rollback compatibility):** Makefile lines 96, 572–573 and `scripts/apply-memory-reservations.sh:35` still add `-f docker-compose.extmail.yml` *only if that file exists*. After this change it never exists; but an automatic rollback that resets the checkout to a pre-consolidation commit brings the old overlay back, and without it compose would drop `clamav` and messaging-svc's `EXTMAIL_*` env. These are the only intentional references to a deleted file besides "formerly …" notes.
- **CI:** `check-resource-policy.py` now evaluates profiles/env instead of overlay files; `check-jenkins-images.mjs` finds the web image in the Makefile; `RUST_APPROVED_EXCEPTIONS.txt` gained `region-bridge`. `infra-policy.yml` globs (`docker-compose*.yml`) still match; its job name was left unchanged (it may be a required status check).
- **Wrapper:** `run-billing-reconciliation.sh` → `docker-compose.yml` + `COMPOSE_PROFILES=billing-staging` (survives `sudo` via `COMPOSE_SUDO_ENV_VARS`).
- **Not edited, deliberately:** `infra/livekit/livekit.yaml` and `infra/observability/prometheus.yml` still mention `docker-compose.recording.yml` in *comments*. Both are bind-mounted into running production containers; I did not touch production runtime configuration, even comment-only. Dated records also keep old names (they describe the past): `docs/production-readiness-audit/*`, `BLISSWORK_REMEDIATION/*`, `BILLING_SVC_*.md`, `docs/cleanup/*`, `docs/TECHNICAL_AUDIT_AND_REMEDIATION.md`, `docs/migration/rust/SERVICE_MIGRATIONS.md`.

---

## 8. Validation commands and results (all run; secrets never printed — `--quiet`, env values hashed in comparisons, scratch JSON deleted)

| Command | Result |
|---|---|
| `docker compose -f docker-compose.yml config --quiet` | exit 0, no warnings |
| `docker compose --env-file .env --env-file .env.prod -f docker-compose.yml -f docker-compose.prod.yml config --quiet` | exit 0, no warnings (also with `--profile '*'`) |
| prod alone (the production invocation), default and `--profile recording` / `crossregion` / `'*'` | exit 0 |
| dev `--profile ws-load` / `billing-staging` / `'*'` | exit 0 |
| prod + default Rust fragments (what `make prod-deploy` runs) | exit 0 |
| dev with `.env.example`; prod with only example files | dev 0; prod fails on `GRAFANA_ADMIN_PASSWORD` (`:?` — pre-existing, by design; CI uses throwaway values) |
| `node --test scripts/ci/pipeline.test.mjs` | 38/38 pass |
| `scripts/ci/check-rust-first.sh` + its test | OK, 23/23 |
| `check-alertmanager-prod.mjs`, `check-prod-csp.mjs` (+test) | OK, 10/10 |
| `check-resource-policy.py` | 17 pass, **1 fail — pre-existing** (`restore-test.sh:131 --memory 2g`) |
| `check-jenkins-images.mjs` | 4 problems, **pre-existing** (`services/shared/workermetrics` not in image paths) |
| `scripts/tests/ci-regressions.test.mjs` | 2 fail, **pre-existing** (test sandbox lacks `Makefile.release`; `restore-test`) |
| `bash -n` / `py_compile` / `node --check` on edited scripts | OK |
| `dev-reset-db` safety: `down -v --dry-run` on default dev | touches only `pgdata`, `media_blobs` |
| ws-load: `up --dry-run` of the 3 entry services | creates exactly the 7 `ws-load-test-*-1` containers, no dev service; the 7 old exited containers were not touched |

Repository checks: exactly 2 root Compose files; `.env.ws-load` gone; exactly 4 env files (`find` over the tree found no others); 0 production credentials (`.env.prod` secret-named values) in either example file, and everything I added to examples is a commented placeholder; no unresolved-variable warnings in any validated config; no duplicate keys introduced. Not run: Go test (no `go` on this host; change is a comment).

Load testing: invoke with `make ws-load-up` / `make ws-load-down` (or `docker compose -p ws-load-test --profile ws-load up -d --build ws-load-gateway ws-load-messaging-stub ws-load-postgres`). Resolved config reproduces the old stack service-by-service (image, command, env, ports, mounts, healthchecks, aliases, depends_on and conditions, network and volume names): the only differences are the intended renames. **Not executed** — starting containers was out of scope.

---

## 9. Production configuration comparison

Method: resolve both configs with the real `.env` + `.env.prod`, hash every environment value, compare canonicalised JSON.

| Scenario | Old | New | Result |
|---|---|---|---|
| default (what runs now) | prod + extmail | prod | **0 differences** (33 services, volumes, networks, env hashes) |
| deploy invocation | prod + extmail + 6 default Rust fragments | prod + 6 fragments | **0 differences** |
| crossregion | prod + extmail + overlay | prod `--profile crossregion` | only the added `profiles: [crossregion]` on 4 services |
| recording | prod + extmail + overlay (+ rendered livekit config) | prod `--profile recording` + `LIVEKIT_CONFIG_FILE` | only `profiles` on egress, and **`redis.ports` absent** (manual step, R2) |
| registry / pull mode | prod + extmail + registry | prod + `NGINX_IMAGE`, `WEB_DIST_TARGET` | nginx image identical; `web_dist` mounted at an unread path instead of absent; `depends_on: web-builder` retained; web-builder defined without the `host-build` profile (never started by the deploy) |
| dev default | dev | dev | **0 differences**; with all profiles only the 9 new services, 2 volumes, 2 networks are added |

Behavioural differences, complete list: R2 (recording Redis), R3 (registry), the profile-gating of the extra services (they only start when named), and that `docker compose up` on the prod file with **no profile and no service names** still behaves as before.

---

## 10. Remaining risks / decisions for the owner

- **R1 — Rust fragments (needs a decision).** `docker-compose.rust.d/` (10) and 12 more `docker-compose*.yml` under `rust-services/` (10 `deploy/docker-compose.rust.yml`, 1 `docker-compose.redrive.yml`, 1 `tests/parity/docker-compose.parity.yml`; corrected from "13" in the final verification) remain. The literal "exactly two Compose YAML files" is therefore not true of the whole tree. I read the task's "8 files" as the root project files and did not fold them: they are per-service selectable overrides driven by `RUST_SERVICES`, `.deploy/rust-active`, fallback and drain logic in the Makefile and by `check-rust-first.sh`, and `ci/infra-policy/rust-services` workflows; folding them changes how production deploys. If you want them gone too, the realistic route is one profile pair per service (`<svc>` / `<svc>-rust`) plus a Makefile rewrite — a separate, reviewed change.
- **R2 — Recording Redis.** Enabling recording now needs: `--profile recording`, `LIVEKIT_CONFIG_FILE` in `.env.prod`, **and uncommenting `redis.ports`** (recreates Redis: brief outage for presence/replay/RTC). Recording is off in production and has never been enabled; documented in OPERATIONS.md §11 and the compose comments.
- **R3 — Registry/pull mode untested outside stubs.** Jenkins has never run for real. The default (host-build) path is proven identical; the pull-mode path is proven by config comparison and stub tests only. A manual `compose up -d` of nginx *without* `--no-deps` in pull mode would start web-builder (the Makefile never does this).
- **R4 — Nothing was started.** No `up`/`run` of any changed stack. The default resolved production config equals the previous one, so this change adds no recreations by itself, but the next `make prod-deploy` will recreate whatever else already differs from the running containers (the tree also carries other sessions' uncommitted changes).
- **R5 — Profiles are not isolation.** Services without a profile are always enabled; `docker compose --profile ws-load up -d` with no service names starts the dev stack. Use the make targets. `down -v` with `--profile ws-load`/`billing-staging` deletes those stacks' volumes (`ws-load-test_pgdata`, `billing_staging_pgdata`); both hold disposable data. Under `-p ws-load-test` the dev `pgdata` key also resolves to `ws-load-test_pgdata`; harmless unless dev Postgres is started under that project name.
- **R6 — Policy edit (reviewed in the final verification, section 11 finding C: kept).** `region-bridge` (Go) is now in `docker-compose.prod.yml`, so `check-rust-first.sh` failed; I added an approved exception (expires 2026-12-31).
- **R7 — Project name change for billing-staging.** It now runs in project `task-board` (was the directory-derived name). No staging containers exist; its named network/volume are unchanged. billing-svc is decommissioned in production by another session; its staging harness and source are retained and now live in the dev file.
- **R8 — Pre-existing, not touched:** duplicate keys in `.env.prod` (`WEB_ORIGIN`, `INVITE_BASE_URL`) and `.env.prod.example` (`LOG_LEVEL`, `FCM_SERVICE_ACCOUNT_JSON`); the CI failures listed in section 8; mode-0664 secret files (OPS-08); `.env` carries dev placeholder tokens that equal the ones in `.env.example` (already so at HEAD).
- **R9 — Stale comments left in two mounted production files** (`livekit.yaml`, `prometheus.yml`) and in dated reports (section 7).
- **R10 — RESOLVED in the final verification.** `services/billing-svc/.env.staging.example` was wrongly deleted; `BILLING_SVC_DECOMMISSIONING_REPORT.md` section 3.A classifies the staging stack and this template as retained with the source and to be deleted together. Restored from `HEAD` (section 11, finding B).
- **Uncommitted.** Everything is in the working tree. Rollback of this task alone: restore the 8 files from `originals.tgz` and revert the edits listed in section 5; production itself was never altered.


---

## 11. Final independent verification (2026-12-07, after section 10)

Scope: compose consolidation, env consolidation, production parity, the billing staging template, the `region-bridge` exception, load-testing configuration, remaining references. Read-only except where a finding says otherwise. **Nothing was committed, pushed, deployed, started, stopped, restarted or recreated; no container, volume, database or production file was touched; no secret was printed** (resolved configs were compared with environment values hashed, written under the scratchpad, and deleted afterwards; the staging comparison used dummy non-secret values).

Classification: **PASS** / **FAIL** / **WARNING** / **BLOCKED**.

### A. Compose inventory — PASS

| Category | Files |
|---|---|
| **Canonical root (exactly 2)** | `docker-compose.yml` (dev; profiles `ws-load`, `billing-staging`), `docker-compose.prod.yml` (profiles `recording`, `crossregion`) |
| Supporting Rust fragments (not merged, by instruction) | `docker-compose.rust.d/{auth-svc,doc-converter,email-worker,integrations-svc,notification-svc,sticky-relay,sticky-svc,task-svc,telemetry-svc,ws-gateway}.yml` (10; `billing-svc.yml` was removed by the billing decommission session) |
| Other service-specific | `rust-services/<svc>/deploy/docker-compose.rust.yml` x10 (sticky-relay, doc-converter, task-svc, telemetry-svc, billing-svc, messaging-svc, integrations-svc, notification-svc, sticky-svc, email-worker); `rust-services/ws-gateway/deploy/docker-compose.redrive.yml`; `rust-services/doc-converter/tests/parity/docker-compose.parity.yml` (12) |
| Archived, not live | `docs/billing/DONATION/phase3/proposed/docker-compose.billing-dark.yml` |

Correction: sections 1 and 10 said 11 and 13; the real numbers are 10 and 12. No Rust fragment was modified.

### B. Env files and the billing staging template — PASS (after one correction)

- Root env files are exactly `.env`, `.env.example`, `.env.prod`, `.env.prod.example` (`.env.ws-load` gone, nothing else matches `.env*` outside `node_modules`). **PASS**
- **Template decision.** `services/billing-svc/.env.staging.example` is tracked in `HEAD` and untouched by any other session's working-tree edit. `BILLING_SVC_DECOMMISSIONING_REPORT.md` section 3.A (line 101) lists it with the staging stack as **retained with the source; delete together** (also lines 150 and 208), and `rust-services/billing-svc` is retained too. Deleting it contradicted that decision, and the "exactly four env files" rule is about root env files, which a service-level template is not. **My deletion was wrong.**
- **Action taken:** restored byte-for-byte from `git show HEAD:` (36 lines), then edited only its header (the original told readers to copy it to `.env.billing-staging`, a file whose `.gitignore` rule I had removed, so following it would have created an untracked, unignored secret file). The header now points to the `billing-staging` profile of `docker-compose.yml` and says to put values in the gitignored `.env`. `.env.example` line ~302 now says the template is retained. It is the only edit to a file another session owns in this pass.
- **WARNING, RESOLVED by decision 1 below:** `.gitignore` no longer had rules for `/.env.ws-load` or `.env.billing-staging`. `git check-ignore .env.billing-staging` reports "not ignored". Neither file is supposed to exist, but a stale copy or an old doc would now show up as an untracked file that `git add .` could pick up. Both rules are restored (see section 11, final decisions).

### C. `region-bridge` Rust-first exception — PASS

- **Cause.** `scripts/ci/check-rust-first.sh` builds its list from `dockerfile: services/<name>/Dockerfile` lines in `docker-compose.prod.yml`. `region-bridge` used to be in `docker-compose.crossregion.yml`, which the checker never read; merging the file put a Go service under the checker for the first time. The checker is correct; it is not a bug.
- **Is the exception justified?** Yes. `region-bridge` is a Go-only service with no Rust port (`rust-services/` has no `region-bridge`), it is in the opt-in `crossregion` profile, and nothing in the deploy path activates a profile (`grep` of Makefile, Jenkinsfile, scripts: `--profile` appears only in `ws-load-*`, the staging script, and `--profile '*'` in `rel_gen_override`, which only lists service names). It is exactly the "not yet Rust, with a reason and a review date" case the policy exists for, and the same status it had before the merge, now made visible instead of hidden in an unscanned file.
- **Could the checker be changed instead?** Excluding profile-gated services would let any service skip Rust-first by adding a `profiles:` key. That weakens enforcement, so I did **not** do it. Checker unchanged (`git diff` shows only the exceptions file and an unrelated billing-svc line removed by the decommission session).
- **Could the exception be eliminated?** Only by a Rust port of `region-bridge` (owner decision, 2026-11-28, was "do not retire, investigate") or by moving the service back to a separate Compose file, which breaks the two-file requirement. Neither belongs in this task.
- **Evidence.** `check-rust-first.sh` passes (13 services, 6 Rust defaults, 7 approved exceptions); `check-rust-first.test.sh` 23/23; in a temp copy with the `region-bridge` line removed the checker **fails** with "neither a Rust default nor an approved exception", so enforcement still bites. Review date 2026-12-31 is unchanged.

### D. Load testing — PASS statically; runtime BLOCKED

- `make -n ws-load-up` / `ws-load-down` expand to `docker compose -p ws-load-test -f docker-compose.yml --env-file .env --profile ws-load up -d --build ws-load-gateway ws-load-messaging-stub ws-load-postgres` and `... down`. The old file started all seven services; the three named ones bring up all seven through `depends_on`. **PASS**
- Resolved comparison, old `docker-compose.ws-load.yml` vs the new profile (7 services, mapped `ws-gateway`->`ws-load-gateway`, `messaging-svc`->`ws-load-messaging-stub`, others `X`->`ws-load-X`): the only differences are the intended ones: `container_name` set to `ws-load-test-<old name>-1` (7), network aliases for the old service names (5), `profiles: [ws-load]` (7), `depends_on` renamed (2), volume key renamed with the same resolved name `ws-load-test_pgdata` (2), image tag made explicit `ws-load-test-ws-gateway:latest` (same image compose would have chosen). Environment, command, ports, healthchecks, user/security options are identical. **PASS**
- **Expected container names preserved:** `ws-load-test-{ws-gateway,messaging-svc,postgres,redis,kafka,kafka-topic-init,jwks}-1`, the project label `ws-load-test`, network `ws-load-test_ws-test`. `rust-services/tools/ws-load/*.py|*.sh` use only these container names and the project label (they never call `docker compose`), so they are unaffected. **PASS**
- One deliberate behaviour change: the jwks bind mount now has `create_host_path: false`, so a missing keys directory fails fast ("run gen-test-keys.py") instead of compose silently creating an empty root-owned one. **WARNING (intentional)**
- Dev default is unchanged (17 services); `--profile ws-load` adds 7; both profiles 26. No `ws-load-test*` containers exist now.
- **BLOCKED:** the stack was not started (not allowed), so a live load run, the `ws-load-down` path, and the key-dir failure message are untested.

### E. Production parity — PASS

Resolved `config --format json` (real `.env` + `.env.prod`, values hashed, `IMAGE_TAG=ci`), old files from the pre-consolidation baseline vs the new single file:

| Configuration | Old | New | Differences |
|---|---|---|---|
| Default deploy (prod + extmail) | prod + extmail | prod | **0** |
| Default deploy + the 6 default Rust fragments | prod + extmail + rust.d x6 | prod + rust.d x6 | **0** |
| Registry / pull mode | + `docker-compose.registry.yml` | `NGINX_IMAGE`, `WEB_DIST_TARGET` exported by the Makefile `compose()` | 4, all expected (below) |
| Crossregion | + overlay | `--profile crossregion` | 4: only `profiles: [crossregion]` on nats-a-1/2/3, region-bridge |
| Recording | + overlay | `--profile recording` + manual steps | 3: `livekit-egress` profile; `redis.ports` null; `livekit` mount stays `livekit.yaml` unless `LIVEKIT_CONFIG_FILE` is set |
| `billing-staging` | old file (project `billing-staging`) | profile | 0 beyond `profiles: [billing-staging]`; volume `billing_staging_pgdata` and network `billing-staging` identical |

- Registry mode, the 4 differences: `web-builder` is now defined (the old overlay moved it to profile `host-build`), `nginx` keeps `depends_on: web-builder`, and mounts the `web_dist` volume at `/srv/web_dist-unused`, plus the top-level `web_dist`/`web_node_modules`/`default` entries. Image, `web_dist` target and the other mounts match. **WARNING (low):** in pull mode `deploy_web_build`/`deploy_web_publish` return early and nginx is recreated with `--no-deps`, so web-builder never runs; a manual unscoped `up` would, which `make prod-up` already guards with a confirmation. `rel_gen_override` lists services with `--profile '*'` (present in `HEAD`), so the release override can now also name profile-gated services if a manifest lists them; harmless, they are never started.
- `docker compose config -q` passes for dev, dev with both profiles, prod, and prod with each profile. The 6 default Rust fragments layer without error.
- **PASS** for the default and Rust-layered configurations; **PASS (with the WARNING above)** for pull mode.

### F. Repository scan

| Check | Result |
|---|---|
| References to the 6 deleted Compose files and `.env.ws-load` in live files | **PASS.** Every remaining hit is a "formerly ..." annotation, a dated historical section in audit or status docs, the rollback-compatibility guard (`Makefile:96,573`, `scripts/apply-memory-reservations.sh:35`, only acts if the old file exists in a checked-out older commit), or the exception text |
| Stale comments in bind-mounted production files | **WARNING.** `infra/livekit/livekit.yaml:55`, `infra/observability/prometheus.yml:210,214` still say `docker-compose.recording.yml`. Left on purpose: editing a mounted file changes what the running container sees |
| Broken scripts | **PASS.** `bash -n` on the 6 touched shell scripts, `py_compile` on `check-resource-policy.py`, `node --check` on `check-jenkins-images.mjs`, `make -n ws-load-up`, `make help` all OK |
| CI/CD | **PASS** for `scripts/ci/pipeline.test.mjs` (38/38), `check-prod-csp.test.mjs` (10/10), `check-rust-first.test.sh` (23/23), `check-resource-policy.py` (17 pass, 1 fail, below). The Jenkinsfile edits are comments only |
| Duplicate env definitions | **PASS** for my changes: `.env` and `.env.example` have none; `WS_LOAD_KEYS_DIR` exists once in `.env` and nowhere in `.env.prod`. **WARNING (pre-existing):** `.env.prod` has duplicate `WEB_ORIGIN`, `INVITE_BASE_URL`; `.env.prod.example` has duplicate `LOG_LEVEL`, `FCM_SERVICE_ACCOUNT_JSON` (identical in `HEAD`); `.env` and `.env.prod` share about 70 key names (`.env.prod` wins in the deploy order, `.env` alone drives dev) |
| Missing substitutions | **PASS.** The production config resolves with the real env files. **WARNING (pre-existing):** `INTEGRATIONS_DB_PASSWORD` and `STICKY_DB_PASSWORD` (required, present in `.env.prod`) are absent from both example files, and the `EXTMAIL_*` (31), `BRIDGE_*`, `NATS_CERTS_DIR`, `BACKUP_DIR`, `BACKUP_READ_GID` variables have defaults but no example entry. The same variables were referenced by the old `docker-compose.extmail.yml`/`crossregion.yml`; nothing new was introduced, and they are documented in `docs/external-mail/DEPLOYMENT.md` and `docs/CROSS-REGION.md` |
| Failing checks | **FAIL (pre-existing, unchanged, not caused by this work):** `check-resource-policy.py` "pipeline tooling sets no memory flags" on `scripts/restore-test.sh:131` (`--memory 2g`); `check-jenkins-images.mjs` workermetrics paths for messaging-svc/notification-svc. **BLOCKED:** `ci-regressions` (needs `Makefile.release`, absent in this sandbox), Go tests (no `go` binary), a real Jenkins run |

### Verdict: **PARTIALLY COMPLETE**

Everything that can be verified statically passes: 2 canonical root Compose files, 4 root env files, 0-difference default production configuration (also with the Rust fragments), both opt-in profiles and the staging stack equivalent apart from the intended renames, the Rust-first policy intact, no broken references. One real defect was found and fixed (the staging template deletion). It is not COMPLETE because:

1. **Recording** needs a manual `redis.ports` uncomment (section 10, R2), so enabling it differs from the old one-command overlay.
2. **Nothing was run.** `ws-load`, pull mode through Jenkins, the profiles and the staging stack are proven by resolved-configuration comparison and stub tests only.
3. The pre-existing CI failures and blocked checks above remain.
4. Owner decisions on these points are now made (next subsection); only the `region-bridge` review on 2026-12-31 remains scheduled.

Changes made in this verification pass: restored and re-headed `services/billing-svc/.env.staging.example`; one comment in `.env.example`; corrections and this section in this report. Everything remains uncommitted.

### Final decisions (owner-approved, implemented 2026-12-07)

**Restrictions kept:** nothing committed, pushed, deployed, started, stopped, restarted or recreated; no container touched; no change to running production configuration; no unrelated or concurrent-session file edited. Edits in this step: `.gitignore`, `docs/DEPLOY.md` (new section), `docs/migration/rust/RUST_APPROVED_EXCEPTIONS.txt` (one line, review date unchanged), this report.

1. **`.gitignore` protections restored.** The two rules removed during consolidation are back verbatim (`.env.billing-staging`, and `/.env.ws-load` with its 2026-12-04 comment), in the existing "env / secrets" block. Both protect obsolete env files. `.gitignore` is now identical to `HEAD`, so no other change in it existed to preserve. `git check-ignore` confirms `.env.billing-staging` (also nested, e.g. `services/billing-svc/.env.billing-staging`) and `.env.ws-load` are ignored, while `.env.example`, `.env.prod.example` and `services/billing-svc/.env.staging.example` are **not** ignored (the template is tracked and present, 36 lines, with its updated header).
2. **Rust Compose architecture kept as is.** Nothing merged or deleted. The canonical-vs-supporting distinction is now documented in `docs/DEPLOY.md` ("Compose files: canonical vs supporting"): two canonical root files, `docker-compose.rust.d/` fragments layered by `make prod-deploy`, and `rust-services/` service-local files (inventory in finding A).
3. **`region-bridge` exception kept**, review date `2026-12-31` unchanged. The exception line now states why it exists (the checker scans every `services/<name>/Dockerfile` build in `docker-compose.prod.yml`, profile-gated or not), that the service is Go-only with no Rust port, and the removal condition: a Rust port merged, verified with parity/differential evidence and added to `RUST_DEFAULT_SERVICES` with `docker-compose.rust.d/region-bridge.yml` (the checker rejects the entry as stale at that point).
4. **Recording unchanged.** No production configuration was modified and Redis was not touched. The manual requirement stays as documented in `docs/OPERATIONS.md` (recording section, step 4): set `LIVEKIT_CONFIG_FILE`, uncomment `redis.ports` (`127.0.0.1:6379:6379`), and start with `--profile recording`. Implication: adding `ports` changes the running `redis` container, so enabling recording **recreates Redis**, a brief outage for presence, the replay outbox and RTC signalling, and must be done in a maintenance window; rollback means re-commenting the block and recreating Redis again. Recording is off in production today.

### Final static validation (no runtime validation was performed)

| Check | Result |
|---|---|
| Exactly two canonical root Compose files | **PASS**: `docker-compose.prod.yml`, `docker-compose.yml` |
| Exactly four root env files | **PASS**: `.env`, `.env.example`, `.env.prod`, `.env.prod.example` |
| Billing staging template exists | **PASS**: `services/billing-svc/.env.staging.example`, tracked, not ignored |
| `.env.billing-staging` ignored | **PASS**: rule `.gitignore:41`; `.env.ws-load` rule `:43` |
| Compose configurations validate (`config -q`, output discarded) | **PASS**: prod, dev, dev + `ws-load` + `billing-staging`, prod + `recording` + `crossregion` |
| Rust-first policy | **PASS**: `check-rust-first.sh` OK (13 services, 6 Rust defaults, 7 exceptions), self-test 23/23 |
| No secret exposure | **PASS**: `.env` and `.env.prod` are not tracked (`git ls-files` empty) and are ignored; added lines in the examples, compose files and template are placeholders (`CHANGE_ME...`, empty values, the existing dev literal); no resolved value was printed |
| No unrelated changes overwritten | **PASS**: this step used targeted single-occurrence edits; other sessions' files (billing decommission, donation removal, audit remediation) were not touched |

These are static checks only (YAML/config resolution, grep, shell and policy scripts). The `ws-load` stack, pull mode, the staging stack, recording and crossregion were **not started**, so their runtime behaviour remains unverified, and the previously listed pre-existing failures (`check-resource-policy.py` on `restore-test.sh`, `check-jenkins-images.mjs` workermetrics) and blocked checks (`ci-regressions`, Go tests, a real Jenkins run) are unchanged.

**Final verdict: PARTIALLY COMPLETE.** All approved decisions are implemented and statically validated; it is not COMPLETE only because nothing could be run and the pre-existing CI failures remain.
