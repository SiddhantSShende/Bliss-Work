/**
 * The REAL ApiClient wired to the REAL refresh module exactly as RuntimeProvider
 * wires them (pre-flight getToken + 401-replay refreshToken), with only `fetch`
 * stubbed. This is where "a 503 must not sign anybody out" and "no refresh storm"
 * are decided end to end, as opposed to in either half alone.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ApiClient, ApiError, type SessionDTO } from "@taskboard/shared";
import { useSession } from "../store/session";
import { ensureFreshSession, refreshSession, resetRefreshCooldown } from "./refresh";
import { getAuthPhase, markBootstrapped, resetAuthPhase } from "./authPhase";

const AUTH = "https://app.example.test/api/auth";
const USER: SessionDTO["user"] = {
  id: "0d0c1c0e-6a52-4d54-9d0b-3f6a3d3a7f11",
  orgId: "5b7f2a4e-7c26-4a35-8f0d-0e6f0a6f9c22",
  orgName: "Acme",
  username: "sam",
  displayName: "Sam",
  email: "sam@example.test",
  roles: ["member"],
  plan: "free",
  avatarUrl: null,
  mfaEnrolled: false,
  orgRequireMfaForAdmins: false,
  orgMfaGracePeriodEndsAt: null,
  themePrefs: null,
};
const ME = { ...USER, customThemeRevision: 0 };
const SESSION: SessionDTO = { accessToken: "fresh", user: USER, expiresIn: 900 };

function makeApi() {
  const persist = vi.fn();
  const api = new ApiClient({
    authBase: AUTH,
    taskBase: "https://t.test",
    messagingBase: "https://m.test",
    telemetryBase: "https://te.test",
    notificationBase: "https://n.test",
    graphBase: "https://g.test",
    stickyBase: "https://s.test",
    integrationsBase: "https://i.test",
    presenceBase: "https://p.test",
    getToken: async () => {
      await ensureFreshSession(AUTH, persist);
      return useSession.getState().accessToken ?? "";
    },
    refreshToken: () => refreshSession(AUTH, persist).then((s) => s?.accessToken ?? null),
  } as never);
  return api;
}

type Route = (url: string, init?: RequestInit) => Response | Promise<Response>;
function stubFetch(route: Route) {
  const calls: string[] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      calls.push(`${init?.method ?? "GET"} ${url.replace(AUTH, "")}`);
      return route(url, init);
    }),
  );
  return calls;
}
const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status });
const refreshCalls = (calls: string[]) => calls.filter((c) => c.includes("/auth/refresh")).length;

beforeEach(() => {
  vi.useFakeTimers();
  vi.spyOn(navigator, "onLine", "get").mockReturnValue(true);
  useSession.getState().setSession({ user: USER, accessToken: "live", expiresIn: 900 }); // closes the circuit breaker
  resetRefreshCooldown();
  resetAuthPhase();
  markBootstrapped();
});
afterEach(() => {
  useSession.getState().clear();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("API failures never sign the user out", () => {
  it("503 on GET /auth/me: surfaces as a 503, no refresh attempted, session intact", async () => {
    const calls = stubFetch(() => json({ error: { code: "service_unavailable" } }, 503));
    await expect(makeApi().me()).rejects.toMatchObject({ status: 503 });
    expect(refreshCalls(calls)).toBe(0); // a 503 is not "your token is bad"
    expect(useSession.getState()).toMatchObject({ status: "authed", accessToken: "live" });
  });

  it("504 gateway timeout on /auth/me: a 504, session intact", async () => {
    stubFetch(() => new Response("", { status: 504 }));
    await expect(makeApi().me()).rejects.toMatchObject({ status: 504 });
    expect(useSession.getState().status).toBe("authed");
  });

  it("network failure: the TypeError propagates, session intact", async () => {
    stubFetch(() => Promise.reject(new TypeError("Failed to fetch")));
    await expect(makeApi().me()).rejects.toBeInstanceOf(TypeError);
    expect(useSession.getState().status).toBe("authed");
  });

  it("malformed /auth/me body: a local 502 validation error, never fake user data, session intact", async () => {
    stubFetch(() => json({ nope: true }));
    const err = await makeApi().me().catch((e) => e);
    expect(err).toBeInstanceOf(ApiError);
    expect(err.status).toBe(502);
    expect(useSession.getState().status).toBe("authed");
  });

  it("expired access token + auth service down: the 401's refresh gets a 503 — the request fails, the session is KEPT", async () => {
    const calls = stubFetch((url) =>
      url.endsWith("/auth/refresh") ? new Response("no upstreams available", { status: 503 }) : json({}, 401),
    );
    await expect(makeApi().me()).rejects.toMatchObject({ status: 401 });
    expect(refreshCalls(calls)).toBe(1);
    expect(useSession.getState()).toMatchObject({ status: "authed", accessToken: "live" });
    expect(getAuthPhase()).toBe("TEMPORARILY_UNAVAILABLE");
  });

  it("a burst of eight 401'd requests during the outage makes ONE refresh and no replays", async () => {
    const calls = stubFetch((url) =>
      url.endsWith("/auth/refresh") ? new Response("", { status: 503 }) : json({}, 401),
    );
    const api = makeApi();
    await Promise.allSettled(Array.from({ length: 8 }, () => api.me()));
    expect(refreshCalls(calls)).toBe(1);
    expect(calls.filter((c) => c.endsWith("/auth/me")).length).toBe(8); // each asked once, none replayed
  });

  it("recovery: once the service is back the next request refreshes, replays once, and succeeds", async () => {
    let up = false;
    const calls = stubFetch((url, init) => {
      if (url.endsWith("/auth/refresh")) return up ? json(SESSION) : new Response("", { status: 503 });
      const bearer = (init?.headers as Record<string, string>)?.authorization;
      return bearer === "Bearer fresh" ? json(ME) : json({}, 401);
    });
    const api = makeApi();
    await expect(api.me()).rejects.toMatchObject({ status: 401 });
    up = true;
    await vi.advanceTimersByTimeAsync(3_500); // past the burst cooldown
    const me = await api.me();
    expect(me.id).toBe(USER.id);
    expect(refreshCalls(calls)).toBeGreaterThanOrEqual(2);
    expect(useSession.getState().accessToken).toBe("fresh");
    expect(getAuthPhase()).toBe("AUTHENTICATED");
  });

  it("a replayed request that is STILL 401 after a good refresh fails once — no loop", async () => {
    const calls = stubFetch((url) => (url.endsWith("/auth/refresh") ? json(SESSION) : json({}, 401)));
    await expect(makeApi().me()).rejects.toMatchObject({ status: 401 });
    expect(calls.filter((c) => c.endsWith("/auth/me")).length).toBe(2); // original + exactly one replay
    expect(refreshCalls(calls)).toBe(1);
  });
});

describe("expiry pre-flight", () => {
  it("an expired token is refreshed BEFORE the request, once, for a whole burst", async () => {
    useSession.getState().setSession({ user: USER, accessToken: "stale", expiresIn: 1 });
    await vi.advanceTimersByTimeAsync(2_000);
    const calls = stubFetch((url, init) =>
      url.endsWith("/auth/refresh") ? json(SESSION) : (init?.headers as Record<string, string>)?.authorization === "Bearer fresh" ? json(ME) : json({}, 401),
    );
    const api = makeApi();
    await Promise.all(Array.from({ length: 6 }, () => api.me()));
    expect(refreshCalls(calls)).toBe(1);
    expect(calls.filter((c) => c.endsWith("/auth/me")).length).toBe(6); // no doomed 401s first
  });
});
