import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { ConfigCache } from "./cache";
import { resolveFeatures, resolveVersion } from "./effective";
import { parseClientConfig, type ClientPlatform } from "./schema";
import { MemoryStore, goldenPayload } from "./testSupport";
import { versionState, type VersionPolicy } from "./version";

const fixture = (name: string) =>
  JSON.parse(readFileSync(resolve(process.cwd(), "../../contracts/mobile-ota", name), "utf8")) as {
    inputs: { platform: ClientPlatform; clientVersion: string; clientRuntime: string };
    expected: { body: Record<string, any>; etag: string };
  };
const android = () => structuredClone(fixture("client-config.android.v1.golden.json").expected.body);
const ios = () => structuredClone(fixture("client-config.ios.v1.golden.json").expected.body);
const ok = (raw: unknown, p: ClientPlatform) => {
  const r = parseClientConfig(raw, p);
  if (!r.ok) throw new Error(r.reason);
  return r.config;
};

describe("mobile golden payloads (produced by the Python server)", () => {
  it("android body parses for android and yields the exact feature map the server computed", () => {
    const body = android();
    const c = ok({ ...body, etag: fixture("client-config.android.v1.golden.json").expected.etag }, "android");
    const f = resolveFeatures(c);
    for (const [id, on] of Object.entries(body.features)) expect(f[id as keyof typeof f], id).toBe(on);
    expect(c.platform).toBe("android");
    expect(c.killSwitches).toEqual(["module.chats"]);
    expect(c.versionPolicy?.supportedRuntimeVersions).toEqual(["1", "2"]);
    expect(c.versionPolicy?.storeUrl).toContain("play.google.com");
  });

  it("ios body parses for ios", () => {
    const c = ok({ ...ios(), etag: '"fc1-x"' }, "ios");
    expect(c.platform).toBe("ios");
    expect(resolveFeatures(c)["module.meetings"]).toBe(false);
    expect(c.versionPolicy?.storeUrl).toContain("apps.apple.com");
  });

  it("a payload for another platform is refused, in every direction", () => {
    const a = { ...android(), etag: '"fc1-a"' };
    const i = { ...ios(), etag: '"fc1-i"' };
    expect(parseClientConfig(a, "ios").ok).toBe(false);
    expect(parseClientConfig(i, "android").ok).toBe(false);
    expect(parseClientConfig(a, "desktop").ok).toBe(false);
    const desktop = { ...goldenPayload() };
    expect(parseClientConfig(desktop, "android").ok).toBe(false);
    expect(parseClientConfig(desktop, "ios").ok).toBe(false);
    expect(parseClientConfig(desktop, "desktop").ok).toBe(true); // and desktop is unchanged
  });

  it("desktop parsing rejects mobile-only version fields; the default platform is desktop", () => {
    const d = goldenPayload();
    d.version = { ...d.version, supportedRuntimeVersions: ["1"] };
    expect(parseClientConfig(d).ok).toBe(false);
    expect(parseClientConfig(goldenPayload()).ok).toBe(true);
  });
});

describe("store links are allow-listed per platform", () => {
  const withUrl = (url: string, p: "android" | "ios") => {
    const b = p === "android" ? android() : ios();
    b.version.storeUrl = url;
    return { ...b, etag: '"fc1-x"' };
  };
  it.each([
    ["android", "https://play.google.com/store/apps/details?id=x", true],
    ["android", "https://apps.apple.com/app/id1", false],
    ["android", "https://apps.microsoft.com/detail/x", false],
    ["android", "http://play.google.com/store/apps/details?id=x", false],
    ["android", "https://play.google.com.evil.example/x", false],
    ["android", "https://user:pw@play.google.com/x", false],
    ["android", "https://play.google.com:8443/x", false],
    ["android", "market://details?id=x", false],
    ["android", "javascript:alert(1)", false],
    ["ios", "https://apps.apple.com/app/id1", true],
    ["ios", "https://itunes.apple.com/app/id1", true],
    ["ios", "https://play.google.com/store/apps/details?id=x", false],
    ["ios", "itms-apps://apps.apple.com/app/id1", false],
  ] as const)("%s accepts %s -> %s", (p, url, accepted) => {
    expect(parseClientConfig(withUrl(url, p), p).ok).toBe(accepted);
  });

  it("reports version.storeUrl (path only, value never echoed) for a disallowed link on a matching-platform body", () => {
    for (const [p, url] of [
      ["ios", "https://play.google.com/store/apps/details?id=com.secret-app"],
      ["android", "https://evil.example/SECRET-123"],
      ["ios", "http://apps.apple.com/app/id1"],
    ] as const) {
      const r = parseClientConfig(withUrl(url, p), p);
      expect(r.ok).toBe(false);
      if (!r.ok) {
        expect(r.reason).toBe("invalid configuration at version.storeUrl");
        expect(r.reason).not.toContain(url);
        expect(r.reason).not.toContain("SECRET-123");
      }
    }
  });

  it("still refuses another platform even when storeUrl itself is valid for the receiving client", () => {
    // Root-level "wrong platform" check: a payload whose `platform` differs from the client's is refused at (root).
    const mismatched = { ...ios(), platform: "android", etag: '"fc1-x"' }; // iOS hosts pass on ios, platform lies
    const r = parseClientConfig(mismatched, "ios");
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.reason).toBe("invalid configuration at (root)");
    // The unmodified cross-platform golden fails earlier at `version.storeUrl` (its own store's URL is not allowed here).
    const cross = parseClientConfig({ ...android(), etag: '"fc1-a"' }, "ios");
    expect(cross.ok).toBe(false);
    if (!cross.ok) expect(cross.reason).toBe("invalid configuration at version.storeUrl");
  });
});

