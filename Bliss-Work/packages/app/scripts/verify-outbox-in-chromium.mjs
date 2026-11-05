#!/usr/bin/env node
/**
 * Verifies the activity outbox's IndexedDB backend in a REAL Chromium — the things jsdom cannot
 * show: transactions, concurrent tabs, a renderer that actually crashes, a real reload, a real
 * (emulated) network drop, Web Locks.
 *
 *   node packages/app/scripts/verify-outbox-in-chromium.mjs
 *   CHROME_BIN=/path/to/chrome-headless-shell node …      # if auto-detection fails
 *
 * Opt-in (needs a Chromium and a free port); not part of `vitest`. Exit code 1 on any failure.
 * The server here only counts what it is sent; delivery-side idempotency of the real service is
 * covered by telemetry-svc's own tests.
 */
import { spawn } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, "../../..");
const require = createRequire(import.meta.url);
const WebSocket = require(path.join(root, "node_modules/ws"));
const esbuild = path.join(root, "node_modules/.bin/esbuild");

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const dbg = (...a) => process.env.VERIFY_DEBUG && console.error("[dbg]", ...a);
const results = [];
const check = (name, ok, detail = "") => {
  results.push(ok);
  console.log(`${ok ? "PASS" : "FAIL"}  ${name}${detail ? "  — " + detail : ""}`);
};

function findChrome() {
  if (process.env.CHROME_BIN) return process.env.CHROME_BIN;
  const base = path.join(os.homedir(), ".cache/ms-playwright");
  for (const d of fs.existsSync(base) ? fs.readdirSync(base) : []) {
    for (const rel of ["chrome-headless-shell-linux64/chrome-headless-shell", "chrome-linux/chrome"]) {
      const p = path.join(base, d, rel);
      if (fs.existsSync(p)) return p;
    }
  }
  throw new Error("No Chromium found: set CHROME_BIN");
}

// ── build the page ────────────────────────────────────────────────────────────
const work = fs.mkdtempSync(path.join(os.homedir(), ".outbox-verify-"));
await new Promise((res, rej) =>
  spawn(esbuild, [path.join(here, "outbox-page.ts"), "--bundle", "--format=iife", `--outfile=${work}/bundle.js`, "--platform=browser",
    "--target=chrome110", `--alias:@taskboard/shared=${root}/packages/shared/src/index.ts`, "--log-level=error"], { stdio: "inherit" })
    .on("exit", (c) => (c === 0 ? res() : rej(new Error("esbuild failed")))));

// ── a counting endpoint ───────────────────────────────────────────────────────
const server = { received: new Map(), posts: 0, fail: false };
const web = http.createServer((req, res) => {
  if (req.method === "POST" && req.url === "/telemetry/intervals") {
    let body = "";
    req.on("data", (c) => (body += c));
    req.on("end", () => {
      if (server.fail) { res.writeHead(503); return res.end(); }
      server.posts++;
      const batch = JSON.parse(body);
      let dup = 0;
      for (const iv of batch.intervals) { if (server.received.has(iv.id)) dup++; server.received.set(iv.id, (server.received.get(iv.id) ?? 0) + 1); }
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ accepted: batch.intervals.length - dup, duplicates: dup, rejected: [], serverNow: new Date().toISOString() }));
    });
    return;
  }
  if (req.url.startsWith("/bundle.js")) { res.writeHead(200, { "content-type": "text/javascript" }); return res.end(fs.readFileSync(`${work}/bundle.js`)); }
  res.writeHead(200, { "content-type": "text/html" });
  res.end("<!doctype html><title>outbox</title><script src=/bundle.js></script>");
}).listen(0, "127.0.0.1");
await new Promise((r) => web.on("listening", r));
const ORIGIN = `http://127.0.0.1:${web.address().port}/`;

// ── Chromium over CDP ─────────────────────────────────────────────────────────
const PORT = 9340 + Math.floor(Math.random() * 50);
dbg("chrome:", findChrome());
const chrome = spawn(findChrome(), ["--headless", "--no-sandbox", "--disable-gpu", `--remote-debugging-port=${PORT}`, `--user-data-dir=${work}/profile`, "about:blank"], { stdio: "ignore" });
let wsUrl;
for (let i = 0; i < 60 && !wsUrl; i++) { try { wsUrl = (await (await fetch(`http://127.0.0.1:${PORT}/json/version`)).json()).webSocketDebuggerUrl; } catch { await sleep(250); } }
dbg("browser ws:", wsUrl);
const ws = new WebSocket(wsUrl);
await new Promise((r) => ws.on("open", r));
let nextId = 0;
const pending = new Map();
const bindings = [];
ws.on("message", (m) => {
  const d = JSON.parse(m);
  if (d.id && pending.has(d.id)) { pending.get(d.id)(d); pending.delete(d.id); }
  if (d.method === "Runtime.bindingCalled") bindings.push({ session: d.sessionId, payload: d.params.payload });
});
const send = (method, params = {}, sessionId) => new Promise((resolve) => { const id = ++nextId; pending.set(id, resolve); ws.send(JSON.stringify({ id, method, params, sessionId })); });

