import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { SessionDTO } from "@taskboard/shared";
import { useSession } from "../store/session";
import { isSessionDead, refreshSession, refreshSessionDetailed, resetRefreshCooldown } from "./refresh";
import { getAuthPhase, resetAuthPhase, markBootstrapped } from "./authPhase";

const AUTH = "https://auth.example.test";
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
const SESSION: SessionDTO = { accessToken: "fresh", user: USER, expiresIn: 900 };

const setOnline = (online: boolean) => vi.spyOn(navigator, "onLine", "get").mockReturnValue(online);
/** Re-arms the circuit breaker (it closes whenever a session becomes authed) and clears the store. */
function freshStore() {
  useSession.getState().setSession({ user: USER, accessToken: "old", expiresIn: 900 });
  useSession.getState().clear();
}

beforeEach(() => {
  vi.useFakeTimers();
  setOnline(true);
  freshStore();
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

describe("refreshSessionDetailed — what the caller may safely do next", () => {
  it("ok: a session, stored, persisted", async () => {
    const fetchMock = vi.fn(async () => new Response(JSON.stringify(SESSION), { status: 200 }));
    vi.stubGlobal("fetch", fetchMock);
    const persist = vi.fn();
    const r = await refreshSessionDetailed(AUTH, persist);
    expect(r.outcome).toBe("ok");
    expect(r.session?.accessToken).toBe("fresh");
    expect(persist).toHaveBeenCalledWith("fresh");
    expect(useSession.getState().status).toBe("authed");
  });

  it.each(["unknown", "expired", "reused", "deactivated"])("terminal: an invalid/expired session (%s) ends the session", async (code) => {
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ code }), { status: 401 })));
    const persist = vi.fn();
    const r = await refreshSessionDetailed(AUTH, persist);
    expect(r).toEqual({ session: null, outcome: "terminal" });
    expect(persist).toHaveBeenCalledWith(null); // the stored token is dropped
  });

  it("rejected: a server refusal that rotated nothing (no credential / 4xx) is not terminal and not ambiguous", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ code: "missing" }), { status: 401 })));
    expect((await refreshSessionDetailed(AUTH)).outcome).toBe("rejected");
    freshStore();
    vi.stubGlobal("fetch", vi.fn(async () => new Response("no", { status: 403 })));
    expect((await refreshSessionDetailed(AUTH)).outcome).toBe("rejected");
  });

  it("offline: connection failure BEFORE transmission — no request exists, so asking again is safe", async () => {
    const fetchMock = vi.fn();
    vi.stubGlobal("fetch", fetchMock);
    setOnline(false);
    expect(await refreshSessionDetailed(AUTH)).toEqual({ session: null, outcome: "offline" });
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it("ambiguous: a LOST RESPONSE (connection reset after sending) — and it is attempted exactly once", async () => {
    const fetchMock = vi.fn().mockRejectedValue(new TypeError("Failed to fetch"));
    vi.stubGlobal("fetch", fetchMock);
    const r = await refreshSessionDetailed(AUTH);
    expect(r).toEqual({ session: null, outcome: "ambiguous" });
    await vi.advanceTimersByTimeAsync(120_000); // nothing schedules a second attempt
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });

  it("ambiguous: our own 30 s abort", async () => {
    vi.stubGlobal("fetch", vi.fn((_u: string, init?: RequestInit) =>
      new Promise((_res, rej) => init?.signal?.addEventListener("abort", () => rej(new DOMException("aborted", "AbortError"))))));
    const pending = refreshSessionDetailed(AUTH);
    await vi.advanceTimersByTimeAsync(30_001);
    expect((await pending).outcome).toBe("ambiguous");
  });

  it("ambiguous: a 5xx may have come from a gateway after the rotation committed", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => new Response("bad gateway", { status: 502 })));
    expect((await refreshSessionDetailed(AUTH)).outcome).toBe("ambiguous");
  });

  it("ambiguous: a 200 whose body we cannot read means a rotated token we never saw", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => new Response("<html>proxy</html>", { status: 200 })));
    expect((await refreshSessionDetailed(AUTH)).outcome).toBe("ambiguous");
    freshStore();
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ nope: 1 }), { status: 200 })));
    expect((await refreshSessionDetailed(AUTH)).outcome).toBe("ambiguous");
  });

  it("superseded: the user signed out while it was in flight — the result is dropped, not resurrected", async () => {
    let release!: () => void;
    vi.stubGlobal("fetch", vi.fn(() => new Promise<Response>((r) => (release = () => r(new Response(JSON.stringify(SESSION), { status: 200 }))))));
    const pending = refreshSessionDetailed(AUTH);
    await vi.advanceTimersByTimeAsync(5);
    useSession.getState().clear(); // sign-out mid-flight
    release();
    expect(await pending).toEqual({ session: null, outcome: "superseded" });
    expect(useSession.getState().status).toBe("anon");
  });

  it("single-flight: concurrent callers share ONE request (a rotating token is never presented twice)", async () => {
    const fetchMock = vi.fn(async () => new Response(JSON.stringify(SESSION), { status: 200 }));
    vi.stubGlobal("fetch", fetchMock);
    const [a, b] = await Promise.all([refreshSessionDetailed(AUTH), refreshSession(AUTH)]);
    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(a.outcome).toBe("ok");
    expect(b?.accessToken).toBe("fresh");
  });
});

