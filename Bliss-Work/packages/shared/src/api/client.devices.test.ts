/** registerDevice / unregisterDevice talk to notification-svc (/api/v1/devices), not telemetry. */
import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiClient } from "./client";

function setup(status = 204) {
  const fetchMock = vi.fn(async (_url: string, _init?: RequestInit) => new Response(null, { status }));
  vi.stubGlobal("fetch", fetchMock);
  const client = new ApiClient({
    notificationBase: "https://x.test/api/notifications",
    telemetryBase: "https://x.test/api/telemetry",
    getToken: async () => "jwt",
  } as never);
  return { client, fetchMock };
}

afterEach(() => vi.unstubAllGlobals());

describe("push device registration", () => {
  it("POSTs the token to the notification service with the caller's bearer token", async () => {
    const { client, fetchMock } = setup();
    await client.registerDevice({ deviceId: "device-12345", token: "tok-abcdefghijklmnopqrstuvwxyz", appVersion: "0.1.0" });
    const [url, init] = fetchMock.mock.calls[0]!;
    expect(url).toBe("https://x.test/api/notifications/api/v1/devices");
    expect(init?.method).toBe("POST");
    expect((init?.headers as Record<string, string>).authorization).toBe("Bearer jwt");
    expect(JSON.parse(init?.body as string)).toEqual({
      platform: "android",
      deviceId: "device-12345",
      token: "tok-abcdefghijklmnopqrstuvwxyz",
      appVersion: "0.1.0",
    });
  });

  it("never sends a user or org id: identity is the access token's", async () => {
    const { client, fetchMock } = setup();
    await client.registerDevice({ deviceId: "device-12345", token: "tok-abcdefghijklmnopqrstuvwxyz" });
    const body = JSON.parse(fetchMock.mock.calls[0]![1]?.body as string);
    expect(Object.keys(body).sort()).toEqual(["deviceId", "platform", "token"]);
  });

  it("DELETEs by deviceId on sign-out", async () => {
    const { client, fetchMock } = setup();
    await client.unregisterDevice({ deviceId: "device-12345" });
    const [url, init] = fetchMock.mock.calls[0]!;
    expect(url).toBe("https://x.test/api/notifications/api/v1/devices");
    expect(init?.method).toBe("DELETE");
    expect(JSON.parse(init?.body as string)).toEqual({ deviceId: "device-12345" });
  });

  it("surfaces a server rejection instead of swallowing it", async () => {
    const { client } = setup(400);
    await expect(client.registerDevice({ deviceId: "device-12345", token: "tok-abcdefghijklmnopqrstuvwxyz" })).rejects.toThrow();
  });
});
