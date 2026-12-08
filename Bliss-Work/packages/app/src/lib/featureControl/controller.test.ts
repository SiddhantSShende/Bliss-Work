import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ConfigCache } from "./cache";
import { BACKOFF_BASE_MS, BACKOFF_MAX_MS, FeatureControlController, MIN_ATTEMPT_GAP_MS, type FetchOutcome } from "./controller";
import { resolveFeatures } from "./effective";
import { MemoryStore, plainPayload } from "./testSupport";

const T0 = 1_800_000_000_000;
const A = "user-1:org-A";
const B = "user-1:org-B";

type Fetcher = (req: { etag: string | null }) => Promise<FetchOutcome>;

function setup(fetchConfig: Fetcher, store = new MemoryStore()) {
  const log = vi.fn();
  const c = new FeatureControlController({ fetchConfig, cache: new ConfigCache(store), random: () => 0.5, log });
  return { c, store, log, cache: new ConfigCache(store) };
}
const ok = (body: Record<string, any>): FetchOutcome => ({ status: "ok", body });
const apiError = (status: number, extra: Record<string, unknown> = {}) => Object.assign(new Error(`http ${status}`), { status, ...extra });
const flush = async () => { await vi.advanceTimersByTimeAsync(0); };

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(T0);
});
afterEach(() => vi.useRealTimers());

describe("startup", () => {
  it("applies the network configuration and caches it", async () => {
    const f = vi.fn<Fetcher>().mockResolvedValue(ok(plainPayload({ configVersion: 3 })));
    const { c, cache } = setup(f);
    c.setIdentity(A);
    expect(c.getState().loading).toBe(true); // nothing usable yet, but the UI is not blocked: defaults are in force
    expect(resolveFeatures(c.getState().config)["module.mail"]).toBe(true);
    await flush();
    expect(c.getState()).toMatchObject({ source: "network", loading: false, lastError: null, failures: 0 });
    expect(c.getState().config?.configVersion).toBe(3);
    expect(cache.load(A, Date.now()).kind).toBe("hit");
    c.dispose();
  });

  it("uses a valid cache IMMEDIATELY (before the network answers) and then replaces it", async () => {
    const store = new MemoryStore();
    new ConfigCache(store).save(A, plainPayload({ configVersion: 1, features: { ...plainPayload().features, "module.mail": false } }), T0 - 60_000);
    let release!: (o: FetchOutcome) => void;
    const f = vi.fn<Fetcher>().mockReturnValue(new Promise((r) => (release = r)));
    const { c } = setup(f, store);
    c.setIdentity(A);
    expect(c.getState()).toMatchObject({ source: "cache", loading: false });
    expect(resolveFeatures(c.getState().config)["module.mail"]).toBe(false); // the cached kill is in force while offline-ish
    release(ok(plainPayload({ configVersion: 2 })));
    await flush();
    expect(c.getState()).toMatchObject({ source: "network" });
    expect(resolveFeatures(c.getState().config)["module.mail"]).toBe(true);
    c.dispose();
  });

  it("sends the cached etag as the validator, and a 304 keeps the config and RENEWS the cache timestamp", async () => {
    const store = new MemoryStore();
    const cache = new ConfigCache(store);
    const raw = plainPayload({ etag: '"fc1-abc"' });
    cache.save(A, raw, T0 - 3 * 3600_000);
    const f = vi.fn<Fetcher>().mockResolvedValue({ status: "not_modified" });
    const { c } = setup(f, store);
    c.setIdentity(A);
    await flush();
    expect(f).toHaveBeenCalledWith({ etag: '"fc1-abc"' });
    expect(c.getState()).toMatchObject({ source: "network", lastError: null });
    expect(c.getState().lastCheckedAt).toBe(T0);
    const r = cache.load(A, T0);
    expect(r.kind === "hit" && r.fetchedAt).toBe(T0);
    c.dispose();
  });

  it("starts from defaults when the cache is corrupt and says so", async () => {
    const store = new MemoryStore();
    store.setItem("tb.featureControl.v1", "garbage");
    const f = vi.fn<Fetcher>().mockRejectedValue(apiError(503));
    const { c, log } = setup(f, store);
    c.setIdentity(A);
    expect(log).toHaveBeenCalledWith("cache_corrupt", expect.any(Object));
    await flush();
    expect(c.getState().config).toBeNull();
    // pre-OTA behaviour, except External Mail, which is deferred to V2 and so OFF with no configuration
    const resolved = resolveFeatures(c.getState().config);
    expect(Object.entries(resolved).filter(([id]) => id !== "feature.mail.external").every(([, on]) => on)).toBe(true);
    expect(resolved["feature.mail.external"]).toBe(false);
    c.dispose();
  });
});

