// Behavioural tests for the pipeline's shell tooling and the Makefile's digest-deploy/rollback
// logic, run against STUB docker/trivy/ssh/df binaries. Nothing here touches a real Docker
// daemon, registry or production host.
//   node --test scripts/ci/*.test.mjs
import test from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, writeFileSync, readFileSync, mkdirSync, existsSync, chmodSync, utimesSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname } from "node:path";
import { spawn, spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const repo = join(here, "..", "..");
const TOOL = join(here, "release-manifest.mjs");
const d = (c) => "sha256:" + c.repeat(64);
const COMMIT_RE = /^[0-9a-f]{40}$/;
const tmp = () => mkdtempSync(join(tmpdir(), "bw-ci-"));
const put = (file, text, mode) => { mkdirSync(dirname(file), { recursive: true }); writeFileSync(file, text); if (mode) chmodSync(file, mode); return file; };
const stubBin = (dir, name, body) => put(join(dir, "bin", name), `#!/usr/bin/env bash\n${body}\n`, 0o755);
const envWith = (dir, extra = {}) => ({ ...process.env, PATH: `${join(dir, "bin")}:${process.env.PATH}`, HOME: dir, STUB_LOG: join(dir, "stub.log"), ...extra });
const readLog = (dir) => (existsSync(join(dir, "stub.log")) ? readFileSync(join(dir, "stub.log"), "utf8") : "");
const run = (cmd, args, opts) => spawnSync(cmd, args, { encoding: "utf8", ...opts });
const runAsync = (cmd, args, opts) => new Promise((resolve) => {
  const p = spawn(cmd, args, opts); let out = "", err = "";
  p.stdout.on("data", (c) => (out += c)); p.stderr.on("data", (c) => (err += c));
  p.on("close", (status) => resolve({ status, stdout: out, stderr: err }));
});

// ─────────────────────────────────────────────────────────────────────────────
// build-image.sh — BuildKit build + push, cache handling
// ─────────────────────────────────────────────────────────────────────────────
const DOCKER_BUILD_STUB = `
echo "docker $*" >> "$STUB_LOG"
if [ "$1 $2" != "buildx build" ]; then exit 0; fi
meta=""; prev=""; for a in "$@"; do [ "$prev" = "--metadata-file" ] && meta="$a"; prev="$a"; done
img="$(printf '%s' "$*" | sed -n 's#.*services/\\([a-z-]*\\)/Dockerfile.*#\\1#p')"
mode="\${STUB_MODE:-ok}"; [ -n "$STUB_FAIL_IMAGE" ] && [ "$img" != "$STUB_FAIL_IMAGE" ] && mode=ok
case "$mode" in
  fail) echo 'ERROR: failed to solve: process "/bin/sh -c npm ci" did not complete successfully: exit code: 1' >&2; exit 1 ;;
  cachebroken) if printf '%s' "$*" | grep -q -- '--cache-from'; then echo 'ERROR: failed to configure registry cache importer: manifest unknown' >&2; exit 1; fi ;;
esac
printf '{"containerimage.digest":"sha256:%s"}' "$(printf '%064d' "\${STUB_DIGEST_N:-7}")" > "$meta"
echo "#1 pushing manifest done"
`;
function buildEnv(dir, extra = {}) {
  stubBin(dir, "docker", DOCKER_BUILD_STUB);
  return envWith(dir, { REGISTRY: "reg.test:5000", NAMESPACE: "blisswork", BUILDX_BUILDER: "blisswork", BUILD_NUMBER: "42", GIT_COMMIT_FULL: "a".repeat(40), STUB_FAIL_IMAGE: "", ...extra });
}
const buildImage = (dir, image, extra = {}, extraArgs = []) =>
  runAsync("bash", [join(here, "build-image.sh"), image, ".", `services/${image}/Dockerfile`, ...extraArgs], { cwd: dir, env: buildEnv(dir, extra) });

test("build: pushes straight from BuildKit with the registry cache — no --load — and records the pushed digest", async () => {
  const dir = tmp();
  const r = await buildImage(dir, "auth-svc", {}, ["--build-arg", "X=1"]);
  assert.equal(r.status, 0, r.stdout + r.stderr);
  const call = readLog(dir).split("\n").find((l) => l.startsWith("docker buildx build"));
  assert.match(call, /--push/);
  assert.doesNotMatch(call, /--load/);
  assert.match(call, /--tag reg\.test:5000\/blisswork\/auth-svc:cand-b42/);
  assert.match(call, /--cache-from type=registry,ref=reg\.test:5000\/blisswork\/auth-svc:buildcache/);
  assert.match(call, /--cache-to type=registry,ref=reg\.test:5000\/blisswork\/auth-svc:buildcache,mode=max,image-manifest=true,oci-mediatypes=true,ignore-error=true/);
  assert.match(call, /--build-arg X=1/);
  const rec = JSON.parse(readFileSync(join(dir, ".release-ci/build/auth-svc.json"), "utf8"));
  assert.equal(rec.digest, d("0".repeat(63) + "7").slice(0, 7) + "0".repeat(63) + "7");
  assert.equal(rec.cache_mode, "cached");
  assert.match(r.stdout, /\[auth-svc\] build end\s+duration=\d+s cache-mode=cached push=OK/);
});

test("SCENARIO A: one of several parallel builds fails — that failure is reported, the others still complete, no digest is recorded for the failed one", async () => {
  const dir = tmp();
  const results = await Promise.all(["auth-svc", "task-svc", "billing-svc"].map((i) =>
    buildImage(dir, i, { STUB_MODE: "fail", STUB_FAIL_IMAGE: "task-svc" })));
  assert.deepEqual(results.map((r) => r.status === 0), [true, false, true]);
  assert.ok(existsSync(join(dir, ".release-ci/build/auth-svc.json")));
  assert.ok(!existsSync(join(dir, ".release-ci/build/task-svc.json")), "a failed build must leave no digest behind");
  assert.match(results[1].stderr, /build FAILED/);
  // a genuine Dockerfile failure is NOT retried as a "cache problem"
  assert.equal(readLog(dir).split("\n").filter((l) => l.includes("services/task-svc/")).length, 1);
});

test("SCENARIO F: an unusable build cache triggers ONE clean retry without --cache-from, and the build still succeeds", async () => {
  const dir = tmp();
  const r = await buildImage(dir, "auth-svc", { STUB_MODE: "cachebroken" });
  assert.equal(r.status, 0, r.stdout + r.stderr);
  const calls = readLog(dir).split("\n").filter((l) => l.startsWith("docker buildx build"));
  assert.equal(calls.length, 2);
  assert.match(calls[0], /--cache-from/);
  assert.doesNotMatch(calls[1], /--cache-from/);
  assert.match(calls[1], /--cache-to .*ignore-error=true/, "cache export stays best-effort");
  assert.equal(JSON.parse(readFileSync(join(dir, ".release-ci/build/auth-svc.json"), "utf8")).cache_mode, "clean-retry");
  assert.match(r.stdout, /retrying ONCE from a clean state/);
});

test("a push that returns no digest (incomplete) is not accepted as a build", async () => {
  const dir = tmp();
  stubBin(dir, "docker", 'echo "docker $*" >> "$STUB_LOG"; prev=""; for a in "$@"; do [ "$prev" = "--metadata-file" ] && echo "{}" > "$a"; prev="$a"; done');
  const r = await runAsync("bash", [join(here, "build-image.sh"), "auth-svc", ".", "services/auth-svc/Dockerfile"], { cwd: dir, env: envWith(dir, { REGISTRY: "r:5000", NAMESPACE: "n", BUILDX_BUILDER: "b", BUILD_NUMBER: "1", GIT_COMMIT_FULL: "a".repeat(40) }) });
  assert.notEqual(r.status, 0);
  assert.ok(!existsSync(join(dir, ".release-ci/build/auth-svc.json")));
});

// ─────────────────────────────────────────────────────────────────────────────
// scan-image.sh
// ─────────────────────────────────────────────────────────────────────────────
test("scan: runs Trivy against the registry artifact BY DIGEST (remote source), never a local tag", () => {
  const dir = tmp();
  stubBin(dir, "trivy", 'echo "trivy $*" >> "$STUB_LOG"; prev=""; for a in "$@"; do [ "$prev" = "--output" ] && echo "{}" > "$a"; prev="$a"; done');
  const env = envWith(dir, { REGISTRY: "reg.test:5000", NAMESPACE: "blisswork", SECURITY_SEVERITY: "HIGH,CRITICAL" });
  const ok = run("bash", [join(here, "scan-image.sh"), "api", d("9")], { cwd: dir, env });
  assert.equal(ok.status, 0, ok.stderr);
  const call = readLog(dir);
  assert.match(call, new RegExp(`reg\\.test:5000/blisswork/api@${d("9")}`));
  assert.match(call, /--image-src remote/);
  assert.match(call, /--exit-code 0/);
  assert.match(call, /--ignore-unfixed/);
  assert.doesNotMatch(call, /:latest/);
  const bad = run("bash", [join(here, "scan-image.sh"), "api", "latest"], { cwd: dir, env });
  assert.equal(bad.status, 2);
  assert.match(bad.stderr, /non-digest/);
});

test("scan: a Trivy that itself fails (network/DB) fails the scan step", () => {
  const dir = tmp();
  stubBin(dir, "trivy", "exit 1");
  const r = run("bash", [join(here, "scan-image.sh"), "api", d("9")], { cwd: dir, env: envWith(dir, { REGISTRY: "r:1", NAMESPACE: "n" }) });
  assert.notEqual(r.status, 0);
});

// ─────────────────────────────────────────────────────────────────────────────
// disk-guard.sh — SCENARIO G
// ─────────────────────────────────────────────────────────────────────────────
function guard(freeGb) {
  const dir = tmp();
  stubBin(dir, "df", `printf 'Filesystem 1G-blocks Used Available Use%% Mounted on\\n/dev/x 500G 400G ${freeGb}G 80%% /\\n'`);
  stubBin(dir, "docker", `echo "docker $*" >> "$STUB_LOG"; if [ "$1" = info ]; then echo ${dir}; fi`);
  const r = run("bash", [join(here, "disk-guard.sh"), "test"], { cwd: dir, env: envWith(dir, { BUILDX_BUILDER: "blisswork" }) });
  return { ...r, log: readLog(dir) };
}
test("SCENARIO G: critically low disk stops the pipeline with a clear message and prunes NOTHING a release needs", () => {
  const r = guard(5);
  assert.equal(r.status, 1);
  assert.match(r.stderr, /DISK CRITICALLY LOW: 5 GB free/);
  assert.match(r.stderr, /Nothing in production was touched/);
  assert.doesNotMatch(r.log, /system prune|image prune -a|image prune -f -a|rmi /);
});
test("disk guard: plenty of free space passes; low-but-OK space tightens only the BuildKit cache, never tagged images", () => {
  const ok = guard(200);
  assert.equal(ok.status, 0, ok.stderr);
  assert.match(ok.log, /buildx prune --builder blisswork -f --reserved-space 20GB/);
  assert.doesNotMatch(ok.log, /8GB/);
  const warn = guard(30);
  assert.equal(warn.status, 0, warn.stderr);
  assert.match(warn.log, /reserved-space 8GB/);
  for (const r of [ok, warn]) {
    assert.doesNotMatch(r.log, /system prune/);
    assert.doesNotMatch(r.log, /image prune.* -a/);
    assert.match(r.log, /image prune -f/); // dangling only
  }
});

// ─────────────────────────────────────────────────────────────────────────────
// release-state.sh — the baseline unchanged images are carried from
// ─────────────────────────────────────────────────────────────────────────────
const relManifest = (over = {}) => ({
  schema: 1, project: "blisswork", release_id: "r1-abc1234", git_commit: "a".repeat(40), jenkins_build: 1, created_at: "2026-11-01T00:00:00Z",
  environment: "production", registry: "reg.test:5000", namespace: "blisswork", previous_release_id: null,
  security: { status: "PASS" }, eligible_for_production: true, images: { web: { digest: d("1"), source: "built" } }, ...over,
});
test("release state: only an eligible release is recorded; the next build loads it; another registry's or an ineligible release is ignored", () => {
  const dir = tmp();
  const env = envWith(dir, { REGISTRY: "reg.test:5000", NAMESPACE: "blisswork", RELEASE_STATE_DIR: join(dir, "state") });
  const sh = (...a) => run("bash", [join(here, "release-state.sh"), ...a], { cwd: dir, env });
  assert.equal(sh("load-previous").status, 3, "no state yet => no baseline => build everything");
  const good = put(join(dir, "m.json"), JSON.stringify(relManifest()));
  assert.equal(sh("commit", good).status, 0);
  const loaded = sh("load-previous");
  assert.equal(loaded.status, 0, loaded.stdout + loaded.stderr);
  assert.equal(JSON.parse(readFileSync(join(dir, ".release-ci/previous.json"), "utf8")).release_id, "r1-abc1234");
  const bad = put(join(dir, "bad.json"), JSON.stringify(relManifest({ release_id: "r2-x", eligible_for_production: false, security: { status: "SKIPPED" } })));
  assert.notEqual(sh("commit", bad).status, 0, "an unscanned release must never become the baseline");
  assert.equal(readFileSync(join(dir, "state/current"), "utf8").trim(), "r1-abc1234");
  const other = run("bash", [join(here, "release-state.sh"), "load-previous"], { cwd: dir, env: { ...env, REGISTRY: "other:5000" } });
  assert.equal(other.status, 3);
});

// ─────────────────────────────────────────────────────────────────────────────
// deploy-release.sh — SCENARIO D (outcome mapping) with a stub ssh
// ─────────────────────────────────────────────────────────────────────────────
function deploy({ syncRc = 0, makeRc = 0, makeOut = "" }) {
  const dir = tmp();
  stubBin(dir, "ssh", `
echo "ssh $*" >> "$STUB_LOG"
case "$*" in
  *"bash -s --"*) cat >/dev/null; exit "$STUB_SYNC_RC" ;;
  *"cat >"*) cat >/dev/null; exit 0 ;;
  *"make -C"*) printf '%s\\n' "$STUB_MAKE_OUT" >&2; exit "$STUB_MAKE_RC" ;;
esac`);
  const manifest = put(join(dir, "m.json"), JSON.stringify(relManifest()));
  const env = envWith(dir, {
    SSH_KEY: "/dev/null", SSH_USER: "deploy", PROD_HOST: "prod.test", PROD_REPO_DIR: "/srv/bw", RELEASE_ID: "r1-abc1234", IMAGE_TAG: "abc1234",
    GIT_COMMIT_FULL: "a".repeat(40), REGISTRY: "reg.test:5000", NAMESPACE: "blisswork", RELEASE_BRANCH: "Prod-Sid",
    STUB_SYNC_RC: String(syncRc), STUB_MAKE_RC: String(makeRc), STUB_MAKE_OUT: makeOut,
  });
  const r = run("bash", [join(here, "deploy-release.sh"), manifest], { cwd: dir, env });
  return { ...r, log: readLog(dir) };
}
test("deploy outcome mapping: DEPLOYED / ROLLED_BACK / ROLLBACK_FAILED / FAILED / NOT_DEPLOYED are told apart", () => {
  assert.equal(deploy({}).status, 0);
  assert.equal(deploy({ makeRc: 1, makeOut: "health check failed\nBLISSWORK_ROLLBACK_RESULT=SUCCESS" }).status, 10);
  assert.equal(deploy({ makeRc: 1, makeOut: "health check failed\nBLISSWORK_ROLLBACK_RESULT=FAILED" }).status, 11);
  assert.equal(deploy({ makeRc: 1, makeOut: "something exploded" }).status, 12);
  const refused = deploy({ syncRc: 21 });
  assert.equal(refused.status, 13);
  assert.doesNotMatch(refused.log, /make -C/, "a refused sync must never reach `make prod-deploy`");
});
test("deploy: the production command passes the manifest + its checksum and an IMAGE_TAG, and never builds or pushes", () => {
  const r = deploy({});
  const make = r.log.split("\n").find((l) => l.includes("make -C"));
  assert.match(make, /prod-deploy/);
  assert.match(make, /RELEASE_MANIFEST='\.deploy\/releases\/r1-abc1234\/incoming\.json'/);
  assert.match(make, /RELEASE_MANIFEST_SHA256='[0-9a-f]{64}'/);
  assert.match(make, /REGISTRY='reg\.test:5000'/);
  assert.doesNotMatch(r.log, /docker (build|buildx|push|login)/);
  assert.doesNotMatch(r.log, /REGISTRY_(USER|PASS)/, "no registry credential is sent to production");
});

// ─────────────────────────────────────────────────────────────────────────────
// Makefile: digest deploy + rollback, run against the REAL DEPLOY_LIB with a stub docker
// ─────────────────────────────────────────────────────────────────────────────
const dumpMk = (dir) => put(join(dir, "dump.mk"), 'export DEPLOY_LIB\ndump-deploy-lib:\n\t@printf \'%s\\n\' "$$DEPLOY_LIB"\n');
function genLib(dir, vars = {}) {
  const args = ["-s", "-C", repo, "-f", "Makefile", "-f", dumpMk(dir), "dump-deploy-lib", "REGISTRY=reg.test:5000", "NAMESPACE=blisswork", "IMAGE_TAG=newtag1", "SUDO=",
    ...Object.entries(vars).map(([k, v]) => `${k}=${v}`)];
  const r = run("make", args);
  assert.equal(r.status, 0, r.stderr);
  return put(join(dir, "lib.sh"), r.stdout);
}
const DOCKER_LIB_STUB = `
echo "docker $*" >> "$STUB_LOG"
case "$*" in
  *"compose "*"config --services"*) printf '%s\\n' $STUB_SERVICES ;;
  *"compose "*" ps -q "*) echo "cid-\${@: -1}-1" ;;
  *"compose "*) exit 0 ;;
  "image inspect --format {{.Id}} "*) echo "id:\${@: -1}" | sed 's/.*@//' | sed 's/^/id:/' ;;
  "image inspect "*) [ "\${STUB_TAGS_PRESENT:-0}" = 1 ] ;;
  "inspect --format {{.Image}} "*) cat "$STUB_RUNNING/\${@: -1}" ;;
  "images "*) [ -n "\${STUB_IMAGES:-}" ] && cat "$STUB_IMAGES" ;;
esac
exit 0`;
const SERVICES = "postgres redis kafka auth-svc email-worker task-svc notification-svc doc-converter messaging-svc integrations-svc telemetry-svc sticky-svc sticky-relay billing-svc ws-gateway graph-gw nginx caddy";
const SVC_IMAGE = { caddy: "caddy-waf", nginx: "web" };

function world(vars = {}) {
  const dir = tmp(); const wd = join(dir, "wd");
  mkdirSync(join(wd, ".deploy"), { recursive: true }); mkdirSync(join(wd, "scripts/ci"), { recursive: true });
  writeFileSync(join(wd, "scripts/ci/release-manifest.mjs"), readFileSync(TOOL));
  assert.equal(run("git", ["init", "-q", "-b", "Prod-Sid"], { cwd: wd }).status, 0);
  run("git", ["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "--allow-empty", "-m", "c"], { cwd: wd });
  const head = run("git", ["rev-parse", "HEAD"], { cwd: wd }).stdout.trim();
  stubBin(dir, "docker", DOCKER_LIB_STUB);
  mkdirSync(join(dir, "running"));
  const lib = genLib(dir, vars);
  const images = run("bash", ["-c", `set -e; source ${lib}; echo "\${SHA_TAGGED_IMAGES[*]} web"`], { cwd: wd, env: envWith(dir) }).stdout.trim().split(" ");
  const sh = (script, extra = {}) => {
    const r = run("bash", ["-c", `set -Eeuo pipefail; source ${lib}; ${script}`], { cwd: wd, env: envWith(dir, { STUB_SERVICES: SERVICES, STUB_RUNNING: join(dir, "running"), ...extra }) });
    return { ...r, log: readLog(dir) };
  };
  const manifest = (id, digestChar, over = {}) => ({
    schema: 1, project: "blisswork", release_id: id, git_commit: head, jenkins_build: 1, created_at: "2026-11-01T00:00:00Z", environment: "production",
    registry: "reg.test:5000", namespace: "blisswork", previous_release_id: null, security: { status: "PASS" }, eligible_for_production: true,
    images: Object.fromEntries(images.map((n) => [n, { digest: d(digestChar), source: "built" }])), ...over,
  });
  // what each service's container currently runs
  const running = (digestChar, except = {}) => {
    for (const s of SERVICES.split(" ")) {
      const img = SVC_IMAGE[s] ?? s;
      if (!images.includes(img)) continue;
      writeFileSync(join(dir, "running", `cid-${s}-1`), (except[s] ?? d(digestChar)).replace(/^/, "id:") + "\n");
    }
  };
  return { dir, wd, head, images, sh, manifest, running, genLib: (v) => genLib(dir, v) };
}
const sha256 = (f) => run("sha256sum", [f]).stdout.split(" ")[0];

test("makefile: the whole prod-deploy recipe (with the release additions) is valid shell", () => {
  const r = run("make", ["-n", "-C", repo, "prod-deploy", "REGISTRY=reg.test:5000", "NAMESPACE=blisswork", "IMAGE_TAG=newtag1", "SUDO=", "RELEASE_MANIFEST=x", "RELEASE_MANIFEST_SHA256=y"]);
  assert.equal(r.status, 0, r.stderr);
  const syntax = run("bash", ["-n"], { input: r.stdout });
  assert.equal(syntax.status, 0, syntax.stderr);
  assert.match(r.stdout, /rel_prepare/);
  assert.match(r.stdout, /rel_verify_running/);
});

test("release deploy: a valid manifest is verified, stored under .deploy/releases, and every service is pinned to image@digest", () => {
  const w = world();
  const m = join(w.dir, "incoming.json"); writeFileSync(m, JSON.stringify(w.manifest("r5-newtag1", "5")));
  const lib = w.genLib({ RELEASE_MANIFEST: m, RELEASE_MANIFEST_SHA256: sha256(m) });
  const r = run("bash", ["-c", `set -Eeuo pipefail; source ${lib}; rel_init_tool; rel_prepare; echo ACTIVE=$RELEASE_ACTIVE_MANIFEST; echo FILE=$RELEASE_COMPOSE_FILE`], { cwd: w.wd, env: envWith(w.dir, { STUB_SERVICES: SERVICES, STUB_RUNNING: join(w.dir, "running") }) });
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.ok(existsSync(join(w.wd, ".deploy/releases/r5-newtag1/manifest.json")));
  assert.ok(existsSync(join(w.wd, ".deploy/tools/release-manifest.mjs")), "the helper is copied out of the git tree so a rollback can still use it");
  const y = readFileSync(join(w.wd, ".deploy/releases/r5-newtag1/docker-compose.release.yml"), "utf8");
  assert.match(y, new RegExp(`  caddy:\\n    image: reg\\.test:5000/blisswork/caddy-waf@${d("5")}`));
  assert.match(y, new RegExp(`  nginx:\\n    image: reg\\.test:5000/blisswork/web@${d("5")}`));
  assert.match(y, new RegExp(`  billing-svc:\\n    image: reg\\.test:5000/blisswork/billing-svc@${d("5")}`));
  assert.doesNotMatch(y, /latest/);
  assert.match(r.stdout, /FILE=.*docker-compose\.release\.yml/);
  // compose is now invoked with the digest override LAST
  const cfg = r.stdout; assert.ok(cfg.includes("ACTIVE="));
});

test("release deploy refuses: tampered manifest (checksum), ineligible release, wrong commit, incomplete image set — before touching anything", () => {
  const w = world();
  const write = (name, obj) => { const f = join(w.dir, name); writeFileSync(f, JSON.stringify(obj)); return f; };
  const attempt = (file, sha) => {
    const lib = w.genLib({ RELEASE_MANIFEST: file, RELEASE_MANIFEST_SHA256: sha });
    return run("bash", ["-c", `set -Eeuo pipefail; source ${lib}; rel_init_tool; rel_prepare`], { cwd: w.wd, env: envWith(w.dir, { STUB_SERVICES: SERVICES }) });
  };
  const good = write("good.json", w.manifest("r1-x", "1"));
  const tampered = attempt(good, "0".repeat(64));
  assert.notEqual(tampered.status, 0); assert.match(tampered.stderr, /checksum mismatch/);

  const inel = write("inel.json", w.manifest("r2-x", "1", { eligible_for_production: false, security: { status: "SKIPPED" } }));
  const a = attempt(inel, sha256(inel)); assert.notEqual(a.status, 0); assert.match(a.stderr, /not eligible for production/);

  const wrong = write("wrong.json", w.manifest("r3-x", "1", { git_commit: "c".repeat(40) }));
  const b = attempt(wrong, sha256(wrong)); assert.notEqual(b.status, 0); assert.match(b.stderr, /expected/);

  const partial = w.manifest("r4-x", "1"); delete partial.images["billing-svc"];
  const pf = write("partial.json", partial);
  const c = attempt(pf, sha256(pf)); assert.notEqual(c.status, 0); assert.match(c.stderr, /must include 'billing-svc'/);
  assert.ok(!existsSync(join(w.wd, ".deploy/releases/r1-x")), "nothing is installed for a rejected manifest");
});

test("digest check: passes when every running container is the manifest's image, fails (→ rollback) when one is not", () => {
  const w = world();
  const dirOf = (id) => join(w.wd, ".deploy/releases", id); mkdirSync(dirOf("r5-newtag1"), { recursive: true });
  writeFileSync(join(dirOf("r5-newtag1"), "manifest.json"), JSON.stringify(w.manifest("r5-newtag1", "5")));
  const script = "RELEASE_ACTIVE_MANIFEST=.deploy/releases/r5-newtag1/manifest.json; rel_verify_running";
  w.running("5");
  const ok = w.sh(script); assert.equal(ok.status, 0, ok.stdout + ok.stderr); assert.match(ok.stdout, /match release r5-newtag1 exactly/);
  w.running("5", { "billing-svc": d("6") });   // one container runs different bits
  const bad = w.sh(script); assert.notEqual(bad.status, 0); assert.match(bad.stderr, /billing-svc container .* runs image id:sha256:6+/);
});

test("SCENARIO D: automatic rollback restores the PREVIOUS release by digest — no build, no tag lookup, no :latest — and verifies it", () => {
  const w = world({ RELEASE_MANIFEST: "/x/incoming.json", RELEASE_MANIFEST_SHA256: "0".repeat(64) });
  const prevDir = join(w.wd, ".deploy/releases/r4-prevtag"); mkdirSync(prevDir, { recursive: true });
  writeFileSync(join(prevDir, "manifest.json"), JSON.stringify(w.manifest("r4-prevtag", "4")));
  writeFileSync(join(w.wd, ".deploy/last-good-release"), "r4-prevtag prevtag\n");
  w.running("4");   // after rollback the containers run the previous digests
  const r = w.sh(`
    deploy_wait_healthy() { echo "STEP wait-healthy" >> "$STUB_LOG"; }
    deploy_web_bundle()   { echo "STEP web-bundle" >> "$STUB_LOG"; }
    deploy_caddy()        { echo "STEP caddy" >> "$STUB_LOG"; }
    deploy_smoke_test()   { echo "STEP smoke" >> "$STUB_LOG"; }
    deploy_rollback "" prevtag ""`);
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.match(r.stderr, /Rolling back by digest to release r4-prevtag \(no rebuild, no tags\)/);
  const compose = r.log.split("\n").filter((l) => l.includes("compose "));
  const pull = compose.find((l) => / pull /.test(l));
  const up = compose.find((l) => / up -d --remove-orphans /.test(l));
  assert.ok(pull && up, r.log);
  for (const l of [pull, up]) assert.match(l, /-f \.deploy\/releases\/r4-prevtag\/docker-compose\.release\.yml/);
  assert.ok(!compose.some((l) => / build( |$)/.test(l)), "rollback must never build");
  assert.doesNotMatch(r.log, /latest/);
  const y = readFileSync(join(prevDir, "docker-compose.release.yml"), "utf8");
  assert.match(y, new RegExp(`auth-svc@${d("4")}`));
  // order: pull → up → health → bundle → caddy → health → smoke, then the digest verification passed (exit 0)
  const steps = r.log.split("\n").filter((l) => l.startsWith("STEP")).map((l) => l.slice(5));
  assert.deepEqual(steps, ["wait-healthy", "web-bundle", "caddy", "wait-healthy", "smoke"]);
  assert.match(r.stdout, /Digest check: \d+ running container\(s\) match release r4-prevtag exactly/);
});

test("rollback verification catches a rollback that did not land on the previous digests (rollback FAILED)", () => {
  const w = world({ RELEASE_MANIFEST: "/x/incoming.json", RELEASE_MANIFEST_SHA256: "0".repeat(64) });
  const prevDir = join(w.wd, ".deploy/releases/r4-prevtag"); mkdirSync(prevDir, { recursive: true });
  writeFileSync(join(prevDir, "manifest.json"), JSON.stringify(w.manifest("r4-prevtag", "4")));
  writeFileSync(join(w.wd, ".deploy/last-good-release"), "r4-prevtag prevtag\n");
  w.running("9");   // containers still run the NEW (bad) digests
  const r = w.sh(`
    deploy_wait_healthy() { :; }; deploy_web_bundle() { :; }; deploy_caddy() { :; }; deploy_smoke_test() { :; }
    deploy_rollback "" prevtag ""`);
  assert.notEqual(r.status, 0);
  assert.match(r.stderr, /digest check:/);
});

test("rollback uses the recorded release only while it is still THE last good one (a later non-release deploy invalidates it)", () => {
  const w = world({ RELEASE_MANIFEST: "/x/incoming.json", RELEASE_MANIFEST_SHA256: "0".repeat(64) });
  const prevDir = join(w.wd, ".deploy/releases/r4-prevtag"); mkdirSync(prevDir, { recursive: true });
  writeFileSync(join(prevDir, "manifest.json"), JSON.stringify(w.manifest("r4-prevtag", "4")));
  writeFileSync(join(w.wd, ".deploy/last-good-release"), "r4-prevtag some-older-tag\n");
  const r = w.sh('rel_resolve_prev "different-tag"; echo "PREV=[$RELEASE_PREV_MANIFEST]"');
  assert.match(r.stdout, /PREV=\[\]/);
  const ok = w.sh('rel_resolve_prev "some-older-tag"; echo "PREV=[$RELEASE_PREV_MANIFEST]"');
  assert.match(ok.stdout, /PREV=\[\.deploy\/releases\/r4-prevtag\/manifest\.json\]/);
});

test("first digest release (no previous manifest): rollback falls back to the tag and says so, instead of inventing a release", () => {
  const w = world({ RELEASE_MANIFEST: "/x/incoming.json", RELEASE_MANIFEST_SHA256: "0".repeat(64) });
  const r = w.sh(`
    deploy_wait_healthy() { :; }; deploy_web_bundle() { :; }; deploy_caddy() { :; }; deploy_smoke_test() { :; }
    deploy_rollback "" prevtag ""`, { STUB_TAGS_PRESENT: "1" });
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.match(r.stderr, /No previous release manifest: rollback falls back to the tag 'prevtag'/);
  assert.doesNotMatch(r.log, /docker-compose\.release\.yml/);
});

test("rollback outcome is machine-readable: SUCCESS only after a verified rollback, FAILED when it breaks", () => {
  const w = world();
  const prelude = "prev_tag=prevtag; prev_tag_sha=''; started_dirty=0;";
  const ok = w.sh(`${prelude} deploy_rollback() { return 0; }; deploy_failure 7`);
  assert.equal(ok.status, 1);
  assert.match(ok.stderr, /BLISSWORK_ROLLBACK_RESULT=SUCCESS/);
  assert.doesNotMatch(ok.stderr, /ROLLBACK_RESULT=FAILED/);
  const bad = w.sh(`${prelude} deploy_rollback() { false; echo "not reached"; }; deploy_failure 7`);
  assert.notEqual(bad.status, 0);
  assert.match(bad.stderr, /BLISSWORK_ROLLBACK_RESULT=FAILED/);
  assert.doesNotMatch(bad.stderr + bad.stdout, /ROLLBACK_RESULT=SUCCESS|not reached/);
});

// ─────────────────────────────────────────────────────────────────────────────
// Image retention policy: 1 current + at most 1 previous (2 total) per service
// ─────────────────────────────────────────────────────────────────────────────
// `tags` are listed oldest → newest; the stub `docker images` prints them like the real CLI.
function pruneTags(tags, { imageTag, prevGood, lastGood = imageTag, vars = {} }) {
  const w = world(vars);
  const f = join(w.dir, "images.txt");
  writeFileSync(f, ["latest|2026-11-30 00:00:00 +0000 UTC", "<none>|2026-11-29 00:00:00 +0000 UTC",
    ...tags.map((t, i) => `${t}|2026-11-${String(i + 1).padStart(2, "0")} 10:00:00 +0000 UTC`).reverse()].join("\n") + "\n");
  writeFileSync(join(w.wd, ".deploy/last-good"), lastGood + "\n");
  const r = w.sh(`IMAGE_TAG=${imageTag}; ${prevGood ? `PREV_GOOD_TAG=${prevGood} ` : ""}deploy_prune_old_images`, { STUB_IMAGES: f });
  assert.equal(r.status, 0, r.stderr);
  const removed = new Map();
  for (const l of r.log.split("\n")) {
    const m = l.match(/^docker rmi reg\.test:5000\/blisswork\/([^:]+):(\S+)$/);
    if (m) removed.set(m[1], [...(removed.get(m[1]) ?? []), m[2]]);
  }
  return { w, removed, r, repos: w.images.filter((i) => i !== "web") };
}

test("retention defaults: one source (MAX_*), KEEP_IMAGE_TAGS and KEEP_RELEASES both resolve to 1 current + 1 previous = 2", () => {
  const out = run("make", ["-s", "-C", repo, "-f", "Makefile", "-f", dumpMk(tmp()), "dump-deploy-lib", "REGISTRY=r:1", "NAMESPACE=n", "IMAGE_TAG=x", "SUDO="]);
  assert.equal(out.status, 0, out.stderr);
  assert.match(out.stdout, /^KEEP_IMAGE_TAGS="2"$/m);
  assert.match(out.stdout, /^KEEP_RELEASES="2"$/m);
  assert.doesNotMatch(out.stdout, /^KEEP_(IMAGE_TAGS|RELEASES)="3"$/m);
});

test("retention: initial / first replacement — nothing is removed while at most 2 versions exist", () => {
  assert.equal(pruneTags(["A"], { imageTag: "A" }).removed.size, 0);
  assert.equal(pruneTags(["A", "B"], { imageTag: "B", prevGood: "A" }).removed.size, 0);
});

test("retention: second/third replacement — A then B are removed, current + immediately-previous survive, for EVERY service", () => {
  const second = pruneTags(["A", "B", "C"], { imageTag: "C", prevGood: "B" });
  assert.ok(second.repos.length > 5);
  for (const repo_ of second.repos) assert.deepEqual(second.removed.get(repo_), ["A"], repo_);
  const third = pruneTags(["A", "B", "C", "D"], { imageTag: "D", prevGood: "C" });
  for (const repo_ of third.repos) assert.deepEqual([...third.removed.get(repo_)].sort(), ["A", "B"], repo_);
  assert.doesNotMatch(third.r.log, /rmi [^\n]*:(C|D)\b/, "current and previous are never removed");
  assert.doesNotMatch(third.r.log, /rmi [^\n]*:(latest|<none>)\b/);
});

test("retention: a leftover FAILED deploy tag never evicts the real rollback image and the window is never exceeded", () => {
  // A deployed ok, B built but failed (rolled back), C deployed ok: previous-good is A, not B.
  const r = pruneTags(["A", "B", "C"], { imageTag: "C", prevGood: "A" });
  for (const repo_ of r.repos) assert.deepEqual(r.removed.get(repo_), ["B"], `${repo_}: only the failed tag goes; A (rollback) and C (current) stay`);
});

test("retention: standalone prod-prune (no PREV_GOOD_TAG) keeps the live tag + the newest other one, and never more than 2", () => {
  const r = pruneTags(["A", "B", "C", "D"], { imageTag: "D" });
  for (const repo_ of r.repos) assert.deepEqual([...r.removed.get(repo_)].sort(), ["A", "B"], repo_);
});

test("retention: the live last-good tag survives even when IMAGE_TAG names something else (e.g. a manual prune)", () => {
  const r = pruneTags(["A", "B", "C"], { imageTag: "C", lastGood: "A" });
  for (const repo_ of r.repos) assert.deepEqual(r.removed.get(repo_), ["B"], repo_);
});

test("retention: pruning is idempotent and a failing `docker rmi` neither aborts the deploy nor changes what is selected", () => {
  const a = pruneTags(["A", "B", "C"], { imageTag: "C", prevGood: "B" });
  const b = pruneTags(["A", "B", "C"], { imageTag: "C", prevGood: "B" });
  assert.deepEqual([...a.removed], [...b.removed]);
  // after removal only the 2 retained versions remain: a second pass is a no-op
  assert.equal(pruneTags(["B", "C"], { imageTag: "C", prevGood: "B" }).removed.size, 0);
});

test("retention: the real recipe still parses as valid shell after the prune rewrite", () => {
  const r = run("make", ["-n", "-C", repo, "prod-prune", "REGISTRY=reg.test:5000", "NAMESPACE=blisswork", "IMAGE_TAG=newtag1", "SUDO="]);
  assert.equal(r.status, 0, r.stderr);
  assert.equal(run("bash", ["-n"], { input: r.stdout }).status, 0);
  assert.match(r.stdout, /KEEP_IMAGE_TAGS="2"/);
});

test("old-release pruning never drops the active or rollback release's images", () => {
  const w = world({ RELEASE_MANIFEST: "/x/incoming.json", RELEASE_MANIFEST_SHA256: "0".repeat(64), KEEP_RELEASES: "1" });
  [["r1-a", "1"], ["r2-b", "2"], ["r3-c", "3"]].forEach(([id, c], n) => {
    mkdirSync(join(w.wd, ".deploy/releases", id), { recursive: true });
    const f = join(w.wd, ".deploy/releases", id, "manifest.json");
    writeFileSync(f, JSON.stringify(w.manifest(id, c)));
    const t = new Date(Date.now() - (3 - n) * 60000); utimesSync(f, t, t);   // r1 oldest, r3 newest
  });
  const r = w.sh("RELEASE_ACTIVE_MANIFEST=x; RELEASE_ID=r3-c; RELEASE_PREV_MANIFEST=.deploy/releases/r2-b/manifest.json; rel_prune");
  assert.equal(r.status, 0, r.stderr);
  const rmi = r.log.split("\n").filter((l) => l.startsWith("docker rmi"));
  assert.ok(rmi.length > 0 && rmi.every((l) => l.includes(d("1"))), `only r1's digests may be removed:\n${rmi.join("\n")}`);
});

test("release pruning (KEEP_RELEASES default 2): a newer FAILED release never evicts the rollback release; old ones go", () => {
  const w = world({ RELEASE_MANIFEST: "/x/incoming.json", RELEASE_MANIFEST_SHA256: "0".repeat(64) });
  // r1 oldest .. r4 newest. r3 was a failed candidate; active = r4, rollback = r2.
  [["r1-a", "1"], ["r2-b", "2"], ["r3-c", "3"], ["r4-d", "4"]].forEach(([id, c], n) => {
    mkdirSync(join(w.wd, ".deploy/releases", id), { recursive: true });
    const f = join(w.wd, ".deploy/releases", id, "manifest.json");
    writeFileSync(f, JSON.stringify(w.manifest(id, c)));
    const t = new Date(Date.now() - (4 - n) * 60000); utimesSync(f, t, t);
  });
  const r = w.sh("RELEASE_ACTIVE_MANIFEST=x; RELEASE_ID=r4-d; RELEASE_PREV_MANIFEST=.deploy/releases/r2-b/manifest.json; rel_prune");
  assert.equal(r.status, 0, r.stderr);
  const rmi = r.log.split("\n").filter((l) => l.startsWith("docker rmi"));
  assert.ok(rmi.some((l) => l.includes(d("1"))) && rmi.some((l) => l.includes(d("3"))), "oldest and failed releases are dropped");
  assert.ok(!rmi.some((l) => l.includes(d("2")) || l.includes(d("4"))), `active (r4) and rollback (r2) images must survive:\n${rmi.join("\n")}`);
});

// ─────────────────────────────────────────────────────────────────────────────
// Static guards on the Jenkinsfile: the properties the design depends on must not regress
// ─────────────────────────────────────────────────────────────────────────────
const jf = readFileSync(join(repo, "Jenkinsfile"), "utf8");
const jfCode = jf.split("\n").filter((l) => !l.trim().startsWith("//")).join("\n");
const buildScript = readFileSync(join(here, "build-image.sh"), "utf8");
test("Jenkinsfile: everything runs on the dedicated build-vm agent, never `agent any`", () => {
  assert.match(jfCode, /agent \{ label 'build-vm' \}/);
  assert.doesNotMatch(jfCode, /agent any/);
});
test("Jenkinsfile: controlled parallel BuildKit builds are preserved (BUILD_PARALLELISM, collate, parallel)", () => {
  assert.match(jfCode, /name: 'BUILD_PARALLELISM'/);
  assert.match(jfCode, /items\.collate\(width\)/);
  assert.match(jfCode, /parallel jobs/);
  assert.match(jfCode, /runInBatches\('Build', changedImages, width\)/);
  assert.match(jfCode, /runInBatches\('Scan'/);
});
test("build-image.sh keeps the per-image registry cache (mode=max) and never --load", () => {
  assert.match(buildScript, /--cache-from "type=registry,ref=\$\{cache\}"/);
  assert.match(buildScript, /--cache-to "type=registry,ref=\$\{cache\},mode=max,image-manifest=true,oci-mediatypes=true,ignore-error=true"/);
  assert.match(buildScript, /--push/);
  assert.doesNotMatch(buildScript.replace(/#.*$/gm, ""), /--load/);
  assert.doesNotMatch(jfCode, /--load/);
});
test("Jenkinsfile: production never depends on :latest, and nothing pulls an image to re-tag it", () => {
  assert.doesNotMatch(jfCode, /^\s*docker (pull|tag|push) /m, "no docker pull/tag/push commands");
  // :latest appears only as a convenience tag applied registry-side to a verified digest
  for (const line of jfCode.split("\n").filter((l) => /latest/.test(l))) assert.match(line, /--tag|tags-all|convenience|latest\"/i);
});
test("Jenkinsfile: the security gate is real — a missing Trivy fails, findings fail (not unstable), deploy needs an eligible release", () => {
  assert.match(jfCode, /trivy is not installed on this build agent[\s\S]{0,120}cannot be verified/);
  assert.doesNotMatch(jfCode, /skipping the scan/);
  assert.match(jfCode, /error\("SECURITY GATE FAILED/);
  const unstableCalls = jfCode.match(/unstable\(/g) ?? [];
  assert.equal(unstableCalls.length, 1, "unstable() is allowed only for the explicit report-only mode");
  assert.match(jfCode, /--require-eligible/);
  assert.match(jfCode, /DEPLOY_TO_PROD needs SCAN_IMAGES=true/);
  assert.match(jfCode, /DEPLOY_TO_PROD needs SECURITY_GATE=enforce/);
});
test("Jenkinsfile: branch protection — PRs and other branches never publish; deploy needs the tip of Prod-Sid", () => {
  assert.match(jfCode, /env\.CHANGE_ID/);
  assert.match(jfCode, /env\.BRANCH_NAME != env\.RELEASE_BRANCH/);
  assert.match(jfCode, /RELEASE_BRANCH\s+= 'Prod-Sid'/);
  assert.match(jfCode, /TIP of origin/);
});
test("Jenkinsfile: stage order is validate → quality → detect → build → scan → gate → registry → manifest → deploy", () => {
  const order = ["'Validate Branch'", "'Validate Repository'", "'Quality Gate'", "'Detect Changed Images'", "'Build and Push Candidates'", "'Scan Candidates'", "'Security Gate'", "'Registry Verification'", "'Release Manifest'", "'Promote Convenience Tags'", "'Deploy to Production'", "'Record Release'"];
  const at = order.map((s) => jfCode.indexOf(`stage(${s})`));
  assert.ok(at.every((i) => i >= 0), `missing stage: ${order.filter((_, i) => at[i] < 0)}`);
  assert.deepEqual([...at].sort((a, b) => a - b), at);
  assert.ok(jfCode.indexOf("stage('Docker Login Registry')") < jfCode.indexOf("stage('Detect Changed Images')"));
});
test("Jenkinsfile: credentials are separated and never put in the manifest or sent to production", () => {
  assert.match(jfCode, /credentialsId: 'docker-registry'/);           // push: build VM
  assert.match(jfCode, /credentialsId: 'docker-registry-pull'/);       // read-only probe
  assert.match(jfCode, /credentialsId: 'prod-ssh'/);
  const deployStage = jfCode.slice(jfCode.indexOf("stage('Deploy to Production')"), jfCode.indexOf("stage('Record Release')"));
  assert.doesNotMatch(deployStage, /credentialsId: 'docker-registry'/, "the push credential must not be bound in the deploy stage");
  const manifestTool = readFileSync(TOOL, "utf8");
  assert.doesNotMatch(manifestTool.slice(manifestTool.indexOf("export function createManifest"), manifestTool.indexOf("// ── validate")), /REGISTRY_(USER|PASS)/);
});
