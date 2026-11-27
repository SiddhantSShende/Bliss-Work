# Keeping builds and tests off the production VM

Status: findings + recommendation. No workload was stopped and no other session's file was touched.

## Policy (proposed)
1. **The production VM runs production and its monitoring. Nothing else.** No compiling, no test suites, no
   `npm ci`, no scratch databases, no image builds.
2. Application compilation and automated tests run on **CI runners or a dedicated dev/build host.**
3. Developers' editors and agents may attach to prod only to read, deploy a pre-built image, or run the ops
   scripts in this repo.
4. RAM-backed scratch (`/tmp`, `/dev/shm`) is not for caches or build output.

Why: on 2026-11-26 a hypervisor balloon shrink plus another session's Rust build on this VM ended in two
kernel OOM kills of Kafka. Per-container caps were removed deliberately, so nothing stopped a build from
using the memory production needed.

## What was running on the production VM (observed 2026-11-26)
All by other Claude sessions of the same login, launched from VS Code terminals; none by the stack.

| Workload | Evidence | Memory/disk cost |
|---|---|---|
| Rust gate: `docker run --rm --name rtc-rust-gate --cpus 8 --memory 12g ... cargo check/clippy/test -p ws-gateway -p messaging-svc` on `rust:trixie`, `apt-get install` on every run | `docker ps`, process tree | allowed up to **12 GiB**; `CARGO_BUILD_JOBS=4` |
| Earlier Rust test runs | `busy_allen` (`CARGO_BUILD_JOBS=4`) at the 06:07 OOM | ~1.6 GiB seen |
| Go: `golang:1.26-alpine` containers running `gofmt`, `go build ./...`, `go vet`, `go test` on `services/messaging-svc` (new random-named container every few minutes: `sad_raman`, `quirky_agnesi`, `confident_keller`, `goofy_burnell`, `charming_bell`, `funny_kirch`...) | `docker ps -a`, parent chain to `claude --resume` | 100-260 MiB each, bursts of CPU |
| Scratch Postgres `lifecycle-pg` on private network `lc-net` | `docker ps` | ~60 MiB, isolated from prod |
| Node: `npm ci` (1,542 packages) into `/tmp/.../scratchpad/js` (copy of the JS workspace), vitest; two `npm exec tsx src/index.ts` | `npmci.log`, `ps` | **~2 GiB of RAM-backed tmpfs** |
| Docker volumes `lc-target` **7.3 GB**, `lc-cargo`, `lc-rustup`, `lc-gomod`, `rtc-target` | `docker system df -v` | disk, not RAM (disk is fine: 24% used) |
| Editors/agents: 4-5 VS Code server node processes (150-410 MiB each), ~6 `claude` processes (~300 MiB each) | `ps` | ~3 GiB |
| `/tmp` is a **20 GB tmpfs** on a VM whose RAM has ranged 13-40 GiB | `df -t tmpfs` | peaked at 4.4 GiB used |
| Tooling that builds on the host by design: `rust-services/tools/dev/cargo.sh` (default `--memory 10g --cpus 8`), `make prod-build` | repo | up to 10 GiB |

Positives worth keeping: the other sessions already isolate themselves from production data (own Docker network,
throwaway Postgres, repo mounted read-only for Rust). They are not reaching prod databases. The problem is
the **shared RAM and CPU**, not data access.

## Recommendation: move builds and tests off this host
1. **GitHub Actions already defines the suites** (`.github/workflows/ci.yml`: pytest, `go test -race`, integration,
   vitest, doc-converter, migration back-compat; `rust-services.yml`: Rust checks) on GitHub-hosted runners. Make a
   green run on a pushed branch the gate for "tested", and stop re-running them on prod.
2. **Add a dev/build host** for the interactive loop (compile-test-fix), e.g. a separate VM with its own memory
   policy, 16+ vCPU and 32 GiB, holding the cargo target dirs, Go module cache and `node_modules`. Point the
   developers' Docker at it with a Docker context (`docker context create build --docker host=ssh://dev-build`)
   so `docker run golang ...` lands there, not here.
3. **Jenkins `build-vm`** (already specified in the `Jenkinsfile` header: docker + buildx + node + trivy) becomes the
   only place images are built; `make prod-build` on the prod host should be retired in favour of pulling
   digest-pinned images (the release pipeline's design).
4. **New CI job** `infra-policy.yml` (added) runs the resource-policy check, the VM monitor tests and the
   Prometheus rule tests on hosted runners, so none of that needs this VM either.

## Until that exists: guard rails (need a decision; none applied)
- A session should run `scripts/vm-memory-monitor.sh --status` before any build and not start one when the level
  is not `ok` or the balloon is reclaiming (`reclaim > 0` GiB/min).
- `/tmp`: either mount it with a size cap that matches reality (`tmpfs size=2G`) or move it to disk (`systemctl mask tmp.mount`).
  A 20 GB tmpfs on a shrinkable VM is an invitation to fill RAM.
- Optional: run non-production workloads in their own systemd slice (e.g. `dev.slice` with `MemoryHigh`) so builds are
  reclaimed before production is. That is a limit on *dev* work, not on production services, and still needs a decision.
- Do not put copies of `.env`/`.env.prod` in scratch directories (see the credential assessment).

## Application test validation (the Phase 7 ask)
The required suites and where each already runs:

| Suite | Where it exists | Status in this session |
|---|---|---|
| Go tests | `ci.yml` `test-go`, `test-go-integration`, `test-go-s3` (`go test -race`) | **not run** (no runner reachable; `go` not installed here; not installing it) |
| Python tests | `ci.yml` `test-python`, `test-python-shared`, `test-integration` (pytest) | **not run** |
| Rust tests | `rust-services.yml` (`checks`, `doc-converter`, `shared-crates`, `sticky-relay`) | **not run** |
| Frontend tests | `ci.yml` `test-js` (vitest) | **not run** |
| Prometheus rule tests | **no workflow ran them before**; `infra-policy.yml` `prometheus-rules` now does (`promtool check/test rules`); new tests in `tests/rules/vm_memory_rules.test.yml` | **not run** (promtool unavailable) |
| Compose overlay validation | `infra-policy.yml` `resource-policy` (`scripts/check-resource-policy.py`) | **run locally: 13/13 pass; mutation-tested** |
| VM monitor fixtures | `infra-policy.yml` `vm-memory-monitor` | **run locally: 85/85 pass; mutation-tested** |

The workflow file was written without a runner, so its first push may need small fixes (action pins, the promtool
image tag). Running it requires a commit and push, which was not authorized.