describe("failure handling — the last valid configuration is kept", () => {
  const killed = () => plainPayload({ configVersion: 5, features: { ...plainPayload().features, "module.mail": false } });

  const failures: [string, () => unknown][] = [
    ["network error", () => new TypeError("Failed to fetch")],
    ["timeout", () => apiError(408, { clientTimeout: true })],
    ["server error", () => apiError(503)],
    ["authentication failure", () => apiError(401)],
    ["forbidden (suspended org)", () => apiError(403)],
    ["rate limited", () => apiError(429, { retryAfterMs: 120_000 })],
    ["unsupported schema", () => apiError(400, { domainCode: "unsupported_schema" })],
  ];
  it.each(failures)("%s: keeps the cached kill switch in force and backs off", async (_n, err) => {
    const store = new MemoryStore();
    new ConfigCache(store).save(A, killed(), T0 - 1000);
    const f = vi.fn<Fetcher>().mockRejectedValue(err());
    const { c } = setup(f, store);
    c.setIdentity(A);
    await flush();
    expect(c.getState().failures).toBe(1);
    expect(c.getState().lastError).not.toBeNull();
    expect(c.getState().config?.configVersion).toBe(5);
    expect(resolveFeatures(c.getState().config)["module.mail"]).toBe(false);
    c.dispose();
  });

  it("an invalid response is rejected and the previous valid config stays", async () => {
    const store = new MemoryStore();
    new ConfigCache(store).save(A, killed(), T0 - 1000);
    const f = vi.fn<Fetcher>().mockResolvedValue(ok({ ...plainPayload(), features: { "module.mail": "true" } }));
    const { c, log } = setup(f, store);
    c.setIdentity(A);
    await flush();
    expect(c.getState()).toMatchObject({ lastError: "invalid_response", failures: 1 });
    expect(resolveFeatures(c.getState().config)["module.mail"]).toBe(false);
    expect(log).toHaveBeenCalledWith("response_invalid", expect.objectContaining({ reason: expect.any(String) }));
    // and the bad payload was never written to the cache
    expect(JSON.stringify([...store.data.values()])).not.toContain('"true"');
    c.dispose();
  });

  it("an unsupported schemaVersion from the server is rejected safely", async () => {
    const f = vi.fn<Fetcher>().mockResolvedValue(ok({ ...plainPayload(), schemaVersion: 7 }));
    const { c } = setup(f);
    c.setIdentity(A);
    await flush();
    expect(c.getState()).toMatchObject({ config: null, lastError: "invalid_response" });
    c.dispose();
  });

  it("an unexpected 304 with nothing held is treated as a failure, not applied", async () => {
    const f = vi.fn<Fetcher>().mockResolvedValue({ status: "not_modified" });
    const { c } = setup(f);
    c.setIdentity(A);
    await flush();
    expect(c.getState()).toMatchObject({ config: null, lastError: "unexpected_not_modified" });
    c.dispose();
  });

  it("backs off exponentially to a ceiling, honours Retry-After, and recovers cleanly", async () => {
    const f = vi.fn<Fetcher>().mockRejectedValue(apiError(503));
    const { c } = setup(f);
    c.setIdentity(A);
    await flush();
    expect(f).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(BACKOFF_BASE_MS - 1000);
    expect(f).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(2000);
    expect(f).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(2 * BACKOFF_BASE_MS + 1000);
    expect(f).toHaveBeenCalledTimes(3);
    for (let i = 0; i < 10; i++) await vi.advanceTimersByTimeAsync(BACKOFF_MAX_MS + 1000);
    const calls = f.mock.calls.length;
    await vi.advanceTimersByTimeAsync(BACKOFF_MAX_MS * 1.2);
    expect(f.mock.calls.length - calls).toBeLessThanOrEqual(2); // capped: never faster than ~15 min once saturated
    f.mockResolvedValue(ok(plainPayload({ configVersion: 9 })));
    await vi.advanceTimersByTimeAsync(BACKOFF_MAX_MS * 1.2);
    expect(c.getState()).toMatchObject({ source: "network", failures: 0, lastError: null });
    c.dispose();
  });

  it("honours a long Retry-After", async () => {
    const f = vi.fn<Fetcher>().mockRejectedValue(apiError(429, { retryAfterMs: 10 * 60_000 }));
    const { c } = setup(f);
    c.setIdentity(A);
    await flush();
    await vi.advanceTimersByTimeAsync(9 * 60_000);
    expect(f).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(2 * 60_000);
    expect(f).toHaveBeenCalledTimes(2);
    c.dispose();
  });
});

