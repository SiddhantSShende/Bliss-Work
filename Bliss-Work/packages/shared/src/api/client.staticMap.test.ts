import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ApiClient, STATIC_MAP_TIMEOUT_MS } from "./client";

function client() {
  return new ApiClient({
    authBase: "http://auth.test",
    taskBase: "http://task.test",
    messagingBase: "http://messaging.test",
    telemetryBase: "http://telemetry.test",
    notificationBase: "http://notification.test",
    presenceBase: "http://presence.test",
    getToken: () => "t",
  } as never);
}

/** A fetch that never answers on its own but honours the AbortSignal, like the real one. */
function hangingFetch() {
  return vi.fn((_url: string, init?: RequestInit) =>
    new Promise<Response>((_resolve, reject) => {
      const abort = () => reject(new DOMException("aborted", "AbortError"));
      if (init?.signal?.aborted) abort(); // real fetch rejects at once on an aborted signal
      else init?.signal?.addEventListener("abort", abort);
    }),
  );
}

const png = () => new Response(new Blob(["x"], { type: "image/png" }), { status: 200 });

describe("ApiClient.staticMap", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it("returns the image on success", async () => {
    vi.stubGlobal("fetch", vi.fn().mockResolvedValue(png()));
    const blob = await client().staticMap(1, 2);
    expect(blob?.type).toBe("image/png");
  });

  it("is null for 'no thumbnail here' (204, error status, non-image) — a supported state", async () => {
    for (const res of [new Response(null, { status: 204 }), new Response("no", { status: 500 }), new Response("<html>", { status: 200, headers: { "content-type": "text/html" } })]) {
      vi.stubGlobal("fetch", vi.fn().mockResolvedValue(res));
      expect(await client().staticMap(1, 2)).toBeNull();
    }
  });

  it("gives up after the deadline with a TimeoutError — not null, which the query cache would keep", async () => {
    const f = hangingFetch();
    vi.stubGlobal("fetch", f);
    const result = client().staticMap(1, 2).then(() => "resolved", (e: DOMException) => e.name);
    await vi.advanceTimersByTimeAsync(STATIC_MAP_TIMEOUT_MS - 1);
    expect(f).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(2);
    expect(await result).toBe("TimeoutError");
  });

  it("the deadline also covers a body that stalls after the headers arrive", async () => {
    // Like real fetch: headers arrive, then reading the body rejects once the signal aborts.
    vi.stubGlobal("fetch", vi.fn((_u: string, init?: RequestInit) =>
      Promise.resolve({
        status: 200,
        ok: true,
        blob: () =>
          new Promise<Blob>((_res, rej) => init?.signal?.addEventListener("abort", () => rej(new DOMException("aborted", "AbortError")))),
      } as unknown as Response),
    ));
    const result = client().staticMap(1, 2, 15, { timeoutMs: 100 }).then(() => "resolved", (e: DOMException) => e.name);
    await vi.advanceTimersByTimeAsync(150);
    expect(await result).toBe("TimeoutError");
  });

  it("a cancelled request (caller's signal) rethrows the abort — it is never reported as 'no thumbnail'", async () => {
    vi.stubGlobal("fetch", hangingFetch());
    const ctl = new AbortController();
    const result = client().staticMap(1, 2, 15, { signal: ctl.signal }).then(() => "resolved", (e: DOMException) => e.name);
    await vi.advanceTimersByTimeAsync(10);
    ctl.abort();
    expect(await result).toBe("AbortError");
  });

  it("an already-aborted signal makes no request that survives", async () => {
    const f = hangingFetch();
    vi.stubGlobal("fetch", f);
    const ctl = new AbortController();
    ctl.abort();
    const name = await client().staticMap(1, 2, 15, { signal: ctl.signal }).then(() => "resolved", (e: DOMException) => e.name);
    expect(name).toBe("AbortError");
  });

  it("recovers: a timeout does not poison the next attempt", async () => {
    const f = vi.fn()
      .mockImplementationOnce((_u: string, init?: RequestInit) => new Promise((_r, reject) => init?.signal?.addEventListener("abort", () => reject(new DOMException("a", "AbortError")))))
      .mockResolvedValueOnce(png());
    vi.stubGlobal("fetch", f);
    const api = client();
    const first = api.staticMap(1, 2).then(() => "ok", (e: DOMException) => e.name);
    await vi.advanceTimersByTimeAsync(STATIC_MAP_TIMEOUT_MS + 1);
    expect(await first).toBe("TimeoutError");
    const second = await api.staticMap(1, 2);
    expect(second?.type).toBe("image/png");
  });

  it("clears its timer: no stray abort after a normal success", async () => {
    vi.stubGlobal("fetch", vi.fn().mockResolvedValue(png()));
    await client().staticMap(1, 2);
    expect(vi.getTimerCount()).toBe(0);
  });
});
