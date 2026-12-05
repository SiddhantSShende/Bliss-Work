#!/usr/bin/env node
/**
 * Static check: no loopback origin (http://localhost:*, ws://127.0.0.1:*, …) may
 * appear in a PRODUCTION Content-Security-Policy.
 *
 * Checks, all read-only text inspection (no network, no Docker, no build):
 *   1. every `Content-Security-Policy` header in the Caddy files that can be
 *      mounted as the edge (the file docker-compose.prod.yml mounts, plus
 *      Caddyfile and Caddyfile.waf which are its rollback targets);
 *   2. apps/web/vite.config.ts still wires the production-only CSP stripper;
 *   3. with --dist: the built apps/web/dist/index.html <meta> CSP.
 *
 * apps/web/index.html (the SOURCE shell) is deliberately NOT checked: it keeps
 * the loopback sources for `npm run web`, and the production build removes them
 * (apps/web/src/prodCsp.ts). Inert files (Caddyfile.internal.proposed, *.bak.*)
 * are not checked.
 *
 * Usage:  node scripts/ci/check-prod-csp.mjs [--dist]
 * Status: written source-only; NOT RUN — NON-PRODUCTION HOST REQUIRED.
 */
import { existsSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..", "..");

const LOOPBACK =
  /^(?:https?|wss?):\/\/(?:localhost|127\.0\.0\.1|\[::1\]|0\.0\.0\.0)(?::(?:\*|\d+))?(?:\/\S*)?$/i;

/** Loopback sources named in one policy string. */
export function loopbackSources(policy) {
  return policy.split(/[\s;]+/).filter((t) => LOOPBACK.test(t));
}

/** Every CSP policy string declared as a Caddy `header Content-Security-Policy "…"` (or `Content-Security-Policy "…"` inside a header block). */
export function caddyPolicies(text) {
  const out = [];
  const re = /^[ \t]*(?:header[ \t]+)?(?:@\w+[ \t]+)?Content-Security-Policy[ \t]+"([^"]*)"/gim;
  let m;
  while ((m = re.exec(text)) !== null) {
    out.push({ line: text.slice(0, m.index).split("\n").length, policy: m[1] });
  }
  return out;
}

/** Policies in CSP <meta http-equiv> tags of an HTML document. */
export function metaPolicies(html) {
  const out = [];
  for (const tag of html.match(/<meta\b[^>]*>/gi) ?? []) {
    if (!/http-equiv\s*=\s*["']Content-Security-Policy["']/i.test(tag)) continue;
    const m = /\bcontent\s*=\s*"([^"]*)"/i.exec(tag) ?? /\bcontent\s*=\s*'([^']*)'/i.exec(tag);
    if (m) out.push({ line: 0, policy: m[1] });
  }
  return out;
}

export function problemsIn(label, policies) {
  return policies.flatMap(({ line, policy }) => {
    const bad = loopbackSources(policy);
    return bad.length ? [`${label}${line ? `:${line}` : ""}: production CSP allows loopback source(s): ${bad.join(" ")}`] : [];
  });
}

/** The Caddyfile docker-compose.prod.yml mounts as /etc/caddy/Caddyfile (same pattern as the Makefile's deploy_caddy_validate). */
export function mountedCaddyfile(composeText) {
  const m = /^[ \t]*-[ \t]+\.\/(infra\/caddy\/Caddyfile[A-Za-z0-9._-]*):\/etc\/caddy\/Caddyfile:ro/m.exec(composeText);
  return m ? m[1] : null;
}

export function run({ dist = false, base = root } = {}) {
  const problems = [];
  const read = (p) => readFileSync(join(base, p), "utf8");

  const compose = join(base, "docker-compose.prod.yml");
  const mounted = existsSync(compose) ? mountedCaddyfile(read("docker-compose.prod.yml")) : null;
  const targets = [...new Set([mounted, "infra/caddy/Caddyfile", "infra/caddy/Caddyfile.waf"].filter(Boolean))];
  for (const rel of targets) {
    if (!existsSync(join(base, rel))) {
      problems.push(`${rel}: expected edge config not found`);
      continue;
    }
    const policies = caddyPolicies(read(rel));
    if (policies.length === 0) problems.push(`${rel}: no Content-Security-Policy header found (pattern drift?)`);
    problems.push(...problemsIn(rel, policies));
  }

  const vite = "apps/web/vite.config.ts";
  if (!existsSync(join(base, vite)) || !/productionCsp\(mode\)/.test(read(vite))) {
    problems.push(`${vite}: productionCsp(mode) plugin is not wired; the production bundle would keep the dev localhost CSP sources`);
  }

  if (dist) {
    const built = "apps/web/dist/index.html";
    if (!existsSync(join(base, built))) problems.push(`${built}: not found (build first)`);
    else {
      const policies = metaPolicies(read(built));
      if (policies.length === 0) problems.push(`${built}: no CSP <meta> found`);
      problems.push(...problemsIn(built, policies));
    }
  }
  return { problems, checked: targets };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { problems, checked } = run({ dist: process.argv.includes("--dist") });
  if (problems.length) {
    console.error(problems.map((p) => `FAIL ${p}`).join("\n"));
    process.exit(1);
  }
  console.log(`OK: no loopback origin in production CSP (${checked.join(", ")}${process.argv.includes("--dist") ? ", dist/index.html" : ""})`);
}