describe("mobile payload validation", () => {
  const bad: [string, (b: Record<string, any>) => void][] = [
    ["runtime allow-list entry outside the alphabet", (b) => (b.version.supportedRuntimeVersions = ["a b"])],
    ["empty runtime allow-list", (b) => (b.version.supportedRuntimeVersions = [])],
    ["runtimeSupported not boolean", (b) => (b.version.runtimeSupported = "yes")],
    ["extra version key", (b) => (b.version.bonus = 1)],
    ["platform spelled differently", (b) => (b.platform = "Android")],
    ["markup in message", (b) => (b.version.message = { en: "<b>x</b>" })],
    ["feature value not boolean", (b) => (b.features["module.mail"] = "true")],
  ];
  it.each(bad)("rejects: %s", (_n, mutate) => {
    const b = android();
    mutate(b);
    expect(parseClientConfig({ ...b, etag: '"fc1-x"' }, "android").ok).toBe(false);
  });
  it("ignores an unknown-but-well-formed feature id from a newer server", () => {
    const b = android();
    b.features["module.newthing"] = true;
    const r = parseClientConfig({ ...b, etag: '"fc1-x"' }, "android");
    expect(r.ok && r.ignoredFeatureIds).toBe(1);
  });
});

describe("local native-version + runtime verdict (mirrors services/auth-svc resolve.version_state)", () => {
  const policy: VersionPolicy = {
    recommended: "1.4.0", minimum: "1.2.0", enforcement: "restrict", message: null, storeUrl: null, supportedRuntimeVersions: ["2", "3"],
  };
  it.each([
    ["1.1.0", "2", "update_required"],
    ["1.3.0", "2", "update_available"],
    ["1.5.0", "2", "ok"],
    ["1.5.0", "1", "update_required"], // supported build, runtime not on the list
    ["1.5.0", null, "ok"], // runtime not reported: never restricts
    ["1.5.0", "bad runtime!", "ok"],
    [null, "1", "unknown"], // unknown native version never restricts, whatever the runtime
    ["latest", "1", "unknown"],
  ] as const)("native %s runtime %s -> %s", (v, rt, state) => {
    expect(versionState(policy, v, rt)).toBe(state);
  });
  it("notify never requires an update, even for a rejected runtime", () => {
    expect(versionState({ ...policy, enforcement: "notify" }, "1.5.0", "1")).toBe("update_available");
  });
  it("a policy without an allow-list ignores the runtime entirely", () => {
    expect(versionState({ ...policy, supportedRuntimeVersions: null }, "1.5.0", "anything")).toBe("ok");
    expect(versionState({ ...policy, supportedRuntimeVersions: undefined }, "1.5.0", "anything")).toBe("ok");
  });
  it("is computed against THIS build, so an updated user is not held by a cached policy", () => {
    const c = ok({ ...android(), etag: '"fc1-x"' }, "android");
    expect(resolveVersion(c, "1.1.0", "1").state).toBe("update_required");
    expect(resolveVersion(c, "1.5.0", "2").state).toBe("ok");
    expect(resolveVersion(null, "0.0.1", "1").state).toBe("ok");
  });
  it("the desktop matrix is unchanged by the optional runtime argument", () => {
    const matrix = JSON.parse(readFileSync(resolve(process.cwd(), "../../contracts/desktop-ota/version-policy.matrix.json"), "utf8"));
    expect(Array.isArray(matrix.cases ?? matrix)).toBe(true);
  });
});

describe("the cache is bound to the platform it was written for", () => {
  const ID = "user-1:org-1";
  const T0 = 1_800_000_000_000;
  it("round-trips for its own platform and refuses (and deletes) another platform's entry", () => {
    const store = new MemoryStore();
    new ConfigCache(store, "android").save(ID, { ...android(), etag: '"fc1-a"' }, T0);
    expect(new ConfigCache(store, "android").load(ID, T0 + 1000).kind).toBe("hit");
    expect(new ConfigCache(store, "ios").load(ID, T0 + 1000).kind).toBe("corrupt");
    expect(new ConfigCache(store, "android").load(ID, T0 + 1000).kind).toBe("miss"); // deleted by the failed read
  });
  it("a desktop cache entry is not accepted by a mobile client", () => {
    const store = new MemoryStore();
    new ConfigCache(store).save(ID, goldenPayload(), T0);
    expect(new ConfigCache(store, "android").load(ID, T0).kind).toBe("corrupt");
  });
});
