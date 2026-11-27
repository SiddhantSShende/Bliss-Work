#!/usr/bin/env node
/**
 * BlissWork release tooling — the one place that knows what an immutable
 * release IS. Used by the Jenkinsfile (Build VM) and by `make prod-deploy`
 * (Deployment VM). Plain Node, no dependencies, so both hosts can run it.
 *
 * A release manifest is a JSON file describing the COMPLETE production image
 * set as registry digests:
 *
 *   { schema, project, release_id, git_commit, jenkins_build, created_at,
 *     environment, registry, namespace, previous_release_id,
 *     security: { status, ... }, eligible_for_production,
 *     images: { <name>: { digest: "sha256:…", source: "built"|"carried"|"baseline" } } }
 *
 * It never contains credentials. Tags are NOT part of it: production deploys
 * `registry/namespace/<image>@sha256:<digest>`, and the digest is the identity.
 *
 * Subcommands (all exit non-zero on failure):
 *   record-build      extract the pushed digest from a buildx --metadata-file
 *   create            compose the full release (built + carried-over images)
 *   validate          schema / completeness / digest-format / commit checks
 *   field             print one top-level (dot-path) field, for shell callers
 *   registry-verify   prove every digest exists in the registry and matches
 *   probe-readonly    prove a credential can pull but NOT push
 *   services          list "<image> <compose service> <digest>" for a host to verify
 *   security-gate     turn Trivy JSON reports into a PASS/FAIL release policy
 *   compose-override  write a compose file pinning services to image@digest
 *   baseline          build a manifest from the images a host is running now
 *   prune-list        digest refs of releases older than the retention window
 *   summary           the human-readable release table
 */
import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, readdirSync, statSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

const DIGEST_RE = /^sha256:[0-9a-f]{64}$/;
const SCHEMA = 1;

// Compose services that run each image, when it is not simply the same name.
// Images absent from this map run as the service of the same name.
export const IMAGE_SERVICES = {
  "caddy-waf": ["caddy"],
  web: ["nginx"],
  "ws-gateway": ["ws-gateway", "delivery-svc"],
};

// ── helpers ──────────────────────────────────────────────────────────────────
export class UsageError extends Error {}

export function parseArgs(argv) {
  const out = { _: [] };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a.startsWith("--")) {
      const key = a.slice(2);
      const next = argv[i + 1];
      if (next === undefined || next.startsWith("--")) out[key] = true;
      else { out[key] = next; i++; }
    } else out._.push(a);
  }
  return out;
}

const need = (args, key) => {
  if (args[key] === undefined || args[key] === true || args[key] === "") throw new UsageError(`--${key} is required`);
  return args[key];
};
const list = (s) => String(s ?? "").split(/[\s,]+/).filter(Boolean);
const readJson = (file) => JSON.parse(readFileSync(file, "utf8"));
const writeJsonAtomic = (file, obj) => {
  mkdirSync(dirname(file), { recursive: true });
  const tmp = `${file}.tmp.${process.pid}`;
  writeFileSync(tmp, JSON.stringify(obj, null, 2) + "\n");
  // rename is atomic on one filesystem
  execFileSync("mv", ["-f", tmp, file]);
};
export const sha256Hex = (buf) => createHash("sha256").update(buf).digest("hex");
const imageRef = (m, name, digest = m.images[name].digest) => `${m.registry}/${m.namespace}/${name}@${digest}`;

// ── record-build ─────────────────────────────────────────────────────────────
export function recordBuild(args) {
  const image = need(args, "image");
  const meta = readJson(need(args, "metadata"));
  const digest = meta["containerimage.digest"];
  if (!DIGEST_RE.test(String(digest))) {
    throw new Error(`buildx metadata for ${image} has no valid containerimage.digest (got ${JSON.stringify(digest)}) — the push did not complete`);
  }
  const started = Number(args["started-epoch"] ?? 0);
  const ended = Number(args["ended-epoch"] ?? 0);
  const rec = {
    image,
    digest,
    ref: args.ref ?? null,
    cache_ref: args["cache-ref"] ?? null,
    cache_mode: args["cache-mode"] ?? "unknown", // cached | clean-retry
    duration_s: ended && started ? ended - started : null,
  };
  writeJsonAtomic(need(args, "out"), rec);
  return rec;
}