class Tab {
  static async open(url = ORIGIN, wait = true) {
    dbg("createTarget", url);
    const { result: { targetId } } = await send("Target.createTarget", { url });
    const { result: { sessionId } } = await send("Target.attachToTarget", { targetId, flatten: true });
    const t = new Tab(targetId, sessionId);
    await send("Runtime.enable", {}, sessionId);
    await send("Runtime.addBinding", { name: "committed" }, sessionId);
    if (!wait) return t;
    for (let i = 0; i < 40; i++) { if (await t.eval("typeof window.t === 'object'")) return t; await sleep(100); }
    throw new Error("page did not load");
  }
  constructor(targetId, sessionId) { this.targetId = targetId; this.sessionId = sessionId; }
  async eval(expression) {
    dbg("eval", expression.slice(0, 70));
    const r = await send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true }, this.sessionId);
    if (r.result?.exceptionDetails) throw new Error(r.result.exceptionDetails.exception?.description ?? "eval failed");
    return r.result?.result?.value;
  }
  committed() { return bindings.filter((b) => b.session === this.sessionId).map((b) => b.payload); }
  /** Kills the renderer for real. It never answers (it is gone), so this is fire-and-forget. */
  crash() { send("Page.crash", {}, this.sessionId); return sleep(100); }
  close() { return send("Target.closeTarget", { targetId: this.targetId }); }
}
const reset = async () => {
  const t = await Tab.open();
  await t.eval("window.t.init('wipe').then(()=>window.t.detach())");
  await t.close();
  server.received.clear(); server.posts = 0; server.fail = false; bindings.length = 0;
};

