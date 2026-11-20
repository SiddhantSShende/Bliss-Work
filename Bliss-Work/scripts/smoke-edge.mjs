/**
 * Layered reachability check for the public edge — names the layer that broke.
 *
 *   node scripts/smoke-edge.mjs https://app.example.com [--expect-ip 1.2.3.4,5.6.7.8]
 *
 * ── Why this exists ──────────────────────────────────────────────────────────
 * The deploy smoke test used to be `curl -fsS https://$DOMAIN/`, which reports
 * "(35) TLS connect error" or "(6) could not resolve host" or "(22) HTTP 5xx"
 * with the same exit-the-deploy outcome. On 2026-11-20 that hid the real fault:
 * the edge answered, but redirected every browser to a hostname that did not
 * reach this server at all. One line of curl output could not say so.
 *
 * Each layer below can only pass if the one before it did, and every failure
 * names its layer, so the operator knows whether to look at DNS, the firewall /
 * port forward, the certificate, or the application:
 *
 *   1 DNS     the name resolves (and, with --expect-ip, to THIS host)
 *   2 TCP     :443 accepts a connection
 *   3 TLS     the handshake completes with a certificate valid for the name
 *   4 HTTP    GET /app answers with the app shell — a redirect to ANOTHER host
 *             is reported with that host run through layers 1-3, because a
 *             browser follows it
 *   5 HTTP→HTTPS  plain :80 redirects to the same host over https
 *
 * No dependencies: node's dns/net/tls/https only. TLS validation is never
 * relaxed — an invalid certificate is a failure, not a warning.
 */
import dns from "node:dns/promises";
import net from "node:net";
import tls from "node:tls";
import https from "node:https";
import http from "node:http";

const args = process.argv.slice(2);
const target = args.find((a) => !a.startsWith("--"));
const ipFlag = args.indexOf("--expect-ip");
const expectIps = ipFlag >= 0 ? (args[ipFlag + 1] || "").split(",").filter(Boolean) : [];
if (!target) {
  console.error("usage: node scripts/smoke-edge.mjs https://host [--expect-ip ip,ip]");
  process.exit(2);
}
const TIMEOUT_MS = 10_000;
let failed = false;
const ok = (m) => console.log(`  ✓ ${m}`);
const warn = (m) => console.warn(`  ! ${m}`);
const fail = (layer, m) => { console.error(`  ✗ [${layer}] ${m}`); failed = true; };

/** Layers 1-3 for one host. Resolves true when all three pass. */
async function checkHost(host, { expect = [], port = 443 } = {}) {
  let addrs;
  try {
    addrs = await dns.lookup(host, { all: true, family: 4 });
  } catch (e) {
    fail("DNS", `${host} does not resolve (${e.code || e.message})`);
    return false;
  }
  const ips = addrs.map((a) => a.address);
  if (expect.length && !ips.some((ip) => expect.includes(ip))) {
    fail("DNS", `${host} resolves to ${ips.join(", ")}, which is not this host (${expect.join(", ")}) — the name does not point here`);
    return false;
  }
  ok(`${host} resolves to ${ips.join(", ")}`);

  const ip = ips[0];
  try {
    await new Promise((resolve, reject) => {
      const s = net.connect({ host: ip, port, timeout: TIMEOUT_MS });
      s.once("connect", () => { s.destroy(); resolve(); });
      s.once("timeout", () => { s.destroy(); reject(new Error("timed out")); });
      s.once("error", reject);
    });
    ok(`${ip}:${port} accepts TCP connections`);
  } catch (e) {
    fail("TCP", `${ip}:${port} unreachable (${e.code || e.message}) — firewall, port forward, or nothing listening`);
    return false;
  }

  try {
    const cert = await new Promise((resolve, reject) => {
      const s = tls.connect({ host: ip, port, servername: host, timeout: TIMEOUT_MS, rejectUnauthorized: true }, () => {
        const c = s.getPeerCertificate();
        s.destroy();
        resolve(c);
      });
      s.once("timeout", () => { s.destroy(); reject(new Error("handshake timed out")); });
      s.once("error", reject);
    });
    const days = Math.floor((new Date(cert.valid_to) - Date.now()) / 86_400_000);
    if (days < 7) { fail("TLS", `certificate for ${host} expires in ${days} day(s)`); return false; }
    ok(`TLS handshake ok, certificate valid for ${host} (${days} days left)`);
  } catch (e) {
    fail("TLS", `handshake with ${ip} for ${host} failed (${e.code || e.message}) — no certificate for this name, or a port forward that does not terminate TLS here`);
    return false;
  }
  return true;
}

/** One request, never following redirects, so a redirect is seen as one. */
function request(url) {
  return new Promise((resolve, reject) => {
    const mod = url.startsWith("https:") ? https : http;
    const req = mod.get(url, { timeout: TIMEOUT_MS }, (res) => {
      let body = "";
      res.setEncoding("utf8");
      res.on("data", (c) => { if (body.length < 4096) body += c; });
      res.on("end", () => resolve({ status: res.statusCode, location: res.headers.location, body }));
    });
    req.once("timeout", () => req.destroy(new Error("timed out")));
    req.once("error", reject);
  });
}

const base = new URL(target);
console.log(`edge check: ${base.origin}`);

if (await checkHost(base.hostname, { expect: expectIps, port: Number(base.port) || 443 })) {
  const appUrl = `${base.origin}/app`;
  try {
    const r = await request(appUrl);
    if (r.status >= 300 && r.status < 400 && r.location) {
      const to = new URL(r.location, appUrl);
      if (to.hostname !== base.hostname) {
        fail("HTTP", `${appUrl} redirects browsers to ${to.origin} (HTTP ${r.status}) — checking where that leads:`);
        await checkHost(to.hostname, { expect: expectIps });
      } else {
        fail("HTTP", `${appUrl} redirects to ${to.href} (HTTP ${r.status}) instead of serving the app`);
      }
    } else if (r.status !== 200) {
      fail("HTTP", `${appUrl} -> HTTP ${r.status}`);
    } else if (!/<div id="root"|<script/i.test(r.body)) {
      fail("HTTP", `${appUrl} -> 200 but not the app shell`);
    } else {
      ok(`${appUrl} -> 200, app shell`);
    }
  } catch (e) {
    fail("HTTP", `${appUrl} request failed (${e.code || e.message})`);
  }

  try {
    const r = await request(`http://${base.hostname}/app`);
    const to = r.location ? new URL(r.location, `http://${base.hostname}/app`) : null;
    if (r.status >= 300 && r.status < 400 && to && to.protocol === "https:" && to.hostname === base.hostname) {
      ok(`http://${base.hostname}/app -> HTTP ${r.status} to https`);
    } else {
      fail("HTTP→HTTPS", `http://${base.hostname}/app -> HTTP ${r.status}${to ? ` to ${to.href}` : ""}; expected a redirect to https on the same host`);
    }
  } catch (e) {
    fail("HTTP→HTTPS", `http://${base.hostname}/app request failed (${e.code || e.message})`);
  }
}

if (failed) {
  console.error("\nedge check FAILED — see the layer in [brackets] above.");
  process.exit(1);
}
console.log("\nedge check passed.");