// ── create ───────────────────────────────────────────────────────────────────
export function createManifest(args) {
  const allImages = list(need(args, "images"));
  const buildDir = args["build-dir"];
  const prev = args.previous && existsSync(args.previous) ? readJson(args.previous) : null;
  const security = args.security && existsSync(args.security) ? readJson(args.security) : { status: "SKIPPED" };
  const registry = need(args, "registry");
  const namespace = need(args, "namespace");
  if (prev && (prev.registry !== registry || prev.namespace !== namespace)) {
    throw new Error(`previous release is for ${prev.registry}/${prev.namespace}, this build is ${registry}/${namespace}; refusing to carry images across registries`);
  }
  const images = {};
  for (const name of allImages) {
    const f = buildDir ? join(buildDir, `${name}.json`) : null;
    if (f && existsSync(f)) {
      const b = readJson(f);
      if (!DIGEST_RE.test(b.digest)) throw new Error(`build record for ${name} has an invalid digest`);
      images[name] = { digest: b.digest, source: "built", security: { status: security.images?.[name]?.status ?? security.status } };
    } else if (prev?.images?.[name]?.digest) {
      // Unchanged image: the digest from the PREVIOUS RELEASE, never whatever :latest is today.
      images[name] = {
        digest: prev.images[name].digest,
        source: "carried",
        carried_from: prev.release_id,
        security: prev.images[name].security ?? { status: "PASS" },
      };
    } else {
      throw new Error(`image '${name}' was not built in this run and the previous release has no digest for it — cannot compose a complete release (rebuild it, e.g. BUILD_ALL)`);
    }
  }
  const manifest = {
    schema: SCHEMA,
    project: args.project ?? "blisswork",
    release_id: need(args, "release-id"),
    git_commit: need(args, "commit"),
    jenkins_build: Number(need(args, "build")),
    created_at: args["created-at"] ?? new Date().toISOString(),
    environment: args.environment ?? "production",
    registry,
    namespace,
    previous_release_id: prev?.release_id ?? null,
    security: {
      status: security.status,
      scanner: security.scanner ?? "trivy",
      severity: security.severity ?? null,
      policy: security.policy ?? null,
      ignore_unfixed: security.ignore_unfixed ?? null,
    },
    eligible_for_production: security.status === "PASS",
    images,
  };
  const problems = validateManifest(manifest, { images: allImages });
  if (problems.length) throw new Error("generated manifest is invalid:\n  - " + problems.join("\n  - "));
  writeJsonAtomic(need(args, "out"), manifest);
  return manifest;
}

// ── validate ─────────────────────────────────────────────────────────────────
export function validateManifest(m, opts = {}) {
  const p = [];
  if (!m || typeof m !== "object") return ["manifest is not an object"];
  if (m.schema !== SCHEMA) p.push(`unsupported schema ${m.schema}`);
  for (const k of ["project", "release_id", "git_commit", "registry", "namespace", "environment"]) {
    if (!m[k] || typeof m[k] !== "string") p.push(`missing ${k}`);
  }
  if (!/^[0-9a-f]{40}$/.test(m.git_commit ?? "")) p.push("git_commit must be a full 40-char SHA");
  if (!/^[A-Za-z0-9][A-Za-z0-9._-]*$/.test(m.release_id ?? "")) p.push("release_id has unsafe characters");
  if (!Number.isInteger(m.jenkins_build)) p.push("jenkins_build must be an integer");
  if (!m.created_at || Number.isNaN(Date.parse(m.created_at))) p.push("created_at is not a timestamp");
  if (!m.images || typeof m.images !== "object" || !Object.keys(m.images).length) p.push("images is empty");
  for (const [name, im] of Object.entries(m.images ?? {})) {
    if (!/^[a-z0-9][a-z0-9._-]*$/.test(name)) p.push(`image name '${name}' is not valid`);
    if (!DIGEST_RE.test(im?.digest ?? "")) p.push(`${name}: digest is not sha256:<64 hex> (got ${JSON.stringify(im?.digest)})`);
  }
  if (opts.images) {
    for (const n of opts.images) if (!m.images?.[n]) p.push(`complete release must include '${n}'`);
  }
  if (opts.commit && m.git_commit !== opts.commit) p.push(`manifest is for commit ${m.git_commit}, expected ${opts.commit}`);
  if (opts.registry && m.registry !== opts.registry) p.push(`manifest registry is ${m.registry}, expected ${opts.registry}`);
  if (opts.namespace && m.namespace !== opts.namespace) p.push(`manifest namespace is ${m.namespace}, expected ${opts.namespace}`);
  if (opts.requireEligible && !(m.eligible_for_production === true && m.security?.status === "PASS")) {
    p.push(`release is not eligible for production (security status: ${m.security?.status ?? "unknown"})`);
  }
  return p;
}

