/**
 * POST <telemetryBase>/telemetry/beacon with a token the server has stopped honouring.
 *
 * telemetry-svc answers 401 `stale_version` to a token that is still inside its `exp` but older
 * than the holder's last role/standing/session change (shared authz_version guard — e.g. the user
 * revoked another session from Settings). The client's contract is: that ONE 401 triggers ONE
 * refresh and ONE replay with the new bearer, and the beacon lands; it must neither loop nor drop
 * the batch. The URL is `/api/telemetry` + `/telemetry/beacon` on purpose — Caddy's handle_path
 * strips the first segment, so the doubled word is the real shape, not a typo.
 */
import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiClient } from "./client";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const ACK = { sessionId: "s1", accepted: 1 };

function make(opts: { refresh: () => Promise<string | null> }) {
  let token: string | null = "stale-token";
  const sent: { url: string; auth: string | null; keepalive: boolean | undefined }[] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const auth = (init?.headers as Record<string, string>)?.authorization ?? null;
      sent.push({ url, auth, keepalive: init?.keepalive });
      return auth === "Bearer fresh-token"
        ? new Response(JSON.stringify(ACK), { status: 200, headers: { "content-type": "application/json" } })
        : new Response('{"error":{"code":"unauthorized","message":"stale_authorization"}}', { status: 401 });
    }),
  );
  const api = new ApiClient({
    authBase: "https://app.test/api/auth",
    taskBase: "https://app.test/api/task",
    messagingBase: "https://app.test/api/messaging",
    telemetryBase: "https://app.test/api/telemetry",
    notificationBase: "https://app.test/api/notification",
    presenceBase: "https://app.test",
    getToken: () => token,
    refreshToken: async () => {
      const fresh = await opts.refresh();
      if (fresh) token = fresh;
      return fresh;
    },
  } as never);
  return { api, sent };
}

const body = { sessionId: null, source: "web", activeMs: 0, idleMs: 0, ended: false, events: [], clientEventId: "c1" };

describe("ApiClient.sendBeacon with a stale token", () => {
  it("refreshes once and replays the same beacon with the new bearer", async () => {
    const refresh = vi.fn(async () => "fresh-token");
    const { api, sent } = make({ refresh });

    await expect(api.sendBeacon(body)).resolves.toEqual(ACK);

    expect(refresh).toHaveBeenCalledTimes(1);
    expect(sent.map((s) => s.auth)).toEqual(["Bearer stale-token", "Bearer fresh-token"]);
    expect(sent.every((s) => s.url === "https://app.test/api/telemetry/telemetry/beacon")).toBe(true);
    // keepalive survives the replay (the pagehide goodbye depends on it).
    expect(sent.every((s) => s.keepalive === true)).toBe(true);
  });

  it("does not loop when the refresh cannot help: one replay at most, then the 401 surfaces", async () => {
    const refresh = vi.fn(async () => null);
    const { api, sent } = make({ refresh });

    await expect(api.sendBeacon(body)).rejects.toMatchObject({ status: 401 });

    expect(refresh).toHaveBeenCalledTimes(1);
    expect(sent).toHaveLength(1);
  });
});