describe("expiry", () => {
  it("drops an expired CACHE at startup: defaults apply and the entry is deleted", async () => {
    const store = new MemoryStore();
    new ConfigCache(store).save(A, plainPayload({ maxStaleSeconds: 3600, features: { ...plainPayload().features, "module.mail": false } }), T0 - 2 * 3600_000);
    const f = vi.fn<Fetcher>().mockRejectedValue(new TypeError("offline"));
    const { c, log } = setup(f, store);
    c.setIdentity(A);
    expect(log).toHaveBeenCalledWith("cache_expired");
    await flush();
    expect(c.getState().config).toBeNull();
    expect(resolveFeatures(c.getState().config)["module.mail"]).toBe(true);
    expect(store.data.size).toBe(0);
    c.dispose();
  });

  it("drops a configuration that has gone unconfirmed past maxStaleSeconds WHILE RUNNING", async () => {
    const f = vi.fn<Fetcher>().mockResolvedValueOnce(ok(plainPayload({ maxStaleSeconds: 3600, ttlSeconds: 300, features: { ...plainPayload().features, "module.mail": false } })));
    f.mockRejectedValue(new TypeError("offline"));
    const { c, store, log } = setup(f);
    c.setIdentity(A);
    await flush();
    expect(resolveFeatures(c.getState().config)["module.mail"]).toBe(false);
    await vi.advanceTimersByTimeAsync(3500_000);
    expect(c.getState().config).not.toBeNull(); // still inside the window
    await vi.advanceTimersByTimeAsync(300_000);
    expect(c.getState().config).toBeNull();
    expect(c.getState().lastError).toBe("expired");
    expect(log).toHaveBeenCalledWith("config_expired");
    expect(resolveFeatures(c.getState().config)["module.mail"]).toBe(true);
    expect(store.data.size).toBe(0);
    c.dispose();
  });

  it("a successful refresh pushes the expiry out (each confirmation renews the window)", async () => {
    const f = vi.fn<Fetcher>().mockResolvedValue(ok(plainPayload({ maxStaleSeconds: 3600, ttlSeconds: 600 })));
    const { c } = setup(f);
    c.setIdentity(A);
    await flush();
    await vi.advanceTimersByTimeAsync(5 * 3600_000);
    expect(c.getState().config).not.toBeNull();
    expect(f.mock.calls.length).toBeGreaterThan(20);
    c.dispose();
  });

  it("expires the notice on time without a refresh", async () => {
    const soon = new Date(T0 + 10 * 60_000).toISOString().replace(/\.\d+Z$/, "Z");
    const payload = plainPayload({ ttlSeconds: 86_400, maxStaleSeconds: 2_592_000 });
    payload.ui.notice = { id: "n", severity: "info", text: { en: "hi" }, expiresAt: soon };
    const f = vi.fn<Fetcher>().mockResolvedValue(ok(payload));
    const { c } = setup(f);
    c.setIdentity(A);
    await flush();
    const tick = c.getState().tick;
    await vi.advanceTimersByTimeAsync(11 * 60_000);
    expect(c.getState().tick).toBeGreaterThan(tick); // subscribers were told time alone changed the answer
    c.dispose();
  });
});

describe("refresh scheduling", () => {
  it("refreshes every ttl (+/-10%), single-flight, with no overlapping requests", async () => {
    let inflight = 0, maxInflight = 0;
    const f = vi.fn<Fetcher>().mockImplementation(async () => {
      inflight++; maxInflight = Math.max(maxInflight, inflight);
      await new Promise((r) => setTimeout(r, 2_000));
      inflight--;
      return ok(plainPayload({ ttlSeconds: 600 }));
    });
    const { c } = setup(f);
    c.setIdentity(A);
    c.refresh(); c.refresh(); c.refresh(); // piled up while the first is in flight
    await vi.advanceTimersByTimeAsync(2_100);
    expect(f).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(3 * 600_000);
    expect(f.mock.calls.length).toBeGreaterThanOrEqual(3);
    expect(f.mock.calls.length).toBeLessThanOrEqual(5);
    expect(maxInflight).toBe(1);
    c.dispose();
  });

  it("resume after sleep refreshes when the config is older than ttl, rate-limited otherwise", async () => {
    const f = vi.fn<Fetcher>().mockResolvedValue(ok(plainPayload({ ttlSeconds: 900 })));
    const { c } = setup(f);
    c.setIdentity(A);
    await flush();
    expect(f).toHaveBeenCalledTimes(1);
    c.notifyResume(); c.notifyResume(); // focus + visibility + online all fire at once
    await flush();
    expect(f).toHaveBeenCalledTimes(1); // fresh: nothing to do
    vi.setSystemTime(T0 + 2 * 3600_000); // the machine slept; timers did not fire
    c.notifyResume(); c.notifyResume(); c.notifyResume();
    await flush();
    expect(f).toHaveBeenCalledTimes(2);
    c.dispose();
  });

  it("resume after a failure retries but never faster than the minimum gap", async () => {
    const f = vi.fn<Fetcher>().mockRejectedValue(apiError(503));
    const { c } = setup(f);
    c.setIdentity(A);
    await flush();
    c.notifyResume();
    await flush();
    expect(f).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(MIN_ATTEMPT_GAP_MS + 100);
    c.notifyResume();
    await flush();
    expect(f.mock.calls.length).toBeGreaterThanOrEqual(2);
    c.dispose();
  });
});