// ── registry-verify ──────────────────────────────────────────────────────────
const MANIFEST_ACCEPT = [
  "application/vnd.oci.image.manifest.v1+json",
  "application/vnd.oci.image.index.v1+json",
  "application/vnd.docker.distribution.manifest.v2+json",
  "application/vnd.docker.distribution.manifest.list.v2+json",
].join(", ");

export async function registryVerify(m, opts) {
  const { scheme = "https", user, pass, builtTag, tagsAll = [], concurrency = 4 } = opts;
  const base = `${scheme}://${m.registry}`;
  const headers = { Accept: MANIFEST_ACCEPT };
  if (user) headers.Authorization = "Basic " + Buffer.from(`${user}:${pass ?? ""}`).toString("base64");
  const results = {};
  const fail = (name, why) => { results[name] = { status: "FAIL", reason: why }; };

  // The registry itself (distinct from a single image so the message names the real problem).
  try {
    const r = await fetch(`${base}/v2/`, { headers, signal: AbortSignal.timeout(20000) });
    if (r.status !== 200) throw new Error(`GET /v2/ returned HTTP ${r.status}`);
  } catch (e) {
    return { status: "FAIL", registry: m.registry, error: `registry unreachable or rejected credentials: ${e.message}`, images: {} };
  }

  const names = Object.keys(m.images);
  let next = 0;
  const worker = async () => {
    while (next < names.length) {
      const name = names[next++];
      const want = m.images[name].digest;
      const url = `${base}/v2/${m.namespace}/${name}/manifests/${want}`;
      try {
        const r = await fetch(url, { headers, signal: AbortSignal.timeout(30000) });
        if (r.status === 404) { fail(name, `digest ${want} (or repository ${m.namespace}/${name}) not found in the registry`); continue; }
        if (r.status !== 200) { fail(name, `GET manifest returned HTTP ${r.status}`); continue; }
        const body = Buffer.from(await r.arrayBuffer());
        const actual = "sha256:" + sha256Hex(body);
        const header = r.headers.get("docker-content-digest");
        if (header && header !== want) { fail(name, `registry reports Docker-Content-Digest ${header}, manifest says ${want}`); continue; }
        if (actual !== want) { fail(name, `manifest bytes hash to ${actual}, not ${want} (corrupt or substituted content)`); continue; }
        results[name] = { status: "PASS", digest: want };
        // Convenience tags (sha / bN / latest) must point at THIS digest — never the reverse.
        for (const tag of tagsAll) {
          const t = await fetch(`${base}/v2/${m.namespace}/${name}/manifests/${tag}`, { method: "HEAD", headers, signal: AbortSignal.timeout(30000) });
          const td = t.headers.get("docker-content-digest");
          if (t.status !== 200 || td !== want) { fail(name, `tag ${tag} resolves to ${td ?? "HTTP " + t.status}, not the release digest ${want}`); break; }
        }
        if (results[name].status === "PASS" && builtTag && m.images[name].source === "built") {
          const t = await fetch(`${base}/v2/${m.namespace}/${name}/manifests/${builtTag}`, { method: "HEAD", headers, signal: AbortSignal.timeout(30000) });
          const td = t.headers.get("docker-content-digest");
          if (t.status !== 200 || td !== want) {
            fail(name, `candidate tag ${builtTag} resolves to ${td ?? "HTTP " + t.status}, not the manifest digest ${want}`);
          }
        }
      } catch (e) {
        fail(name, `request failed: ${e.message}`);
      }
    }
  };
  await Promise.all(Array.from({ length: Math.max(1, Math.min(concurrency, names.length)) }, worker));
  const bad = Object.values(results).filter((r) => r.status !== "PASS").length;
  return { status: bad === 0 && Object.keys(results).length === names.length ? "PASS" : "FAIL", registry: m.registry, images: results };
}

