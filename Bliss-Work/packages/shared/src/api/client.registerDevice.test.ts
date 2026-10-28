/** registerDevice: the server's `pushEnabled` answer reaches the caller; an older server's 204 still works. */
import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiClient } from "./client";

const client = () => new ApiClient({ notificationBase: "http://n.test", getToken: async () => "tok" } as never);
const stub = (res: Response) => vi.stubGlobal("fetch", vi.fn(async () => res));
const input = { deviceId: "device-12345", token: "t".repeat(40) };

afterEach(() => vi.unstubAllGlobals());

describe("registerDevice", () => {
  it("returns the server's pushEnabled answer", async () => {
    stub(new Response(JSON.stringify({ pushEnabled: false }), { status: 200, headers: { "content-type": "application/json" } }));
    expect(await client().registerDevice(input)).toEqual({ pushEnabled: false });
  });
  it("an older server that answers 204 resolves to undefined, not an error", async () => {
    stub(new Response(null, { status: 204 }));
    expect(await client().registerDevice(input)).toBeUndefined();
  });
});