describe("identity", () => {
  it("organisation switch: A's config is dropped at once, B's cache (if any) is loaded, a stale A answer is discarded", async () => {
    let releaseA!: (o: FetchOutcome) => void;
    const f = vi.fn<Fetcher>()
      .mockReturnValueOnce(new Promise((r) => (releaseA = r)))
      .mockResolvedValue(ok(plainPayload({ configVersion: 22 })));
    const { c, cache } = setup(f);
    c.setIdentity(A);
    c.setIdentity(B); // switched while A's request is still in flight
    expect(c.getState().identity).toBe(B);
    expect(c.getState().config).toBeNull();
    releaseA(ok(plainPayload({ configVersion: 11, features: { ...plainPayload().features, "module.chats": false } })));
    await flush();
    expect(c.getState().config?.configVersion).toBe(22); // B's answer, not A's late one
    // Load B first: loading under a different identity deletes the entry by design.
    expect(cache.load(B, Date.now()).kind).toBe("hit");
    expect(cache.load(A, Date.now()).kind).toBe("miss");
    c.dispose();
  });

  it("A's cached kill switch is never shown to B", () => {
    const store = new MemoryStore();
    new ConfigCache(store).save(A, plainPayload({ features: { ...plainPayload().features, "module.mail": false } }), T0 - 1000);
    const f = vi.fn<Fetcher>().mockReturnValue(new Promise(() => {}));
    const { c } = setup(f, store);
    c.setIdentity(B);
    expect(c.getState().config).toBeNull();
    expect(resolveFeatures(c.getState().config)["module.mail"]).toBe(true);
    c.dispose();
  });

  it("sign-out clears memory and the cache and stops all timers", async () => {
    const f = vi.fn<Fetcher>().mockResolvedValue(ok(plainPayload()));
    const { c, store } = setup(f);
    c.setIdentity(A);
    await flush();
    expect(store.data.size).toBe(1);
    c.setIdentity(null);
    expect(c.getState()).toMatchObject({ identity: null, config: null, source: "none" });
    expect(store.data.size).toBe(0);
    const calls = f.mock.calls.length;
    await vi.advanceTimersByTimeAsync(24 * 3600_000);
    expect(f.mock.calls.length).toBe(calls); // nothing fires after sign-out
    c.notifyResume();
    await c.refresh();
    expect(f.mock.calls.length).toBe(calls);
    c.dispose();
  });

  it("setIdentity with the same identity is a no-op (no extra requests)", async () => {
    const f = vi.fn<Fetcher>().mockResolvedValue(ok(plainPayload()));
    const { c } = setup(f);
    c.setIdentity(A); c.setIdentity(A); c.setIdentity(A);
    await flush();
    expect(f).toHaveBeenCalledTimes(1);
    c.dispose();
  });

  it("a configuration change while running is applied and notified to subscribers", async () => {
    const f = vi.fn<Fetcher>()
      .mockResolvedValueOnce(ok(plainPayload({ configVersion: 1, ttlSeconds: 300 })))
      .mockResolvedValue(ok(plainPayload({ configVersion: 2, ttlSeconds: 300, features: { ...plainPayload().features, "module.tasks": false } })));
    const { c } = setup(f);
    const seen: boolean[] = [];
    c.subscribe(() => seen.push(resolveFeatures(c.getState().config)["module.tasks"]));
    c.setIdentity(A);
    await flush();
    expect(resolveFeatures(c.getState().config)["module.tasks"]).toBe(true);
    await vi.advanceTimersByTimeAsync(400_000);
    expect(resolveFeatures(c.getState().config)["module.tasks"]).toBe(false);
    expect(seen).toContain(false);
    c.dispose();
  });
});