// ── registry-probe-readonly ──────────────────────────────────────────────────
// The credential the DEPLOYMENT VM uses must be able to pull and must NOT be
// able to push. Pull is proven by fetching a real manifest; push by asking to
// open a blob upload, which a read-only identity must be refused (401/403).
export async function probeReadOnly(m, { scheme = "https", user, pass }) {
  const base = `${scheme}://${m.registry}`;
  const headers = {};
  if (user) headers.Authorization = "Basic " + Buffer.from(`${user}:${pass ?? ""}`).toString("base64");
  const name = Object.keys(m.images)[0];
  const pull = await fetch(`${base}/v2/${m.namespace}/${name}/manifests/${m.images[name].digest}`, { method: "HEAD", headers: { ...headers, Accept: MANIFEST_ACCEPT }, signal: AbortSignal.timeout(30000) });
  if (pull.status !== 200) return { ok: false, reason: `pull credential cannot read ${name}@${m.images[name].digest} (HTTP ${pull.status})` };
  const push = await fetch(`${base}/v2/${m.namespace}/${name}/blobs/uploads/`, { method: "POST", headers, signal: AbortSignal.timeout(30000) });
  if (push.status === 401 || push.status === 403) return { ok: true };
  if (push.status === 202) {
    // The registry OPENED an upload: this credential can push. Abandon the session, then fail.
    const loc = push.headers.get("location");
    if (loc) await fetch(loc.startsWith("http") ? loc : `${base}${loc}`, { method: "DELETE", headers, signal: AbortSignal.timeout(30000) }).catch(() => {});
    return { ok: false, reason: "the pull credential was allowed to open a blob upload — it has PUSH permission and must not be used on the production host" };
  }
  return { ok: false, reason: `unexpected HTTP ${push.status} when probing push permission` };
}

// ── services: which compose service runs which digest ────────────────────────
export function serviceDigests(m, defined) {
  const have = new Set(defined);
  const rows = [];
  for (const name of Object.keys(m.images).sort()) {
    for (const svc of IMAGE_SERVICES[name] ?? [name]) if (have.has(svc)) rows.push([name, svc, m.images[name].digest]);
  }
  return rows;
}

// ── security-gate ────────────────────────────────────────────────────────────
export function securityGate({ dir, images, digests, severities, mode, ignoreUnfixed }) {
  const sev = severities.map((s) => s.toUpperCase());
  const out = { status: "PASS", scanner: "trivy", severity: sev.join(","), policy: mode, ignore_unfixed: ignoreUnfixed, images: {} };
  for (const name of images) {
    const f = join(dir, `${name}.json`);
    const rec = { status: "PASS", digest: digests[name] ?? null, counts: {} };
    out.images[name] = rec;
    if (!existsSync(f)) { rec.status = "FAIL"; rec.reason = "no scan report — the scan did not run for this image"; continue; }
    let rep;
    try { rep = readJson(f); } catch { rec.status = "FAIL"; rec.reason = "scan report is not valid JSON"; continue; }
    // The report must be about the exact artifact that goes into the release.
    const artifact = String(rep.ArtifactName ?? "");
    if (!digests[name] || !artifact.includes(digests[name])) {
      rec.status = "FAIL";
      rec.reason = `report is for '${artifact || "unknown"}', not digest ${digests[name]} — scanned the wrong artifact`;
      continue;
    }
    for (const r of rep.Results ?? []) {
      for (const v of r.Vulnerabilities ?? []) {
        const s = String(v.Severity ?? "").toUpperCase();
        if (sev.includes(s)) rec.counts[s] = (rec.counts[s] ?? 0) + 1;
      }
    }
    const total = Object.values(rec.counts).reduce((a, b) => a + b, 0);
    if (total > 0) rec.status = "FAIL", rec.reason = `${total} blocking finding(s): ${JSON.stringify(rec.counts)}`;
  }
  if (Object.values(out.images).some((r) => r.status !== "PASS")) out.status = "FAIL";
  return out;
}