try {
  // 1. Concurrent tabs: every tab inserts only its own keys, so none is lost.
  await reset();
  const tabs = await Promise.all([Tab.open(), Tab.open(), Tab.open()]);
  const info = await tabs[0].eval("window.t.init('alice')");
  check("IndexedDB backend is in use (durable) and Web Locks exist", info.durable === true && info.locks === true, JSON.stringify(info));
  await Promise.all(tabs.slice(1).map((t) => t.eval("window.t.init('alice')")));
  const pushed = (await Promise.all(tabs.map((t) => t.eval("(async()=>{const ids=window.t.push(200); await window.t.settle(); return ids})()")))).flat();
  const reader = await Tab.open();
  await reader.eval("window.t.init('alice')");
  const stored = new Set(await reader.eval("window.t.stored()"));
  check("3 tabs pushing 200 intervals each at once: all 600 are stored, none lost", stored.size === 600 && pushed.every((id) => stored.has(id)), `stored ${stored.size} of ${pushed.length}`);

  // 2. One deliverer: all tabs flush at once; the profile-wide lock lets one send.
  const before = server.posts;
  await Promise.all([...tabs, reader].map((t) => t.eval("window.t.flush()")));
  await Promise.all([...tabs, reader].map((t) => t.eval("window.t.flush()")));
  const unique = server.received.size;
  const dupes = [...server.received.values()].filter((n) => n > 1).length;
  check("every interval delivered exactly once with 4 tabs flushing concurrently", unique === 600 && dupes === 0, `unique ${unique}, delivered-twice ${dupes}, posts ${server.posts - before}`);
  check("the shared outbox is empty afterwards", (await reader.eval("window.t.size()")) === 0);
  await Promise.all([...tabs, reader].map((t) => t.close()));

  // 3. Idempotent even without locks: tabs that all send still store each interval once at the receiver.
  await reset();
  const nl = await Promise.all([Tab.open(), Tab.open()]);
  await Promise.all(nl.map((t) => t.eval("window.t.init('alice', true)")));
  await nl[0].eval("(async()=>{window.t.push(150); await window.t.settle()})()");
  await Promise.all(nl.map((t) => t.eval("window.t.flush()")));
  const dup2 = [...server.received.values()].filter((n) => n > 1).length;
  check("no Web Locks: every interval still reaches the receiver (possibly resent, never lost)", server.received.size === 150, `unique ${server.received.size}, resent ${dup2}`);
  await Promise.all(nl.map((t) => t.close()));

  // 4. A renderer that really crashes mid-stream: everything it reported durable survives.
  await reset();
  const victim = await Tab.open();
  await victim.eval("window.t.init('alice')");
  victim.eval("window.t.pushReporting(400)").catch(() => {});
  await sleep(250);
  await victim.crash();
  await sleep(500);
  const reported = victim.committed();
  const survivor = await Tab.open();
  await survivor.eval("window.t.init('alice')");
  const afterCrash = new Set(await survivor.eval("window.t.stored()"));
  const lost = reported.filter((id) => !afterCrash.has(id));
  check("a crashed tab loses nothing it had committed", reported.length > 0 && lost.length === 0, `reported ${reported.length}, lost ${lost.length}, stored ${afterCrash.size}`);
  await survivor.eval("window.t.flush()");
  check("a surviving tab delivers the dead tab's leftovers", [...afterCrash].every((id) => server.received.has(id)), `delivered ${server.received.size}`);
  await survivor.close();

  // 5. A reload recovers the backlog.
  await reset();
  const rl = await Tab.open();
  await rl.eval("window.t.init('alice')");
  await rl.eval("(async()=>{window.t.push(60); await window.t.settle()})()");
  await send("Page.reload", {}, rl.sessionId);
  await sleep(1200);
  for (let i = 0; i < 30 && !(await rl.eval("typeof window.t==='object'").catch(() => false)); i++) await sleep(100);
  await rl.eval("window.t.init('alice')");
  check("after a reload the backlog is still there", (await rl.eval("window.t.size()")) === 60);

  // 6. Offline then online.
  await send("Network.enable", {}, rl.sessionId);
  await send("Network.emulateNetworkConditions", { offline: true, latency: 0, downloadThroughput: -1, uploadThroughput: -1 }, rl.sessionId);
  await rl.eval("(async()=>{window.t.push(40); await window.t.settle()})()");
  const offlineOk = await rl.eval("window.t.flush()");
  const heldOffline = await rl.eval("window.t.size()");
  await send("Network.emulateNetworkConditions", { offline: false, latency: 0, downloadThroughput: -1, uploadThroughput: -1 }, rl.sessionId);
  await rl.eval("(async()=>{let ok=false; for(let i=0;i<5&&!ok;i++){ ok = await window.t.flush(true); await new Promise(r=>setTimeout(r,300)) } return ok})()");
  check("offline: everything is held; online: everything is delivered once", offlineOk === false && heldOffline === 100 && server.received.size === 100 && (await rl.eval("window.t.size()")) === 0,
    `held ${heldOffline}, delivered ${server.received.size}`);
  await rl.close();

  // 7. A server outage (5xx) keeps data; recovery delivers it.
  await reset();
  const so = await Tab.open();
  await so.eval("window.t.init('alice')");
  await so.eval("(async()=>{window.t.push(30); await window.t.settle()})()");
  server.fail = true;
  await so.eval("window.t.flush(true)");
  const heldDuring = await so.eval("window.t.size()");
  server.fail = false;
  await so.eval("(async()=>{for(let i=0;i<5;i++){ await window.t.flush(true); await new Promise(r=>setTimeout(r,200)) }})()");
  check("a 503 keeps every interval; the next flush delivers them", heldDuring === 30 && server.received.size === 30, `held ${heldDuring}, delivered ${server.received.size}`);

  // 8. Ownership: another user attaching deletes the previous user's backlog.
  await so.eval("(async()=>{window.t.push(10); await window.t.settle()})()");
  await send("Page.reload", {}, so.sessionId);
  await sleep(1200);
  for (let i = 0; i < 30 && !(await so.eval("typeof window.t==='object'").catch(() => false)); i++) await sleep(100);
  await so.eval("window.t.init('bob')");
  check("a different user never inherits the previous user's backlog", (await so.eval("window.t.size()")) === 0);
  await so.eval("window.t.init('alice')");
  check("…and it was deleted, not parked", (await so.eval("window.t.size()")) === 0);
  await so.close();

  // 9. No IndexedDB at all: degrades to memory, still delivers, says it is not durable.
  const nb = await Tab.open("about:blank", false);
  await send("Page.enable", {}, nb.sessionId);
  await send("Page.addScriptToEvaluateOnNewDocument", { source: "Object.defineProperty(window,'indexedDB',{value:undefined,configurable:true})" }, nb.sessionId);
  await send("Page.navigate", { url: ORIGIN }, nb.sessionId);
  for (let i = 0; i < 40 && !(await nb.eval("typeof window.t==='object'").catch(() => false)); i++) await sleep(100);
  const nbi = await nb.eval("window.t.init('alice')");
  await reset();
  await nb.eval("(async()=>{window.t.push(20); await window.t.settle(); await window.t.flush(true)})()");
  check("without IndexedDB it falls back to memory (durable=false) and still delivers", nbi.durable === false && server.received.size === 20, JSON.stringify(nbi));
} catch (err) {
  console.error("ERROR", err);
  results.push(false);
} finally {
  chrome.kill("SIGKILL");
  web.close();
  fs.rmSync(work, { recursive: true, force: true });
}
const failed = results.filter((x) => !x).length;
console.log(`\n${results.length - failed}/${results.length} checks passed`);
process.exit(failed ? 1 : 0);
