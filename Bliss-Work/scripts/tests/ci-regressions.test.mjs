import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, mkdtempSync, mkdirSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import test from "node:test";
import { expiredAllowlistEntries } from "../audit-gate-policy.mjs";
import { inlineOrgIsolationTable, remediatesInlinePolicy } from "../check-migrations-policy.mjs";

const scripts = resolve(import.meta.dirname, "..");
const repoRoot = resolve(scripts, "..");

test("restore-test lists media archive entries without extracting to a host temp directory", () => {
  const source = readFileSync(join(scripts, "restore-test.sh"), "utf8");
  assert.match(source, /tar -tf - \| awk 'END \{ print NR \}'/);
  assert.doesNotMatch(source, /tar -xf -/);
  assert.doesNotMatch(source, /TMPDIR_MEDIA/);

  const root = mkdtempSync(join(tmpdir(), "restore-media-list-"));
  try {
    mkdirSync(join(root, "blobs"));
    writeFileSync(join(root, "blobs", "one"), "one");
    writeFileSync(join(root, "blobs", "two"), "two");
    execFileSync("tar", ["-cf", join(root, "media.tar"), "-C", join(root, "blobs"), "one", "two"]);
    const listed = execFileSync("tar", ["-tf", join(root, "media.tar")], { encoding: "utf8" }).trim().split("\n");
    assert.equal(listed.length, 2);
    assert.deepEqual(readdirSync(join(root, "blobs")).sort(), ["one", "two"]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

function makeDesktopPublishFixture(root) {
  const source = join(root, "source");
  const dest = join(root, "downloads");
  const backup = join(root, "backups");
  mkdirSync(source);
  mkdirSync(dest);
  const appImage = Buffer.alloc(5 * 1024 * 1024, 0x41);
  appImage.set([0x7f, 0x45, 0x4c, 0x46]);
  writeFileSync(join(source, "BlissWork-linux.AppImage"), appImage);
  writeFileSync(join(source, "latest-linux.yml"), "version: 1.2.4\n");
  writeFileSync(join(dest, "BlissWork-linux.AppImage"), "old-live-installer");
  writeFileSync(join(dest, "latest-linux.yml"), "version: 1.2.3\n");
  return { source, dest, backup };
}

test("desktop publish replaces artifacts atomically, requires a backup, and prunes to retention", (t) => {
  const root = mkdtempSync(join(tmpdir(), "desktop-publish-test-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const { source, dest, backup } = makeDesktopPublishFixture(root);
  for (const stamp of ["20260101T000000Z-1", "20260102T000000Z-2", "20260103T000000Z-3"]) {
    mkdirSync(join(backup, stamp), { recursive: true });
    writeFileSync(join(backup, stamp, "old"), stamp);
  }
  const env = { ...process.env, DEST: dest, BACKUP: backup, BACKUP_RETENTION: "2" };
  const run = spawnSync("bash", [join(scripts, "publish-desktop.sh"), source], { encoding: "utf8", env });
  assert.equal(run.status, 0, run.stderr);
  assert.equal(readFileSync(join(dest, "latest-linux.yml"), "utf8"), "version: 1.2.4\n");
  const liveAppImage = readFileSync(join(dest, "BlissWork-linux.AppImage"));
  assert.equal(liveAppImage.length, 5 * 1024 * 1024);
  assert.deepEqual([...liveAppImage.subarray(0, 4)], [0x7f, 0x45, 0x4c, 0x46]);
  assert.equal((statSync(join(dest, "BlissWork-linux.AppImage")).mode & 0o777), 0o644);
  assert.deepEqual(readdirSync(backup).sort().length, 2);
  assert.equal(readdirSync(dest).some((name) => name.includes(".tmp.")), false);

  const blocked = join(root, "backup-is-a-file");
  writeFileSync(blocked, "not a directory");
  writeFileSync(join(dest, "latest-linux.yml"), "version: 1.2.4\n");
  const failedBackup = spawnSync("bash", [join(scripts, "publish-desktop.sh"), source], {
    encoding: "utf8",
    env: { ...env, BACKUP: blocked },
  });
  assert.notEqual(failedBackup.status, 0);
  assert.equal(readFileSync(join(dest, "latest-linux.yml"), "utf8"), "version: 1.2.4\n");
});

test("audit gate rejects expired and malformed waiver review dates", () => {
  const today = "2026-10-08";
  const entries = [
    { id: "expired", reviewBy: "2026-10-01" },
    { id: "current", reviewBy: "2026-10-08" },
    { id: "future", reviewBy: "2026-10-09" },
    { id: "invalid", reviewBy: "2026-02-31" },
  ];
  assert.deepEqual(expiredAllowlistEntries(entries, today).map(({ id }) => id), ["expired", "invalid"]);
  const gate = readFileSync(join(scripts, "audit-gate.mjs"), "utf8");
  assert.match(gate, /expiredAllowlistEntries\(ALLOW\)/);
});

test("manifest publisher's no-op path cleans its temporary clone and uses configured git identity", (t) => {
  const root = mkdtempSync(join(tmpdir(), "manifest-publisher-test-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const sourceRepo = join(root, "source-repo");
  const bareRepo = join(root, "manifest.git");
  const input = join(root, "input");
  const temp = join(root, "script-tmp");
  mkdirSync(sourceRepo);
  mkdirSync(input);
  mkdirSync(temp);
  execFileSync("git", ["init", "-b", "main"], { cwd: sourceRepo, stdio: "ignore" });
  execFileSync("git", ["config", "user.name", "Test Publisher"], { cwd: sourceRepo });
  execFileSync("git", ["config", "user.email", "publisher@example.test"], { cwd: sourceRepo });
  writeFileSync(join(sourceRepo, "manifest.json"), JSON.stringify({ version: "1.2.3", files: { "BlissWork.exe": "abc123" } }, null, 2) + "\n");
  execFileSync("git", ["add", "manifest.json"], { cwd: sourceRepo });
  execFileSync("git", ["commit", "-m", "seed"], { cwd: sourceRepo, stdio: "ignore" });
  execFileSync("git", ["clone", "--bare", sourceRepo, bareRepo], { stdio: "ignore" });
  writeFileSync(join(input, "latest.yml"), "version: 1.2.3\nfiles:\n  - url: BlissWork.exe\n    sha512: abc123\n");

  const run = spawnSync("node", [join(scripts, "publish-second-source-manifest.mjs"), input], {
    encoding: "utf8",
    env: { ...process.env, TMPDIR: temp, MANIFEST_REPO_GIT_URL: bareRepo },
  });
  assert.equal(run.status, 0, run.stderr);
  assert.deepEqual(readdirSync(temp), []);

  const publisher = readFileSync(join(scripts, "publish-second-source-manifest.mjs"), "utf8");
  const protectedTry = publisher.slice(
    publisher.indexOf("\ntry {", publisher.indexOf("const cleanupOnExit")),
    publisher.indexOf("\n} finally {", publisher.indexOf("const cleanupOnExit")),
  );
  assert.doesNotMatch(protectedTry, /process\.exit\s*\(/);
  assert.doesNotMatch(publisher, /noreply@anthropic\.com/);
  assert.match(publisher, /"commit", "-m"/);
});

test("rollback refuses a mismatched or dirty source and does not report completion when web source may not match", () => {
  const makefile = readFileSync(join(repoRoot, "Makefile"), "utf8");
  const rollback = makefile.slice(makefile.indexOf("deploy_rollback() {"), makefile.indexOf("# Keep the N most recent SHA tags"));
  assert.match(rollback, /git rev-parse "\$\$prev_tag\^\{commit\}"/);
  assert.match(rollback, /git status --porcelain/);
  assert.match(rollback, /web_source_matches=0/);
  assert.match(rollback, /Rollback incomplete: skipped web bundle rebuild/);
  assert.match(rollback, /\[ "\$\$PULL_MODE" != "1" \]/);
});

test("production deploy preflights the web build and preserves the rollback tag until verification", () => {
  const makefile = readFileSync(join(repoRoot, "Makefile"), "utf8");
  const deployStart = makefile.indexOf("deploy_run() {");
  const deployRun = makefile.slice(deployStart, makefile.indexOf("\nendef", deployStart));
  const buildImages = makefile.slice(makefile.indexOf("deploy_build_or_pull_images() {"), makefile.indexOf("deploy_tag_latest() {"));
  assert.ok(deployRun.indexOf("No known-good release") < deployRun.indexOf("deploy_fetch"));
  assert.ok(deployRun.indexOf("deploy_web_build") < deployRun.indexOf("deploy_core"));
  assert.ok(deployRun.indexOf("deploy_wait_healthy") < deployRun.indexOf("deploy_tag_latest"));
  assert.ok(deployRun.indexOf("deploy_tag_latest") < deployRun.indexOf("mv -f"));
  assert.match(deployRun, /DEPLOY_ALLOW_NO_ROLLBACK/);
  assert.match(deployRun, /git rev-parse "\$\$prev_tag\^\{commit\}"/);
  assert.match(deployRun, /Candidate tag .* current known-good tag/);
  assert.doesNotMatch(buildImages, /docker tag .*:latest/);
  assert.match(makefile, /compose up -d --no-deps --force-recreate nginx/);
  assert.match(makefile, /compose up -d --no-deps --force-recreate caddy/);
});

test("web lock pins the musl LightningCSS binary to the locked LightningCSS version", () => {
  const manifest = JSON.parse(readFileSync(join(repoRoot, "apps/web/package.json"), "utf8"));
  const lock = JSON.parse(readFileSync(join(repoRoot, "package-lock.json"), "utf8"));
  const muslVersion = manifest.optionalDependencies?.["lightningcss-linux-x64-musl"];
  assert.ok(muslVersion);
  assert.equal(lock.packages["node_modules/lightningcss"]?.version, muslVersion);
  assert.equal(lock.packages["node_modules/lightningcss-linux-x64-musl"]?.version, muslVersion);
});

test("core health gate is capped at 60s, detects restart loops, and provisions the billing role before rollout", () => {
  const makefile = readFileSync(join(repoRoot, "Makefile"), "utf8");
  assert.match(makefile, /^HEALTH_TIMEOUT_MAX\s*:= 60$/m);
  assert.match(makefile, /^HEALTH_TIMEOUT\s*\?= 60$/m);
  assert.doesNotMatch(makefile, /HEALTH_TIMEOUT\s*\?= 420|default 420/);
  const wait = makefile.slice(makefile.indexOf("deploy_wait_healthy() {"), makefile.indexOf("deploy_provision_db() {"));
  assert.match(wait, /-gt "\$\$HEALTH_TIMEOUT_MAX"/);
  assert.match(wait, /container_fatal_reason/);
  assert.match(wait, /deploy_health_diagnostics/);
  const deployRun = makefile.slice(makefile.indexOf("deploy_run() {"));
  const provision = deployRun.indexOf("deploy_provision_db");
  assert.ok(provision > deployRun.indexOf("trap 'deploy_failure"));
  assert.ok(provision < deployRun.indexOf("deploy_core"));
});

test("PostgreSQL readiness remains a required deploy gate with its configured healthcheck", () => {
  const makefile = readFileSync(join(repoRoot, "Makefile"), "utf8");
  const compose = readFileSync(join(repoRoot, "docker-compose.prod.yml"), "utf8");
  const postgres = compose.slice(compose.indexOf("\n  postgres:"), compose.indexOf("\n  redis:"));
  assert.match(makefile, /DEPLOY_HEALTH_SERVICES\s*:= postgres/);
  assert.match(makefile, /DEPLOY_CORE_HEALTH_SERVICES\s*:= postgres/);
  assert.match(postgres, /test:\s*\["CMD-SHELL",\s*"pg_isready -U \$\{POSTGRES_USER\} -d postgres"\]/);
  assert.match(postgres, /interval:\s*10s/);
  assert.match(postgres, /timeout:\s*5s/);
  assert.match(postgres, /retries:\s*20/);
  assert.match(compose, /postgres:\s*\{ condition: service_healthy \}/);
  assert.doesNotMatch(postgres, /disable:\s*true/);
});

test("deployment reports partial state, blocks on unhealthy critical services, and does not invent rollback", () => {
  for (const failMode of [
    "missing-marker",
    "missing-certs",
    "missing-signing-keys",
    "bad-signing-key-permissions",
    "web-build",
    "core-rollout",
    "postgres-unhealthy",
    "dependency-unhealthy",
  ]) {
    const root = mkdtempSync(join(tmpdir(), "prod-deploy-fixture-"));
    try {
      const repo = join(root, "repo");
      const bin = join(root, "bin");
      const bare = join(root, "origin.git");
      const dockerLog = join(root, "docker.log");
      const failOnce = join(root, "fail-once");
      mkdirSync(repo);
      mkdirSync(bin);
      mkdirSync(join(repo, ".deploy"));
      writeFileSync(join(repo, "Makefile"), readFileSync(join(repoRoot, "Makefile")));
      writeFileSync(join(repo, ".env"), "");
      // deploy_provision_db shells out to these; the fixture has no Postgres, so
      // stubs that record their invocation stand in for the real scripts.
      mkdirSync(join(repo, "scripts"));
      for (const name of ["create-billing-db.sh", "preflight-db-roles.sh"]) {
        writeFileSync(join(repo, "scripts", name), `#!/bin/sh\necho "${name}" >> "${dockerLog}"\n[ "$PROVISION_FAIL" = "${name}" ] && exit 1\nexit 0\n`);
      }
      writeFileSync(join(repo, ".env.prod"), "");
      writeFileSync(join(repo, "docker-compose.prod.yml"), "");
      const noRollbackFailure = ["postgres-unhealthy", "dependency-unhealthy"].includes(failMode);
      const initialMarker = ["missing-marker", "postgres-unhealthy", "dependency-unhealthy"].includes(failMode)
        ? ""
        : "known-good\n";
      writeFileSync(join(repo, ".deploy/last-good"), initialMarker);
      if (failMode !== "missing-certs") {
        const certs = join(repo, "infra", "postgres", "certs");
        mkdirSync(certs, { recursive: true });
        for (const name of ["server.crt", "server.key", "ca.crt"]) {
          writeFileSync(join(certs, name), "fixture");
        }
        chmodSync(join(certs, "server.key"), 0o600);
      }
      if (failMode !== "missing-signing-keys") {
        const keys = join(repo, "keys");
        mkdirSync(keys);
        writeFileSync(join(keys, "ed25519_private.pem"), "fixture");
        chmodSync(join(keys, "ed25519_private.pem"), 0o600);
        writeFileSync(join(keys, "ed25519_public.pem"), "fixture");
      }
      writeFileSync(join(bin, "docker"), `#!/bin/sh
printf '%s|%s\\n' "\${IMAGE_TAG:-}" "$*" >> "$DOCKER_LOG"
[ "$1" = "info" ] && exit 0
case "$*" in
  *"npm ci"*) [ "$FAIL_MODE" = "web-build" ] && exit 1 ;;
  *"up -d --remove-orphans"*)
    if [ "$FAIL_MODE" = "core-rollout" ] && [ "\${IMAGE_TAG:-}" = "$CANDIDATE_TAG" ] && [ ! -e "$FAIL_ONCE" ]; then
      : > "$FAIL_ONCE"
      exit 1
    fi
    ;;
  *" ps -a"*) printf 'fixture-current-services\\n'; exit 0 ;;
  *" ps -q "*)
    for service do :; done
    printf 'fixture-%s\\n' "$service"
    exit 0
esac
if [ "$1" = "inspect" ]; then
  for container do :; done
  if [ "$container" = "fixture-$UNHEALTHY_SERVICE" ]; then printf 'unhealthy\\n'; else printf 'healthy\\n'; fi
  exit 0
fi
exit 0
`, { mode: 0o755 });
      writeFileSync(join(bin, "stat"), `#!/bin/sh
if [ "$1" = "-c" ] && [ "$2" = "%a:%u" ]; then
  if [ "$3" = "keys/ed25519_private.pem" ]; then
    [ "$BAD_SIGNING_KEY_PERMISSIONS" != "1" ] && printf '600:10001\\n' || printf '600:1000\\n'
  else
    printf '600:70\\n'
  fi
else
  exec /usr/bin/stat "$@"
fi
`, { mode: 0o755 });
      execFileSync("git", ["init", "-b", "Prod-Sid"], { cwd: repo, stdio: "ignore" });
      execFileSync("git", ["config", "user.name", "Deploy Fixture"], { cwd: repo });
      execFileSync("git", ["config", "user.email", "fixture@example.test"], { cwd: repo });
      execFileSync("git", ["add", "."], { cwd: repo });
      execFileSync("git", ["commit", "-m", "seed fixture"], { cwd: repo, stdio: "ignore" });
      execFileSync("git", ["tag", "known-good"], { cwd: repo });
      execFileSync("git", ["clone", "--bare", repo, bare], { stdio: "ignore" });
      execFileSync("git", ["remote", "add", "origin", bare], { cwd: repo });
      const candidate = execFileSync("git", ["rev-parse", "--short", "HEAD"], { cwd: repo, encoding: "utf8" }).trim();
      const result = spawnSync("make", ["prod-deploy"], {
        cwd: repo,
        encoding: "utf8",
        env: {
          ...process.env,
          PATH: `${bin}:${process.env.PATH}`,
          DOCKER_LOG: dockerLog,
          FAIL_MODE: failMode,
          FAIL_ONCE: failOnce,
          BAD_SIGNING_KEY_PERMISSIONS: failMode === "bad-signing-key-permissions" ? "1" : "0",
          CANDIDATE_TAG: candidate,
          DEPLOY_ALLOW_NO_ROLLBACK: noRollbackFailure ? "1" : "0",
          HEALTH_TIMEOUT: "0",
          UNHEALTHY_SERVICE: failMode === "postgres-unhealthy"
            ? "postgres"
            : failMode === "dependency-unhealthy"
              ? "task-svc"
              : "no-unhealthy-service",
        },
      });
      const logged = readFileSync(dockerLog, "utf8");
      const output = `${result.stdout ?? ""}${result.stderr ?? ""}`;
      assert.notEqual(result.status, 0, output);
      assert.equal(readFileSync(join(repo, ".deploy/last-good"), "utf8"), initialMarker, failMode);
      if (failMode === "missing-marker") {
        assert.match(output, /No known-good release/);
        assert.doesNotMatch(logged, /\|compose /);
      } else if (failMode === "missing-certs") {
        assert.match(output, /PostgreSQL TLS material is missing or empty/);
        assert.doesNotMatch(logged, /\|compose (build|pull|up)\b/);
      } else if (failMode === "missing-signing-keys") {
        assert.match(output, /JWT signing key material is missing or empty/);
        assert.doesNotMatch(logged, /\|compose (build|pull|up)\b/);
      } else if (failMode === "bad-signing-key-permissions") {
        assert.match(output, /Unsafe keys\/ed25519_private\.pem ownership or mode/);
        assert.doesNotMatch(logged, /\|compose (build|pull|up)\b/);
      } else if (failMode === "web-build") {
        assert.doesNotMatch(logged, /\|compose .* up -d/);
      } else if (failMode === "core-rollout") {
        assert.match(output, /Rollback complete: production is back on known-good/);
        assert.match(output, /fixture-current-services/);
        assert.ok(logged.includes("known-good|compose --env-file .env --env-file .env.prod -f docker-compose.prod.yml up -d --remove-orphans"));
        assert.ok(logged.includes("known-good|tag task-board/auth-svc:known-good task-board/auth-svc:latest"));
        assert.ok(!logged.includes(`${candidate}|tag task-board/auth-svc:${candidate} task-board/auth-svc:latest`));
      } else {
        const unhealthyService = failMode === "postgres-unhealthy" ? "postgres" : "task-svc";
        assert.match(output, new RegExp(`not healthy after 0s: ${unhealthyService}\\(unhealthy\\)`));
        assert.match(output, /fixture-current-services/);
        assert.match(output, /no known-good release; automatic rollback is unavailable/);
        assert.doesNotMatch(output, /Rollback complete|Deployed .* successfully/);
        assert.doesNotMatch(logged, new RegExp(`\\|tag task-board/auth-svc:${candidate} task-board/auth-svc:latest`));
      }
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  }
});

test("S3 migration keeps credentials out of docker argv and rejects mutable image tags", () => {
  const source = readFileSync(join(scripts, "migrate-blobs-to-s3.sh"), "utf8");
  assert.match(source, /export MC_HOST_tb=/);
  assert.match(source, /-e MC_HOST_tb/);
  assert.match(source, /MC_IMAGE must be an immutable/);
  assert.doesNotMatch(source, /minio\/mc:latest/);
  assert.doesNotMatch(source, /alias set tb.*MEDIA_S3_(ACCESS|SECRET)_KEY/);

  const run = spawnSync("bash", [join(scripts, "migrate-blobs-to-s3.sh")], {
    encoding: "utf8",
    env: {
      ...process.env,
      MEDIA_S3_ENDPOINT: "object.example.test:9000",
      MEDIA_S3_BUCKET: "media",
      MEDIA_S3_ACCESS_KEY: "access",
      MEDIA_S3_SECRET_KEY: "secret",
      MC_IMAGE: "minio/mc:latest",
    },
  });
  assert.notEqual(run.status, 0);
  assert.match(run.stderr, /MC_IMAGE must be an immutable/);
});

test("Jenkins requires HTTPS and completes a credential-free TLS preflight before registry login", () => {
  const jenkinsfile = readFileSync(join(repoRoot, "Jenkinsfile"), "utf8");
  assert.match(jenkinsfile, /REGISTRY_SCHEME\s*=\s*'https'/);
  const tlsCheck = jenkinsfile.indexOf('https://${REGISTRY}/v2/');
  const login = jenkinsfile.indexOf('docker login "${REGISTRY}"');
  assert.ok(tlsCheck >= 0 && login > tlsCheck);
});

test("a historical inline org_isolation copy stops failing only once a later migration corrects its exact table, never by name alone", () => {
  const inlineBody = "CREATE POLICY org_isolation ON beacon_batches\n  USING (org_id = x);";
  const table = inlineOrgIsolationTable(inlineBody);
  assert.equal(table, "beacon_batches");

  // The real fix: a later migration calling apply_org_isolation() for THAT table.
  assert.equal(remediatesInlinePolicy("SELECT apply_org_isolation('beacon_batches');", table), true);
  assert.equal(
    remediatesInlinePolicy("SELECT apply_org_isolation('beacon_batches', 'org_id');", table),
    true,
  );

  // Not remediated by: nothing later, or a later call for a DIFFERENT table —
  // a new, uncorrected violation must still fail.
  assert.equal(remediatesInlinePolicy("-- no later call at all", table), false);
  assert.equal(remediatesInlinePolicy("SELECT apply_org_isolation('other_table');", table), false);

  // A templated/EXECUTE-format CREATE POLICY (table is a runtime variable, as
  // in messaging-svc's 0029_call_transcript.sql) has no static table name to
  // check remediation for, so it is left for the plain substring check —
  // never silently treated as remediated.
  assert.equal(inlineOrgIsolationTable("CREATE POLICY org_isolation ON %I"), null);

  // check-migrations.mjs must actually wire this policy in, not just import it.
  const checker = readFileSync(join(scripts, "check-migrations.mjs"), "utf8");
  assert.match(checker, /names\.slice\(i \+ 1\)\.some\(\(later\) => remediatesInlinePolicy/);

  // The real services/telemetry-svc tree: 0009 inlines a policy on
  // beacon_batches that nothing remediated until 0011 was added; the checker
  // must now pass end to end, not just in the unit-tested pure function.
  const result = spawnSync("node", [join(scripts, "check-migrations.mjs")], {
    cwd: repoRoot,
    encoding: "utf8",
  });
  assert.equal(result.status, 0, result.stdout + result.stderr);
  assert.doesNotMatch(result.stdout, /0009_beacon_batch_idempotency/);
});