// ── compose-override ─────────────────────────────────────────────────────────
export function composeOverride(m, defined) {
  const have = new Set(defined);
  const lines = [
    "# GENERATED by scripts/ci/release-manifest.mjs — do not edit.",
    `# Release ${m.release_id} (commit ${m.git_commit}). Pins every service to an image DIGEST.`,
    "services:",
  ];
  let n = 0;
  for (const name of Object.keys(m.images).sort()) {
    for (const svc of IMAGE_SERVICES[name] ?? [name]) {
      if (!have.has(svc)) continue;
      lines.push(`  ${svc}:`, `    image: ${imageRef(m, name)}`);
      n++;
    }
  }
  if (n === 0) throw new Error("no service in the compose project maps to an image in this release");
  return lines.join("\n") + "\n";
}

// ── baseline (adopt what the host runs today, so the FIRST release can roll back by digest) ─────
export function baselineManifest({ registryPrefix, tag, releaseId, commit, images, inspect }) {
  const slash = registryPrefix.indexOf("/");
  const registry = registryPrefix.slice(0, slash);
  const namespace = registryPrefix.slice(slash + 1);
  const out = {};
  const missing = [];
  for (const name of images) {
    let digests = [];
    try { digests = inspect(`${registryPrefix}/${name}:${tag}`); } catch { /* not present locally */ }
    const mine = digests.filter((d) => d.startsWith(`${registryPrefix}/${name}@`)).map((d) => d.split("@")[1]);
    if (mine.length === 1 && DIGEST_RE.test(mine[0])) out[name] = { digest: mine[0], source: "baseline" };
    else missing.push(name);
  }
  return {
    manifest: {
      schema: SCHEMA, project: "blisswork", release_id: releaseId, git_commit: commit, jenkins_build: 0,
      created_at: new Date().toISOString(), environment: "production", registry, namespace,
      previous_release_id: null, security: { status: "BASELINE" }, eligible_for_production: false, images: out,
    },
    missing,
  };
}

// DOCKER_CMD lets a host that needs it say "sudo docker".
const dockerRepoDigests = (ref) => {
  const [bin, ...pre] = (process.env.DOCKER_CMD || "docker").split(/\s+/).filter(Boolean);
  return JSON.parse(
    execFileSync(bin, [...pre, "image", "inspect", "--format", "{{json .RepoDigests}}", ref], { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] }).trim() || "[]",
  );
};

// ── prune-list ───────────────────────────────────────────────────────────────
// Image retention policy: 1 current release + at most 1 previous (the rollback target).
// The Makefile passes its own MAX_TOTAL_IMAGE_VERSIONS; this is only the CLI fallback.
export const MAX_CURRENT_IMAGES = 1;
export const MAX_PREVIOUS_IMAGES = 1;
export const MAX_TOTAL_IMAGE_VERSIONS = MAX_CURRENT_IMAGES + MAX_PREVIOUS_IMAGES;

// `keepIds` (the active release and its rollback target) are authoritative and always kept.
// Only the REMAINING slots up to `keep` go to the newest other releases, so a newer FAILED
// release left on disk cannot push the real rollback release out of the window, and the
// window is never exceeded by the union of the two rules.
export function pruneList({ dir, keep, keepIds }) {
  if (!existsSync(dir)) return [];
  const rel = readdirSync(dir)
    .map((id) => ({ id, file: join(dir, id, "manifest.json") }))
    .filter((r) => existsSync(r.file))
    .map((r) => ({ ...r, mtime: statSync(r.file).mtimeMs, m: readJson(r.file) }))
    .sort((a, b) => b.mtime - a.mtime);
  const existing = new Set(rel.map((r) => r.id));
  const kept = new Set([...keepIds].filter((id) => existing.has(id)));
  for (const r of rel) {
    if (kept.size >= keep) break;
    kept.add(r.id);
  }
  const live = new Set();
  for (const r of rel) if (kept.has(r.id)) for (const [n, im] of Object.entries(r.m.images)) live.add(imageRef(r.m, n, im.digest));
  const drop = new Set();
  for (const r of rel) {
    if (kept.has(r.id)) continue;
    for (const [n, im] of Object.entries(r.m.images)) {
      const ref = imageRef(r.m, n, im.digest);
      if (!live.has(ref)) drop.add(ref);
    }
  }
  return [...drop].sort();
}

