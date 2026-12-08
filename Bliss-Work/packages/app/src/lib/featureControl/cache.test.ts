import { describe, expect, it } from "vitest";
import { CACHE_KEY, ConfigCache } from "./cache";
import { MemoryStore, plainPayload } from "./testSupport";

const ID = "user-1:org-1";
const T0 = 1_800_000_000_000;

describe("ConfigCache", () => {
  it("round-trips a valid configuration", () => {
    const store = new MemoryStore();
    const c = new ConfigCache(store);
    const raw = plainPayload();
    c.save(ID, raw, T0);
    const r = c.load(ID, T0 + 1000);
    expect(r.kind).toBe("hit");
    if (r.kind === "hit") expect(r.config.configVersion).toBe(raw.configVersion);
  });

  it("misses when nothing is stored, or storage is unavailable", () => {
    expect(new ConfigCache(new MemoryStore()).load(ID, T0).kind).toBe("miss");
    expect(new ConfigCache(null).load(ID, T0).kind).toBe("miss");
    new ConfigCache(null).save(ID, plainPayload(), T0); // must not throw
    new ConfigCache(null).clear();
  });

  it("survives a storage that throws on every call", () => {
    const boom: any = { getItem: () => { throw new Error("denied"); }, setItem: () => { throw new Error("quota"); }, removeItem: () => { throw new Error("denied"); } };
    const c = new ConfigCache(boom);
    expect(c.load(ID, T0).kind).toBe("miss");
    expect(() => c.save(ID, plainPayload(), T0)).not.toThrow();
    expect(() => c.clear()).not.toThrow();
  });

  it("expires at the server-supplied maxStaleSeconds and deletes the entry", () => {
    const store = new MemoryStore();
    const c = new ConfigCache(store);
    const raw = plainPayload({ maxStaleSeconds: 3600 });
    c.save(ID, raw, T0);
    expect(c.load(ID, T0 + 3600_000).kind).toBe("hit"); // exactly at the limit is still usable
    expect(c.load(ID, T0 + 3600_001).kind).toBe("expired");
    expect(store.getItem(CACHE_KEY)).toBeNull();
    expect(c.load(ID, T0 + 1).kind).toBe("miss");
  });

  it("never returns another identity's entry, and removes it", () => {
    const store = new MemoryStore();
    const c = new ConfigCache(store);
    c.save("user-1:org-A", plainPayload(), T0);
    expect(c.load("user-1:org-B", T0).kind).toBe("miss");
    expect(store.getItem(CACHE_KEY)).toBeNull();
    c.save("user-1:org-A", plainPayload(), T0);
    expect(c.load("user-2:org-A", T0).kind).toBe("miss");
  });

  const corrupt: [string, string][] = [
    ["not json", "{{{"],
    ["json null", "null"],
    ["array", "[]"],
    ["wrong cache version", JSON.stringify({ v: 99, identity: ID, fetchedAt: T0, raw: plainPayload() })],
    ["missing identity", JSON.stringify({ v: 1, fetchedAt: T0, raw: plainPayload() })],
    ["fetchedAt not a number", JSON.stringify({ v: 1, identity: ID, fetchedAt: "now", raw: plainPayload() })],
    ["fetchedAt in the future", JSON.stringify({ v: 1, identity: ID, fetchedAt: T0 + 3_600_000, raw: plainPayload() })],
    ["raw fails the strict schema", JSON.stringify({ v: 1, identity: ID, fetchedAt: T0, raw: { ...plainPayload(), extra: 1 } })],
    ["raw with a non-boolean flag", JSON.stringify({ v: 1, identity: ID, fetchedAt: T0, raw: { ...plainPayload(), features: { "module.mail": "yes" } } })],
    ["unsupported schemaVersion", JSON.stringify({ v: 1, identity: ID, fetchedAt: T0, raw: { ...plainPayload(), schemaVersion: 2 } })],
    ["oversized", "x".repeat(200_000)],
  ];
  it.each(corrupt)("treats a corrupt entry (%s) as corrupt and deletes it so it is not re-read forever", (_n, text) => {
    const store = new MemoryStore();
    store.setItem(CACHE_KEY, text);
    const c = new ConfigCache(store);
    expect(c.load(ID, T0).kind).toBe("corrupt");
    expect(store.getItem(CACHE_KEY)).toBeNull();
    expect(c.load(ID, T0).kind).toBe("miss");
  });

  it("holds no tokens or secrets: only the validated configuration envelope", () => {
    const store = new MemoryStore();
    new ConfigCache(store).save(ID, plainPayload(), T0);
    const text = store.getItem(CACHE_KEY)!;
    expect(Object.keys(JSON.parse(text)).sort()).toEqual(["fetchedAt", "identity", "raw", "v"]);
    expect(text).not.toMatch(/token|password|secret|authorization/i);
  });
});
