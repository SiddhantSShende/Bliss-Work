// Tests for scripts/ci/release-manifest.mjs. No Jenkins, no Docker, no network:
// the registry is a local mock HTTP server.
//   node --test scripts/ci/*.test.mjs
import test from "node:test";
import assert from "node:assert/strict";
import http from "node:http";
import { createHash } from "node:crypto";
import { mkdtempSync, writeFileSync, readFileSync, mkdirSync, existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname } from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import {
  createManifest, validateManifest, securityGate, composeOverride, registryVerify, probeReadOnly,
  recordBuild, baselineManifest, pruneList, MAX_TOTAL_IMAGE_VERSIONS, serviceDigests,
} from "./release-manifest.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const TOOL = join(here, "release-manifest.mjs");
const d = (c) => "sha256:" + c.repeat(64);
const COMMIT = "a".repeat(40);
const tmp = () => mkdtempSync(join(tmpdir(), "bw-ci-"));
const writeJson = (f, o) => { mkdirSync(dirname(f), { recursive: true }); writeFileSync(f, JSON.stringify(o)); return f; };

function baseArgs(dir, extra = {}) {
  return {
    out: join(dir, "release.json"), "release-id": "r2-abc1234", commit: COMMIT, build: "2",
    registry: "reg.test:5000", namespace: "blisswork", images: "web,api,billing-svc", "build-dir": join(dir, "build"), ...extra,
  };
}
const prevManifest = (dir) => writeJson(join(dir, "previous.json"), {
  schema: 1, project: "blisswork", release_id: "r1-0000000", git_commit: "b".repeat(40), jenkins_build: 1,
  created_at: "2026-11-01T00:00:00Z", environment: "production", registry: "reg.test:5000", namespace: "blisswork",
  previous_release_id: null, security: { status: "PASS" }, eligible_for_production: true,
  images: { web: { digest: d("1"), source: "built" }, api: { digest: d("2"), source: "built" }, "billing-svc": { digest: d("3"), source: "built" } },
});

// ── SCENARIO E: only one image changes ──────────────────────────────────────
test("only one image changed: it gets a new digest, every other image keeps the PREVIOUS RELEASE's digest, :latest is never consulted", () => {
  const dir = tmp();
  writeJson(join(dir, "build", "api.json"), { image: "api", digest: d("9") });
  writeJson(join(dir, "security.json"), { status: "PASS", images: { api: { status: "PASS" } } });
  const m = createManifest(baseArgs(dir, { previous: prevManifest(dir), security: join(dir, "security.json") }));
  assert.equal(m.images.api.digest, d("9"));
  assert.equal(m.images.api.source, "built");
  assert.equal(m.images.web.digest, d("1"));
  assert.equal(m.images["billing-svc"].digest, d("3"));
  assert.equal(m.images.web.source, "carried");
  assert.equal(m.images.web.carried_from, "r1-0000000");
  assert.equal(m.previous_release_id, "r1-0000000");
  // complete release, not just the changed image
  assert.deepEqual(Object.keys(m.images).sort(), ["api", "billing-svc", "web"]);
  assert.ok(!JSON.stringify(m).includes("latest"), "the manifest must not reference :latest");
  assert.equal(m.eligible_for_production, true);
  assert.deepEqual(validateManifest(m, { images: ["web", "api", "billing-svc"], commit: COMMIT, requireEligible: true }), []);
});

test("an image that was neither built nor in the previous release is an error, not a guess from :latest", () => {
  const dir = tmp();
  writeJson(join(dir, "build", "api.json"), { image: "api", digest: d("9") });
  assert.throws(() => createManifest(baseArgs(dir, { images: "web,api,newsvc", previous: prevManifest(dir) })), /newsvc.*cannot compose a complete release/s);
  // and with no previous release at all
  assert.throws(() => createManifest(baseArgs(dir, { images: "web,api" })), /web.*not built/s);
});

test("carrying images across registries is refused", () => {
  const dir = tmp();
  writeJson(join(dir, "build", "api.json"), { image: "api", digest: d("9") });
  assert.throws(() => createManifest(baseArgs(dir, { registry: "other:5000", previous: prevManifest(dir) })), /across registries/);
});

