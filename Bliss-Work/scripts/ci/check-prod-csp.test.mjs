// NOT RUN — NON-PRODUCTION HOST REQUIRED (written source-only; never executed).
// Picked up by the existing Jenkins step `node --test scripts/ci/*.test.mjs`.
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { caddyPolicies, loopbackSources, metaPolicies, mountedCaddyfile, problemsIn, run } from "./check-prod-csp.mjs";

const DIRTY = `header Content-Security-Policy "default-src 'self'; connect-src 'self' https: wss: http://localhost:* ws://localhost:*; object-src 'none'"`;
const CLEAN = `header Content-Security-Policy "default-src 'self'; connect-src 'self' https: wss:; object-src 'none'"`;

test("loopbackSources finds loopback origins and nothing else", () => {
  assert.deepEqual(loopbackSources("connect-src 'self' https: wss: http://localhost:* ws://127.0.0.1:8001"), ["http://localhost:*", "ws://127.0.0.1:8001"]);
  assert.deepEqual(loopbackSources("connect-src 'self' https://localhost.evil.example https://cdn.example.com"), []);
});

test("caddyPolicies reads header and in-block forms with line numbers", () => {
  const text = `a\n\t\t${CLEAN}\nheader {\n\tContent-Security-Policy "default-src 'none'"\n}\n`;
  const found = caddyPolicies(text);
  assert.equal(found.length, 2);
  assert.equal(found[0].line, 2);
});

test("a dirty Caddy header is reported, a clean one is not", () => {
  assert.equal(problemsIn("x", caddyPolicies(DIRTY)).length, 1);
  assert.equal(problemsIn("x", caddyPolicies(CLEAN)).length, 0);
});

test("metaPolicies reads CSP meta in either attribute order and ignores other meta tags", () => {
  const html = `<meta http-equiv="Content-Security-Policy" content="connect-src http://localhost:*"><meta content="connect-src https:" http-equiv="Content-Security-Policy"><meta name="x" content="http://localhost:*">`;
  const found = metaPolicies(html);
  assert.equal(found.length, 2);
  assert.equal(problemsIn("dist", found).length, 1);
});

test("mountedCaddyfile follows the compose mount line", () => {
  assert.equal(mountedCaddyfile("    volumes:\n      - ./infra/caddy/Caddyfile.internal:/etc/caddy/Caddyfile:ro  # note\n"), "infra/caddy/Caddyfile.internal");
  assert.equal(mountedCaddyfile("nothing here"), null);
});

function fixture({ internal, plugin = true, dist }) {
  const dir = mkdtempSync(join(tmpdir(), "csp-"));
  mkdirSync(join(dir, "infra/caddy"), { recursive: true });
  mkdirSync(join(dir, "apps/web/dist"), { recursive: true });
  writeFileSync(join(dir, "docker-compose.prod.yml"), "      - ./infra/caddy/Caddyfile.internal:/etc/caddy/Caddyfile:ro\n");
  writeFileSync(join(dir, "infra/caddy/Caddyfile.internal"), internal);
  writeFileSync(join(dir, "infra/caddy/Caddyfile"), CLEAN);
  writeFileSync(join(dir, "infra/caddy/Caddyfile.waf"), CLEAN);
  writeFileSync(join(dir, "apps/web/vite.config.ts"), plugin ? "plugins: [productionCsp(mode)]" : "plugins: []");
  if (dist) writeFileSync(join(dir, "apps/web/dist/index.html"), dist);
  return dir;
}

test("run: clean fixture passes", () => {
  assert.deepEqual(run({ base: fixture({ internal: CLEAN }) }).problems, []);
});

test("run: loopback in the MOUNTED file fails", () => {
  const { problems } = run({ base: fixture({ internal: DIRTY }) });
  assert.equal(problems.length, 1);
  assert.match(problems[0], /Caddyfile\.internal:1/);
});

test("run: missing plugin wiring fails", () => {
  assert.equal(run({ base: fixture({ internal: CLEAN, plugin: false }) }).problems.length, 1);
});

test("run --dist: dirty built index.html fails, clean passes", () => {
  const dirty = `<meta http-equiv="Content-Security-Policy" content="connect-src 'self' http://localhost:*">`;
  const clean = `<meta http-equiv="Content-Security-Policy" content="connect-src 'self' https: wss:">`;
  assert.equal(run({ dist: true, base: fixture({ internal: CLEAN, dist: dirty }) }).problems.length, 1);
  assert.deepEqual(run({ dist: true, base: fixture({ internal: CLEAN, dist: clean }) }).problems, []);
});

test("the real repository's selected edge config is clean", () => {
  assert.deepEqual(run().problems, []);
});
