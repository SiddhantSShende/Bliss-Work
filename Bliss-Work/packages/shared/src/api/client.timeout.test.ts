import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ApiClient, ApiError } from "./client";

function client(timeoutMs = 1_000) {
  return new ApiClient({
    authBase: "http://auth.test",
    taskBase: "http://task.test",
    messagingBase: "http://messaging.test",
    telemetryBase: "http://telemetry.test",
    notificationBase: "http://notification.test",
    presenceBase: "http://presence.test",
    getToken: () => "t",
    timeoutMs,
  } as never);
}

describe("ApiClient 408", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it("its OWN abort timer is flagged clientTimeout — no response ever arrived", async () => {
    vi.stubGlobal("fetch", vi.fn((_u: string, init?: RequestInit) =>
      new Promise((_res, rej) => init?.signal?.addEventListener("abort", () => rej(new DOMException("aborted", "AbortError"))))));
    const result = client().unreadCounts().catch((e: unknown) => e);
    await vi.advanceTimersByTimeAsync(1_001);
    const err = (await result) as ApiError;
    expect(err).toBeInstanceOf(ApiError);
    expect(err.status).toBe(408);
    expect(err.clientTimeout).toBe(true);
    expect(err.local).toBe(false); // it is a symptom, not a deterministic client-side rejection
  });

  it("a 408 the SERVER sent is not flagged — it is an answer", async () => {
    vi.stubGlobal("fetch", vi.fn().mockResolvedValue(new Response("Request Timeout", { status: 408 })));
    const err = (await client().unreadCounts().catch((e: unknown) => e)) as ApiError;
    expect(err.status).toBe(408);
    expect(err.clientTimeout).toBe(false);
  });
});