test("a release whose scan was skipped or only reported is NOT eligible for production", () => {
  for (const status of ["SKIPPED", "FAIL"]) {
    const dir = tmp();
    for (const n of ["web", "api", "billing-svc"]) writeJson(join(dir, "build", `${n}.json`), { image: n, digest: d("4") });
    writeJson(join(dir, "security.json"), { status, images: {} });
    const m = createManifest(baseArgs(dir, { security: join(dir, "security.json") }));
    assert.equal(m.eligible_for_production, false);
    assert.match(validateManifest(m, { requireEligible: true }).join("\n"), /not eligible for production/);
  }
});

test("validateManifest rejects malformed digests, short commits and unsafe ids", () => {
  const good = { schema: 1, project: "p", release_id: "r1", git_commit: COMMIT, jenkins_build: 1, created_at: "2026-01-01T00:00:00Z", environment: "production", registry: "r:1", namespace: "n", images: { web: { digest: d("1") } } };
  assert.deepEqual(validateManifest(good), []);
  assert.match(validateManifest({ ...good, images: { web: { digest: "latest" } } }).join(), /digest is not sha256/);
  assert.match(validateManifest({ ...good, images: { web: { digest: "sha256:abc" } } }).join(), /digest is not sha256/);
  assert.match(validateManifest({ ...good, git_commit: "abc1234" }).join(), /40-char/);
  assert.match(validateManifest({ ...good, release_id: "../x" }).join(), /unsafe/);
  assert.match(validateManifest(good, { commit: "c".repeat(40) }).join(), /expected/);
  assert.match(validateManifest(good, { images: ["web", "api"] }).join(), /must include 'api'/);
});

// ── SCENARIO B: security gate ────────────────────────────────────────────────
const trivyReport = (digest, vulns) => ({ ArtifactName: `reg.test:5000/blisswork/api@${digest}`, Results: [{ Vulnerabilities: vulns }] });
function gate(files, opts = {}) {
  const dir = tmp();
  for (const [n, rep] of Object.entries(files)) writeJson(join(dir, `${n}.json`), rep);
  return securityGate({ dir, images: Object.keys(opts.expect ?? files), digests: opts.digests ?? { api: d("9") }, severities: opts.severities ?? ["HIGH", "CRITICAL"], mode: "enforce", ignoreUnfixed: true });
}
test("security gate: a HIGH or CRITICAL finding blocks", () => {
  assert.equal(gate({ api: trivyReport(d("9"), [{ Severity: "HIGH" }]) }).status, "FAIL");
  assert.equal(gate({ api: trivyReport(d("9"), [{ Severity: "CRITICAL" }, { Severity: "LOW" }]) }).images.api.counts.CRITICAL, 1);
});
test("security gate: clean and LOW/MEDIUM-only reports pass; the severity policy is configurable", () => {
  assert.equal(gate({ api: trivyReport(d("9"), []) }).status, "PASS");
  assert.equal(gate({ api: trivyReport(d("9"), [{ Severity: "MEDIUM" }, { Severity: "LOW" }]) }).status, "PASS");
  assert.equal(gate({ api: trivyReport(d("9"), [{ Severity: "HIGH" }]) }, { severities: ["CRITICAL"] }).status, "PASS");
  assert.equal(gate({ api: trivyReport(d("9"), [{ Severity: "MEDIUM" }]) }, { severities: ["MEDIUM"] }).status, "FAIL");
});
test("security gate: a missing report, bad JSON, or a report for a DIFFERENT digest is a failure, never a pass", () => {
  assert.match(gate({}, { expect: { api: 1 } }).images.api.reason, /did not run/);
  const dir = tmp(); writeFileSync(join(dir, "api.json"), "{not json");
  const r = securityGate({ dir, images: ["api"], digests: { api: d("9") }, severities: ["HIGH"], mode: "enforce", ignoreUnfixed: true });
  assert.equal(r.status, "FAIL");
  const wrong = gate({ api: trivyReport(d("8"), []) });
  assert.equal(wrong.status, "FAIL");
  assert.match(wrong.images.api.reason, /wrong artifact/);
});
test("security gate CLI: enforce exits 1 on findings; report-only exits 0 but records FAIL; --skipped records SKIPPED", () => {
  const dir = tmp();
  writeJson(join(dir, "build", "api.json"), { digest: d("9") });
  writeJson(join(dir, "scan", "api.json"), trivyReport(d("9"), [{ Severity: "HIGH" }]));
  const run = (mode) => spawnSync("node", [TOOL, "security-gate", "--dir", join(dir, "scan"), "--build-dir", join(dir, "build"), "--images", "api", "--mode", mode, "--out", join(dir, `sec-${mode}.json`)], { encoding: "utf8" });
  assert.equal(run("enforce").status, 1);
  assert.equal(run("report-only").status, 0);
  assert.equal(JSON.parse(readFileSync(join(dir, "sec-report-only.json"))).status, "FAIL");
  const sk = spawnSync("node", [TOOL, "security-gate", "--skipped", "--out", join(dir, "skip.json")], { encoding: "utf8" });
  assert.equal(sk.status, 0);
  assert.equal(JSON.parse(readFileSync(join(dir, "skip.json"))).status, "SKIPPED");
});

