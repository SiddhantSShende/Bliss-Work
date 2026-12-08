import { describe, expect, it } from "vitest";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { parseClientConfig } from "./schema";
import { parseVersion, versionState } from "./version";

const read = (n: string) => JSON.parse(readFileSync(resolve(process.cwd(), "../../contracts/desktop-ota", n), "utf8"));
const golden = read("client-config.v1.golden.json").expected as Record<string, unknown>;
const clone = () => structuredClone(golden) as Record<string, any>;

describe("parseClientConfig", () => {
  it("accepts what the server actually serves (golden payload produced by the Python implementation)", () => {
    const r = parseClientConfig(golden);
    expect(r.ok).toBe(true);
    if (!r.ok) return;
    expect(r.ignoredFeatureIds).toBe(0);
    expect(r.config.features["module.mail"]).toBe(false);
    expect(r.config.features["feature.tasks.export"]).toBe(false);
    expect(r.config.killSwitches).toEqual(["module.chats"]);
    expect(r.config.configVersion).toBe(9);
    expect(r.config.dashboard.order[0]).toBe("statusFlow");
    expect(r.config.dashboard.hidden).toEqual(["activityPulse"]);
    expect(r.config.notice?.text.fr).toBe("Maintenance ce soir");
    expect(r.config.versionPolicy).toMatchObject({ minimum: "0.3.0", recommended: "0.4.0", enforcement: "restrict" });
    expect(r.config.etag).toBe(golden.etag);
  });

  it("is the SAME verdict as the server for the version in the golden request", () => {
    const r = parseClientConfig(golden);
    if (!r.ok) throw new Error("golden must parse");
    expect(versionState(r.config.versionPolicy, "0.3.27")).toBe((golden.version as { state: string }).state);
  });

  const reject: [string, (c: Record<string, any>) => void][] = [
    ["unknown schemaVersion", (c) => (c.schemaVersion = 2)],
    ["string schemaVersion", (c) => (c.schemaVersion = "1")],
    ["missing schemaVersion", (c) => delete c.schemaVersion],
    ["unexpected top-level property", (c) => (c.script = "alert(1)")],
    ["unexpected ui property (css)", (c) => (c.ui.css = "body{display:none}")],
    ["unexpected property inside sources", (c) => (c.sources.extra = 1)],
    ["non-boolean feature value", (c) => (c.features["module.mail"] = "false")],
    ["numeric feature value", (c) => (c.features["module.mail"] = 0)],
    ["malformed feature id (uppercase)", (c) => (c.features["Module.Mail"] = true)],
    ["malformed feature id (path traversal)", (c) => (c.features["../../x"] = true)],
    ["malformed feature id (prototype key)", (c) => (c.features["__proto__.x"] = true)],
    ["malformed kill switch id", (c) => (c.killSwitches = ["not an id"])],
    ["ttl below floor", (c) => (c.ttlSeconds = 5)],
    ["ttl above ceiling", (c) => (c.ttlSeconds = 10 ** 9)],
    ["non-integer ttl", (c) => (c.ttlSeconds = 900.5)],
    ["maxStale below ttl", (c) => ((c.ttlSeconds = 86400), (c.maxStaleSeconds = 3600))],
    ["negative configVersion", (c) => (c.configVersion = -1)],
    ["missing etag", (c) => delete c.etag],
    ["notice with markup", (c) => (c.ui.notice.text.en = "<img src=x onerror=alert(1)>")],
    ["notice without english", (c) => (c.ui.notice.text = { fr: "seulement" })],
    ["notice with control characters", (c) => (c.ui.notice.text.en = "a\u0000b")],
    ["notice too long", (c) => (c.ui.notice.text.en = "x".repeat(281))],
    ["bad notice severity", (c) => (c.ui.notice.severity = "critical")],
    ["http store link", (c) => (c.version.storeUrl = "http://apps.microsoft.com/detail/x")],
    ["foreign store host", (c) => (c.version.storeUrl = "https://evil.example/apps.microsoft.com")],
    ["store link with credentials", (c) => (c.version.storeUrl = "https://apps.microsoft.com@evil.example/")],
    ["javascript: store link", (c) => (c.version.storeUrl = "javascript:alert(1)")],
    ["unparseable minimum version", (c) => (c.version.minimum = "latest")],
    ["unknown enforcement", (c) => (c.version.enforcement = "kill")],
    ["not an object", () => undefined],
  ];
  it.each(reject)("rejects: %s", (_name, mutate) => {
    const c = clone();
    mutate(c);
    const r = _name === "not an object" ? parseClientConfig("oops") : parseClientConfig(c);
    expect(r.ok).toBe(false);
  });

  it("never echoes the rejected value in its reason", () => {
    const c = clone();
    c.features["module.mail"] = "SECRET-123";
    const r = parseClientConfig(c);
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.reason).not.toContain("SECRET-123");
  });

  it("ignores (and counts) a well-formed feature id from a newer server instead of rejecting the payload", () => {
    const c = clone();
    c.features["module.future_thing"] = false;
    c.killSwitches = [...c.killSwitches, "module.other_future"];
    const r = parseClientConfig(c);
    expect(r.ok).toBe(true);
    if (r.ok) {
      expect(r.ignoredFeatureIds).toBe(1);
      expect("module.future_thing" in r.config.features).toBe(false);
      expect(r.config.killSwitches).toEqual(["module.chats"]);
    }
  });

  it("ignores unknown widget ids but keeps the order complete", () => {
    const c = clone();
    c.ui.dashboardWidgets.order = ["bogusWidget", "statusFlow"];
    const r = parseClientConfig(c);
    expect(r.ok).toBe(true);
    if (r.ok) {
      expect(r.config.dashboard.order[0]).toBe("statusFlow");
      expect(r.config.dashboard.order).toHaveLength(7);
    }
  });

  it("accepts a payload with no policy, no notice and null version (web/mobile shape)", () => {
    const c = clone();
    c.version = null;
    c.ui.notice = null;
    const r = parseClientConfig(c);
    expect(r.ok && r.config.versionPolicy === null && r.config.notice === null).toBe(true);
  });
});

describe("version verdicts — the matrix the server tests use too", () => {
  const m = read("version-policy.matrix.json");
  const toPolicy = (p: Record<string, unknown>) => ({
    recommended: (p.recommendedVersion as string) ?? null,
    minimum: (p.minimumSupportedVersion as string) ?? null,
    enforcement: p.enforcement as "notify" | "restrict",
    message: null,
    storeUrl: null,
  });
  it.each(m.cases as { client: string | null; state: string }[])("restrict policy, client %j -> %s", (c) => {
    expect(versionState(toPolicy(m.policy), c.client)).toBe(c.state);
  });
  it.each(m.notifyCases as { client: string | null; state: string }[])("notify policy, client %j -> %s", (c) => {
    expect(versionState(toPolicy(m.notifyPolicy), c.client)).toBe(c.state);
  });
  it.each(m.emptyPolicyCases as { client: string | null; state: string }[])("no policy, client %j -> %s", (c) => {
    expect(versionState(null, c.client)).toBe(c.state);
  });
  it("parses Store-style four-part versions and orders numerically", () => {
    expect(parseVersion("0.3.27.0")).toEqual([0, 3, 27, 0]);
    expect(parseVersion("0.10.0")![1]).toBeGreaterThan(parseVersion("0.9.0")![1]);
  });
});
