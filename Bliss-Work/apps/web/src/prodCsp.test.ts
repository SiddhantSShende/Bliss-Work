// NOT RUN — NON-PRODUCTION HOST REQUIRED (written source-only; never executed).
import { describe, expect, it } from "vitest";
import { envTargetsLoopback, isLoopbackSource, loopbackSourcesInHtml, stripLoopbackFromHtml, stripLoopbackFromPolicy } from "./prodCsp";

const DEV_POLICY =
  "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; " +
  "img-src 'self' data: blob:; connect-src 'self' https: wss: http://localhost:* ws://localhost:*; " +
  "frame-src 'self' blob:; object-src 'none'; base-uri 'self'; form-action 'self'";

const metaHtml = (policy: string, order: "http-first" | "content-first" = "http-first") =>
  order === "http-first"
    ? `<head><meta\n  http-equiv="Content-Security-Policy"\n  content="${policy}"\n/><title>x</title></head>`
    : `<head><meta content="${policy}" http-equiv="Content-Security-Policy"><title>x</title></head>`;

describe("isLoopbackSource", () => {
  it.each(["http://localhost:*", "ws://localhost:*", "http://127.0.0.1:8001", "ws://[::1]:*", "http://localhost"])("%s is loopback", (s) => {
    expect(isLoopbackSource(s)).toBe(true);
  });
  it.each(["'self'", "https:", "wss:", "https://cdn.example.com", "https://localhost.evil.example", "https://app.blissworknetwork.com", "data:", "blob:"])(
    "%s is not loopback",
    (s) => {
      expect(isLoopbackSource(s)).toBe(false);
    },
  );
});

describe("stripLoopbackFromPolicy", () => {
  it("removes only the loopback sources and keeps every production source", () => {
    const out = stripLoopbackFromPolicy(DEV_POLICY);
    expect(out).toContain("connect-src 'self' https: wss:;");
    expect(out).not.toMatch(/localhost|127\.0\.0\.1/);
    expect(out).toContain("script-src 'self';");
    expect(out).toContain("frame-src 'self' blob:;");
    expect(out).toContain("style-src 'self' 'unsafe-inline'");
  });

  it("never widens: result is the same directives minus loopback tokens", () => {
    const before = DEV_POLICY.split(";").map((d) => d.trim().split(/\s+/));
    const after = stripLoopbackFromPolicy(DEV_POLICY).split(";").map((d) => d.trim().split(/\s+/));
    expect(after.map((d) => d[0])).toEqual(before.map((d) => d[0]));
    for (let i = 0; i < before.length; i++) for (const t of after[i]!) expect(before[i]).toContain(t);
  });

  it("is idempotent and leaves a clean policy semantically unchanged", () => {
    const once = stripLoopbackFromPolicy(DEV_POLICY);
    expect(stripLoopbackFromPolicy(once)).toBe(once);
  });

  it("does not turn a directive into a wildcard when it only had loopback sources", () => {
    expect(stripLoopbackFromPolicy("default-src 'self'; connect-src http://localhost:*")).toBe("default-src 'self'; connect-src");
  });
});

describe("stripLoopbackFromHtml / loopbackSourcesInHtml", () => {
  it.each(["http-first", "content-first"] as const)("cleans the CSP <meta> (%s attribute order) and leaves the rest of the document alone", (order) => {
    const html = metaHtml(DEV_POLICY, order);
    expect(loopbackSourcesInHtml(html)).toEqual(["http://localhost:*", "ws://localhost:*"]);
    const out = stripLoopbackFromHtml(html);
    expect(loopbackSourcesInHtml(out)).toEqual([]);
    expect(out).toContain("<title>x</title>");
  });

  it("ignores meta tags that are not a CSP", () => {
    const html = '<meta name="note" content="connect-src http://localhost:*">';
    expect(stripLoopbackFromHtml(html)).toBe(html);
    expect(loopbackSourcesInHtml(html)).toEqual([]);
  });

  it("handles every CSP meta when there is more than one", () => {
    const html = metaHtml(DEV_POLICY) + metaHtml(DEV_POLICY, "content-first");
    expect(loopbackSourcesInHtml(stripLoopbackFromHtml(html))).toEqual([]);
  });
});

describe("envTargetsLoopback", () => {
  it("is false for the production, origin-relative configuration", () => {
    expect(
      envTargetsLoopback({ VITE_AUTH_BASE: "/api/auth", VITE_TASK_BASE: "/api/tasks", VITE_WS_URL: "/ws", VITE_GRAPH_BASE: "" }),
    ).toBe(false);
  });
  it("is false for split-host production URLs", () => {
    expect(envTargetsLoopback({ VITE_AUTH_BASE: "https://communication.rnrtechs.com/api/auth", VITE_WS_URL: "wss://app.blissworknetwork.com/ws" })).toBe(false);
  });
  it.each([
    { VITE_AUTH_BASE: "http://localhost:8001" },
    { VITE_WS_URL: "ws://127.0.0.1:8090/ws" },
    { VITE_BILLING_BASE: "http://[::1]:8010" },
  ])("is true when a service is baked to loopback: %o", (env) => {
    expect(envTargetsLoopback(env)).toBe(true);
  });
  it("ignores non-service variables", () => {
    expect(envTargetsLoopback({ VITE_SOME_FLAG: "http://localhost:1", NODE_ENV: "production" })).toBe(false);
  });
});