// ── compose override ─────────────────────────────────────────────────────────
test("compose override pins services to image@digest, maps caddy-waf/web/ws-gateway, and never invents an undefined service", () => {
  const m = { release_id: "r1", git_commit: COMMIT, registry: "reg.test:5000", namespace: "blisswork", images: {
    "auth-svc": { digest: d("1") }, "caddy-waf": { digest: d("2") }, web: { digest: d("3") }, "ws-gateway": { digest: d("4") }, "region-bridge": { digest: d("5") } } };
  const y = composeOverride(m, ["auth-svc", "caddy", "nginx", "ws-gateway", "postgres"]);
  assert.match(y, /auth-svc:\n    image: reg\.test:5000\/blisswork\/auth-svc@sha256:1{64}/);
  assert.match(y, /caddy:\n    image: reg\.test:5000\/blisswork\/caddy-waf@sha256:2{64}/);
  assert.match(y, /nginx:\n    image: reg\.test:5000\/blisswork\/web@sha256:3{64}/);
  assert.ok(!y.includes("delivery-svc"), "delivery-svc is not defined here, so it must not be invented");
  assert.ok(!y.includes("region-bridge"), "region-bridge is not defined here");
  assert.ok(!/image: [^\n]*:(latest|[a-z0-9]{7})\b/.test(y.replace(/@sha256:[0-9a-f]+/g, "@D")), "no tag-based image lines");
  assert.match(composeOverride(m, ["delivery-svc", "ws-gateway"]), /delivery-svc:\n    image: .*ws-gateway@sha256:4/);
  assert.throws(() => composeOverride(m, ["postgres"]), /no service/);
  assert.deepEqual(serviceDigests(m, ["caddy", "nginx"]).map((r) => r.slice(0, 2).join("=")), ["caddy-waf=caddy", "web=nginx"]);
});

// ── mock registry ────────────────────────────────────────────────────────────
function mockRegistry(store, { user, pass, uploads = 403 } = {}) {
  const log = [];
  const srv = http.createServer((req, res) => {
    log.push(`${req.method} ${req.url}`);
    if (user && req.headers.authorization !== "Basic " + Buffer.from(`${user}:${pass}`).toString("base64")) { res.writeHead(401).end(); return; }
    if (req.url === "/v2/") { res.writeHead(200).end("{}"); return; }
    let m = req.url.match(/^\/v2\/([^/]+)\/([^/]+)\/manifests\/(.+)$/);
    if (m) {
      const e = store[`${m[2]}/${m[3]}`];
      if (!e) { res.writeHead(404).end(); return; }
      res.writeHead(200, { "Docker-Content-Digest": e.header ?? "sha256:" + createHash("sha256").update(e.body).digest("hex"), "Content-Type": "application/vnd.oci.image.manifest.v1+json" });
      res.end(req.method === "HEAD" ? undefined : e.body);
      return;
    }
    m = req.url.match(/^\/v2\/([^/]+)\/([^/]+)\/blobs\/uploads\/$/);
    if (m && req.method === "POST") { uploads === 202 ? res.writeHead(202, { Location: `/v2/${m[1]}/${m[2]}/blobs/uploads/abc` }).end() : res.writeHead(uploads).end(); return; }
    if (req.method === "DELETE") { res.writeHead(204).end(); return; }
    res.writeHead(404).end();
  });
  return new Promise((resolve) => srv.listen(0, "127.0.0.1", () => resolve({ srv, log, host: `127.0.0.1:${srv.address().port}` })));
}
const sha = (s) => "sha256:" + createHash("sha256").update(s).digest("hex");

