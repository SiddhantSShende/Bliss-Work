import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiClient, ApiError } from "./client";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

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

// The client reports "the reply was unusable" as a 502 — the same status a broken
// gateway returns. Retry policy must be able to tell them apart: asking again for
// a reply that failed OUR validation returns the same reply.
describe("ApiClient marks failures it raised itself as local", () => {
  it("a reply that fails schema validation is a local 502", async () => {
    vi.stubGlobal("fetch", vi.fn().mockResolvedValue(new Response("{}", { status: 200, headers: { "content-type": "application/json" } })));
    const err = await client().unreadCounts().then(
      () => null,
      (e: unknown) => e,
    );
    expect(err).toBeInstanceOf(ApiError);
    expect((err as ApiError).status).toBe(502);
    expect((err as ApiError).local).toBe(true);
  });

  it("a genuine gateway 502 from the server is NOT local, and keeps its Retry-After", async () => {
    vi.stubGlobal("fetch", vi.fn().mockResolvedValue(new Response("bad gateway", { status: 502, headers: { "retry-after": "4" } })));
    const err = (await client().unreadCounts().catch((e: unknown) => e)) as ApiError;
    expect(err.status).toBe(502);
    expect(err.local).toBe(false);
    expect(err.retryAfterMs).toBe(4_000);
  });
});