describe("refreshSessionDetailed — rejection diagnostics", () => {
  const SECRET = "SpentOrForeignRefreshToken_0123456789abcdefghij";

  it("logs status, server code and token source for a body-token 'unknown', and never the token", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ code: "unknown" }), { status: 401 })));
    const r = await refreshSessionDetailed(AUTH, undefined, async () => SECRET);
    expect(r.outcome).toBe("terminal");
    const line = warn.mock.calls.map((c) => c.join(" ")).find((l) => l.includes("[auth] refresh rejected"));
    expect(line).toBeDefined();
    expect(line).toContain("status=401");
    expect(line).toContain("code=unknown");
    expect(line).toContain("source=body");
    expect(line).toContain("terminal=true");
    expect(warn.mock.calls.flat().join(" ")).not.toContain(SECRET);
  });

  it("reports source=cookie when no token is handed over (web), and code=none for a non-JSON 5xx", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    vi.stubGlobal("fetch", vi.fn(async () => new Response("bad gateway", { status: 502 })));
    const r = await refreshSessionDetailed(AUTH);
    expect(r.outcome).toBe("ambiguous"); // unchanged: a 5xx may have rotated the token
    const line = warn.mock.calls.map((c) => c.join(" ")).find((l) => l.includes("[auth] refresh rejected"));
    expect(line).toContain("status=502");
    expect(line).toContain("code=none");
    expect(line).toContain("source=cookie");
    expect(line).toContain("terminal=false");
  });

  it("stays quiet on success", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify(SESSION), { status: 200 })));
    await refreshSessionDetailed(AUTH);
    expect(warn.mock.calls.flat().join(" ")).not.toContain("refresh rejected");
  });
});