test("registry verify (SCENARIO C): passes only when every digest exists AND its bytes hash to the digest", async () => {
  const web = '{"layers":["web"]}', api = '{"layers":["api"]}';
  const store = { [`web/${sha(web)}`]: { body: web }, [`api/${sha(api)}`]: { body: api }, "api/cand-b2": { body: api }, "web/latest": { body: web }, "api/latest": { body: api } };
  const r = await mockRegistry(store);
  try {
    const m = { registry: r.host, namespace: "blisswork", images: { web: { digest: sha(web), source: "carried" }, api: { digest: sha(api), source: "built" } } };
    const ok = await registryVerify(m, { scheme: "http", builtTag: "cand-b2", tagsAll: ["latest"] });
    assert.equal(ok.status, "PASS", JSON.stringify(ok));

    // digest absent from the registry
    const missing = await registryVerify({ ...m, images: { ...m.images, api: { digest: d("e"), source: "built" } } }, { scheme: "http" });
    assert.equal(missing.status, "FAIL");
    assert.match(missing.images.api.reason, /not found/);
    assert.equal(missing.images.web.status, "PASS");
  } finally { r.srv.close(); }
});

test("registry verify: tampered content, wrong Docker-Content-Digest, and a moved tag all fail", async () => {
  const good = '{"layers":["good"]}';
  const store = {
    [`api/${sha(good)}`]: { body: '{"layers":["SUBSTITUTED"]}', header: sha(good) }, // lying header, bytes do not hash to the digest
    [`web/${sha(good)}`]: { body: good, header: d("7") },                    // header disagrees
    [`db/${sha(good)}`]: { body: good }, "db/cand-b2": { body: '{"layers":["other"]}' },   // tag points elsewhere
  };
  const r = await mockRegistry(store);
  try {
    const m = { registry: r.host, namespace: "blisswork", images: { api: { digest: sha(good), source: "built" }, web: { digest: sha(good), source: "built" }, db: { digest: sha(good), source: "built" } } };
    const res = await registryVerify(m, { scheme: "http", builtTag: "cand-b2" });
    assert.equal(res.status, "FAIL");
    assert.match(res.images.api.reason, /hash to/);
    assert.match(res.images.web.reason, /Docker-Content-Digest/);
    assert.match(res.images.db.reason, /candidate tag cand-b2/);
  } finally { r.srv.close(); }
});

test("registry verify: an unreachable registry fails every image (CLI lists them all for rebuild)", async () => {
  const dir = tmp();
  const m = writeJson(join(dir, "m.json"), { registry: "127.0.0.1:1", namespace: "n", images: { a: { digest: d("1") }, b: { digest: d("2") } } });
  const run = spawnSync("node", [TOOL, "registry-verify", "--manifest", m, "--scheme", "http", "--failed-out", join(dir, "failed.txt")], { encoding: "utf8" });
  assert.equal(run.status, 1);
  assert.equal(readFileSync(join(dir, "failed.txt"), "utf8").trim(), "a b");
});

test("deployer credential probe: pull works + push refused = ok; a credential that can open an upload is rejected", async () => {
  const body = '{"x":1}';
  const store = { [`web/${sha(body)}`]: { body } };
  const m = (host) => ({ registry: host, namespace: "blisswork", images: { web: { digest: sha(body) } } });
  let r = await mockRegistry(store, { user: "pull", pass: "p", uploads: 403 });
  try {
    assert.deepEqual(await probeReadOnly(m(r.host), { scheme: "http", user: "pull", pass: "p" }), { ok: true });
    assert.equal((await probeReadOnly(m(r.host), { scheme: "http", user: "pull", pass: "wrong" })).ok, false);
  } finally { r.srv.close(); }
  r = await mockRegistry(store, { user: "push", pass: "p", uploads: 202 });
  try {
    const res = await probeReadOnly(m(r.host), { scheme: "http", user: "push", pass: "p" });
    assert.equal(res.ok, false);
    assert.match(res.reason, /PUSH permission/);
    assert.ok(r.log.some((l) => l.startsWith("DELETE ")), "the opened upload session must be abandoned");
  } finally { r.srv.close(); }
});

// ── record-build / baseline / prune ──────────────────────────────────────────
test("record-build takes the digest from BuildKit's metadata and refuses an incomplete push", () => {
  const dir = tmp();
  const ok = recordBuild({ image: "api", metadata: writeJson(join(dir, "m.json"), { "containerimage.digest": d("a") }), out: join(dir, "api.json"), "started-epoch": "100", "ended-epoch": "142" });
  assert.equal(ok.digest, d("a")); assert.equal(ok.duration_s, 42);
  assert.throws(() => recordBuild({ image: "api", metadata: writeJson(join(dir, "bad.json"), {}), out: join(dir, "x.json") }), /did not complete/);
  assert.throws(() => recordBuild({ image: "api", metadata: writeJson(join(dir, "bad2.json"), { "containerimage.digest": "latest" }), out: join(dir, "x.json") }), /did not complete/);
});

