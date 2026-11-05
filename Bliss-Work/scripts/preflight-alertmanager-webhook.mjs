#!/usr/bin/env node
/**
 * Host-side preflight for the Alertmanager webhook secret. Run BEFORE
 * recreating the alertmanager container.
 *
 * Why this exists: Alertmanager reads `url_file` lazily, per notification. A
 * file that is not a URL (a placeholder, a bare token) does not fail startup —
 * the container reports "ready" — but every notification then fails
 * ("unsupported protocol scheme") and nothing reaches a human. So readiness is
 * not evidence of delivery; this check is the earliest point the problem shows.
 *
 * The secret is NEVER printed: output is pass/fail per property only.
 * Not part of CI (`check-alertmanager-prod` is the repo-static guard); this one
 * reads a file that only exists on the deployment host.
 *
 * Usage:  node scripts/preflight-alertmanager-webhook.mjs [env-file ...]
 *         (default env files: .env then .env.prod; later files win)
 */
import { readFileSync, statSync } from "node:fs";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const envFiles = process.argv.slice(2);
if (!envFiles.length) envFiles.push(join(ROOT, ".env"), join(ROOT, ".env.prod"));

let path = process.env.ALERTMANAGER_WEBHOOK_URL_FILE ?? "";
for (const f of envFiles) {
  try {
    const m = [...readFileSync(f, "utf8").matchAll(/^ALERTMANAGER_WEBHOOK_URL_FILE=(.*)$/gm)].pop();
    if (m) path = m[1].trim().replace(/^["']|["']$/g, "");
  } catch { /* an absent env file is not an error here */ }
}

const checks = [];
const check = (name, ok) => checks.push([name, Boolean(ok)]);
check("ALERTMANAGER_WEBHOOK_URL_FILE is set", path);

let raw = "";
try {
  check("path is a regular file (not a directory docker auto-created)", statSync(path).isFile());
  raw = readFileSync(path, "utf8");
} catch {
  check("file is readable", false);
}
const value = raw.trim();
let url = null;
try { url = new URL(value); } catch { /* not a URL */ }

check("content is a single line", value !== "" && !/[\r\n]/.test(value));
check("content parses as a URL", url);
check("scheme is https", url?.protocol === "https:");
check("host is present and not loopback/in-stack", url?.hostname && !/^(localhost|127\.|0\.0\.0\.0|otel-collector|alertmanager|prometheus)/i.test(url.hostname));
check("no placeholder text (CHANGE_ME / example.com / <...>)", value !== "" && !/change_?me|example\.(com|org)|[<>]|placeholder/i.test(value));

for (const [name, ok] of checks) console.log(`${ok ? "PASS" : "FAIL"}  ${name}`);
const failed = checks.filter(([, ok]) => !ok).length;
console.log(failed ? `\npreflight-alertmanager-webhook: ${failed} check(s) failed — do NOT recreate alertmanager yet` : "\npreflight-alertmanager-webhook: OK");
process.exit(failed ? 1 : 0);