describe("refreshSessionDetailed — 503 is an outage, not a verdict on the session", () => {
  const unavailable = () =>
    vi.fn(async () => new Response("no upstreams available", { status: 503, headers: { "retry-after": "2" } }));

  it("unavailable: a 503 keeps the signed-in session, persists nothing, and is never terminal", async () => {
    useSession.getState().setSession({ user: USER, accessToken: "live", expiresIn: 900 });
    vi.stubGlobal("fetch", unavailable());
    const persist = vi.fn();
    const r = await refreshSessionDetailed(AUTH, persist);
    expect(r).toEqual({ session: null, outcome: "unavailable" });
    expect(persist).not.toHaveBeenCalled();
    expect(useSession.getState().status).toBe("authed");
    expect(useSession.getState().accessToken).toBe("live");
    expect(isSessionDead()).toBe(false);
  });

  it("every other 5xx stays ambiguous (the gateway may have answered AFTER the rotation committed)", async () => {
    for (const status of [500, 502, 504]) {
      resetRefreshCooldown();
      vi.stubGlobal("fetch", vi.fn(async () => new Response("", { status })));
      expect((await refreshSessionDetailed(AUTH)).outcome, String(status)).toBe("ambiguous");
    }
  });

  it("a 401 and a 503 take different paths: 401 'missing' is a refusal, 503 is an outage", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ code: "missing" }), { status: 401 })));
    expect((await refreshSessionDetailed(AUTH)).outcome).toBe("rejected");
    resetRefreshCooldown();
    vi.stubGlobal("fetch", unavailable());
    expect((await refreshSessionDetailed(AUTH)).outcome).toBe("unavailable");
  });

  it("backs off: 3 s, then 6 s, then 12 s — a burst inside the window makes ONE request, not one each", async () => {
    const fetchMock = unavailable();
    vi.stubGlobal("fetch", fetchMock);
    await refreshSessionDetailed(AUTH);
    expect(fetchMock).toHaveBeenCalledTimes(1);
    await Promise.all([refreshSessionDetailed(AUTH), refreshSessionDetailed(AUTH), refreshSessionDetailed(AUTH)]);
    expect(fetchMock).toHaveBeenCalledTimes(1); // answered locally

    vi.setSystemTime(Date.now() + 3_100);
    await refreshSessionDetailed(AUTH); // 2nd real attempt → cooldown now 6 s
    expect(fetchMock).toHaveBeenCalledTimes(2);
    vi.setSystemTime(Date.now() + 3_100);
    await refreshSessionDetailed(AUTH);
    expect(fetchMock).toHaveBeenCalledTimes(2); // still inside 6 s
    vi.setSystemTime(Date.now() + 3_100);
    await refreshSessionDetailed(AUTH);
    expect(fetchMock).toHaveBeenCalledTimes(3);
  });

  it("recovers on its own, a bounded number of times, while signed in — then stops asking", async () => {
    useSession.getState().setSession({ user: USER, accessToken: "live", expiresIn: 900 });
    const fetchMock = unavailable();
    vi.stubGlobal("fetch", fetchMock);
    await refreshSessionDetailed(AUTH);
    expect(getAuthPhase()).toBe("TEMPORARILY_UNAVAILABLE");
    await vi.advanceTimersByTimeAsync(10 * 60_000); // ten minutes of an outage with nobody asking
    expect(fetchMock.mock.calls.length).toBe(1 + 3); // the first attempt + MAX_AUTO_PROBES, never an endless loop
  });

  it("a probe that gets an answer clears the notice and the session is untouched", async () => {
    useSession.getState().setSession({ user: USER, accessToken: "live", expiresIn: 900 });
    let up = false;
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => (up ? new Response(JSON.stringify(SESSION), { status: 200 }) : new Response("", { status: 503 }))),
    );
    await refreshSessionDetailed(AUTH);
    expect(getAuthPhase()).toBe("TEMPORARILY_UNAVAILABLE");
    up = true;
    await vi.advanceTimersByTimeAsync(4_000);
    expect(getAuthPhase()).toBe("AUTHENTICATED");
    expect(useSession.getState().accessToken).toBe("fresh");
  });

  it("does not probe when nobody is signed in (the bootstrap runs its own bounded retry)", async () => {
    const fetchMock = unavailable();
    vi.stubGlobal("fetch", fetchMock);
    await refreshSessionDetailed(AUTH);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });
});

describe("refreshSessionDetailed — timing never records secrets", () => {
  it("auth:refresh is recorded as OK for any answer (a 401 is a healthy answer), FAILED only when nothing came back", async () => {
    const { summarize } = await import("./navPerf");
    const row = () => summarize().find((s) => s.name === "auth:refresh");
    const before = { count: row()?.count ?? 0, failed: row()?.failed ?? 0 };
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ code: "missing" }), { status: 401 })));
    await refreshSessionDetailed(AUTH);
    expect(row()!.count).toBe(before.count + 1);
    expect(row()!.failed).toBe(before.failed);
    resetRefreshCooldown();
    vi.stubGlobal("fetch", vi.fn(async () => Promise.reject(new TypeError("Failed to fetch"))));
    await refreshSessionDetailed(AUTH);
    expect(row()!.failed).toBe(before.failed + 1);
  });
});