test("baseline adopts the registry digests of the running images, and is impossible for locally built ones", () => {
  const inspect = (ref) => ref.includes("/web:") ? [`reg.test:5000/blisswork/web@${d("c")}`] : ref.includes("/api:") ? [] : [`reg.test:5000/blisswork/billing-svc@${d("d")}`, "other/x@sha256:" + "0".repeat(64)];
  const { manifest, missing } = baselineManifest({ registryPrefix: "reg.test:5000/blisswork", tag: "abc1234", releaseId: "baseline-abc1234", commit: COMMIT, images: ["web", "api", "billing-svc"], inspect });
  assert.deepEqual(missing, ["api"]);
  assert.equal(manifest.images.web.digest, d("c"));
  assert.equal(manifest.images["billing-svc"].source, "baseline");
});

test("prune keeps the newest releases, the active and rollback ones, and any digest a kept release still uses", () => {
  const dir = tmp();
  const mk = (id, digests, ageSec) => {
    const f = writeJson(join(dir, id, "manifest.json"), { registry: "r:1", namespace: "n", images: Object.fromEntries(Object.entries(digests).map(([k, v]) => [k, { digest: d(v) }])) });
    const t = new Date(Date.now() - ageSec * 1000); import("node:fs").then(({ utimesSync }) => utimesSync(f, t, t));
  };
  mk("old1", { web: "1", api: "2" }, 400); mk("old2", { web: "3", api: "2" }, 300); mk("mid", { web: "4", api: "5" }, 200); mk("new", { web: "6", api: "5" }, 100);
  return new Promise((r) => setTimeout(r, 50)).then(() => {
    const drop = pruneList({ dir, keep: 2, keepIds: ["old2"] });
    // window = 2: old2 (explicit, authoritative) + the newest other (new). Dropped: old1, mid.
    // old1's web:1 and mid's web:4 are unused by a kept release; api:2 (old1) is still used by old2, api:5 (mid) by new.
    assert.deepEqual(drop, [`r:1/n/web@${d("1")}`, `r:1/n/web@${d("4")}`]);
  });
});

test("prune: default window is 1 current + 1 previous, authoritative keep-ids, and never exceeds the window", async () => {
  assert.equal(MAX_TOTAL_IMAGE_VERSIONS, 2);
  const dir = tmp();
  const ids = ["r1", "r2", "r3", "r4", "r5"];
  const { utimesSync } = await import("node:fs");
  ids.forEach((id, i) => {
    const f = writeJson(join(dir, id, "manifest.json"), { registry: "r:1", namespace: "n", images: { web: { digest: d(String(i + 1)) } } });
    const t = new Date(Date.now() - (5 - i) * 60000); utimesSync(f, t, t);
  });
  const refs = (...ns) => ns.map((n) => `r:1/n/web@${d(String(n))}`).sort();
  // active r5 + rollback r4 -> r1..r3 removed
  assert.deepEqual(pruneList({ dir, keep: 2, keepIds: ["r5", "r4"] }), refs(1, 2, 3));
  // a failed r5 is "newest" but the real active/rollback are r3/r2: the failed one must NOT take a slot
  assert.deepEqual(pruneList({ dir, keep: 2, keepIds: ["r3", "r2"] }), refs(1, 4, 5));
  // no rollback known: active + the newest other fill the 2 slots
  assert.deepEqual(pruneList({ dir, keep: 2, keepIds: ["r3"] }), refs(1, 2, 4));
  // unknown ids (e.g. "none") must not consume a slot
  assert.deepEqual(pruneList({ dir, keep: 2, keepIds: ["none", "r5"] }), refs(1, 2, 3));
  // the CLI default (no --keep) is the same window of 2
  const out = spawnSync(process.execPath, [join(here, "release-manifest.mjs"), "prune-list", "--dir", dir, "--keep-ids", "r5 r4"], { encoding: "utf8" });
  assert.equal(out.status, 0, out.stderr);
  assert.deepEqual(out.stdout.trim().split("\n"), refs(1, 2, 3));
});