// ── summary ──────────────────────────────────────────────────────────────────
export function summary(m, status = {}) {
  const w = Math.max(5, ...Object.keys(m.images).map((n) => n.length));
  const rows = Object.keys(m.images).sort().map((n) => `${n.padEnd(w)}  ${m.images[n].digest}  ${m.images[n].source}`);
  return [
    "BlissWork Release",
    "-----------------",
    `Git commit:    ${m.git_commit}`,
    `Jenkins build: ${m.jenkins_build}`,
    `Release ID:    ${m.release_id}`,
    "",
    `${"Image".padEnd(w)}  Digest${" ".repeat(66)}Source`,
    ...rows,
    "",
    `Security:   ${status.security ?? m.security?.status ?? "UNKNOWN"}`,
    `Registry:   ${status.registry ?? "UNKNOWN"}`,
    `Release:    ${status.release ?? "UNKNOWN"}`,
    `Deployment: ${status.deployment ?? "UNKNOWN"}`,
  ].join("\n");
}

// ── CLI ──────────────────────────────────────────────────────────────────────
const getPath = (o, path) => path.split(".").reduce((a, k) => (a == null ? a : a[k]), o);

async function main() {
  const [cmd, ...rest] = process.argv.slice(2);
  const args = parseArgs(rest);
  switch (cmd) {
    case "record-build": {
      const r = recordBuild(args);
      console.log(`${r.image}: ${r.digest}`);
      return 0;
    }
    case "create": {
      const m = createManifest(args);
      const built = Object.values(m.images).filter((i) => i.source === "built").length;
      console.log(`release ${m.release_id}: ${Object.keys(m.images).length} images (${built} built, ${Object.keys(m.images).length - built} carried from ${m.previous_release_id ?? "nothing"}); production-eligible=${m.eligible_for_production}`);
      return 0;
    }
    case "validate": {
      const m = readJson(need(args, "manifest"));
      const p = validateManifest(m, {
        images: args.images ? list(args.images) : undefined,
        commit: args.commit,
        registry: args.registry,
        namespace: args.namespace,
        requireEligible: Boolean(args["require-eligible"]),
      });
      if (p.length) { console.error("release manifest INVALID:\n  - " + p.join("\n  - ")); return 1; }
      console.log(`release manifest OK: ${m.release_id} (${Object.keys(m.images).length} images)`);
      return 0;
    }
    case "field": {
      const v = getPath(readJson(need(args, "manifest")), need(args, "key"));
      if (v === undefined || v === null) return 1;
      console.log(typeof v === "object" ? JSON.stringify(v) : String(v));
      return 0;
    }
    case "registry-verify": {
      const m = readJson(need(args, "manifest"));
      if (args.only) {
        const only = new Set(list(args.only));
        m.images = Object.fromEntries(Object.entries(m.images).filter(([n]) => only.has(n)));
      }
      const rep = await registryVerify(m, {
        scheme: args.scheme ?? "https",
        user: process.env.REGISTRY_USER,
        pass: process.env.REGISTRY_PASS,
        builtTag: args["built-tag"],
        tagsAll: list(args["tags-all"]),
      });
      if (args.report) writeJsonAtomic(args.report, rep);
      if (args["failed-out"]) {
        // A registry that cannot be reached at all proves NOTHING: treat every image as failed.
        const failed = rep.error ? Object.keys(m.images) : Object.entries(rep.images).filter(([, r]) => r.status !== "PASS").map(([n]) => n);
        mkdirSync(dirname(args["failed-out"]), { recursive: true });
        writeFileSync(args["failed-out"], failed.join(" ") + "\n");
      }
      if (rep.error) console.error(rep.error);
      for (const [n, r] of Object.entries(rep.images)) console.log(`${r.status}  ${n}  ${r.digest ?? r.reason}`);
      console.log(`registry verification: ${rep.status}`);
      return rep.status === "PASS" ? 0 : 1;
    }
    case "probe-readonly": {
      const r = await probeReadOnly(readJson(need(args, "manifest")), {
        scheme: args.scheme ?? "https", user: process.env.REGISTRY_USER, pass: process.env.REGISTRY_PASS,
      });
      if (!r.ok) { console.error(`deployer credential check FAILED: ${r.reason}`); return 1; }
      console.log("deployer credential check: can pull, cannot push");
      return 0;
    }
    case "image-names": {
      console.log(Object.keys(readJson(need(args, "manifest")).images).join(" "));
      return 0;
    }
    case "services": {
      for (const r of serviceDigests(readJson(need(args, "manifest")), list(need(args, "defined")))) console.log(r.join(" "));
      return 0;
    }
    case "security-gate": {
      if (args.skipped) {
        const out = { status: "SKIPPED", scanner: "trivy", policy: "skipped", images: {} };
        writeJsonAtomic(need(args, "out"), out);
        console.log("security: SKIPPED — this release is NOT eligible for production");
        return 0;
      }
      const images = list(need(args, "images"));
      const digests = {};
      for (const n of images) {
        const b = join(need(args, "build-dir"), `${n}.json`);
        digests[n] = existsSync(b) ? readJson(b).digest : null;
      }
      const mode = args.mode ?? "enforce";
      const out = securityGate({
        dir: need(args, "dir"), images, digests,
        severities: list(args.severity ?? "HIGH,CRITICAL"), mode,
        ignoreUnfixed: args["ignore-unfixed"] !== "false",
      });
      writeJsonAtomic(need(args, "out"), out);
      for (const [n, r] of Object.entries(out.images)) console.log(`${r.status}  ${n}  ${r.digest ?? "?"}${r.reason ? "  — " + r.reason : ""}`);
      console.log(`security gate (${mode}, severity ${out.severity}): ${out.status}`);
      // report-only never fails the build — but the release is then marked ineligible by `create`.
      return out.status === "PASS" || mode === "report-only" ? 0 : 1;
    }
    case "compose-override": {
      const m = readJson(need(args, "manifest"));
      const text = composeOverride(m, list(need(args, "defined")));
      mkdirSync(dirname(need(args, "out")), { recursive: true });
      writeFileSync(args.out, text);
      return 0;
    }
    case "baseline": {
      const { manifest, missing } = baselineManifest({
        registryPrefix: need(args, "registry-prefix"), tag: need(args, "tag"),
        releaseId: need(args, "release-id"), commit: need(args, "commit"),
        images: list(need(args, "images")), inspect: dockerRepoDigests,
      });
      if (missing.length) { console.error(`baseline: no registry digest recorded locally for: ${missing.join(", ")}`); return 1; }
      writeJsonAtomic(need(args, "out"), manifest);
      console.log(`baseline manifest ${manifest.release_id}: ${Object.keys(manifest.images).length} images`);
      return 0;
    }
    case "prune-list": {
      const refs = pruneList({ dir: need(args, "dir"), keep: Number(args.keep ?? MAX_TOTAL_IMAGE_VERSIONS), keepIds: list(args["keep-ids"]) });
      for (const r of refs) console.log(r);
      return 0;
    }
    case "summary": {
      console.log(summary(readJson(need(args, "manifest")), {
        security: args.security, registry: args.registry, release: args.release, deployment: args.deployment,
      }));
      return 0;
    }
    default:
      console.error("usage: release-manifest.mjs <record-build|create|validate|field|registry-verify|probe-readonly|services|image-names|security-gate|compose-override|baseline|prune-list|summary> [--flags]");
      return 2;
  }
}

const isMain = process.argv[1] && import.meta.url === new URL(`file://${process.argv[1]}`).href;
if (isMain) {
  main().then((c) => process.exit(c), (e) => {
    console.error(`release-manifest: ${e.message}`);
    process.exit(e instanceof UsageError ? 2 : 1);
  });
}
