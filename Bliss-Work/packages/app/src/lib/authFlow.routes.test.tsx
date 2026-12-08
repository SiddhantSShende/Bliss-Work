/**
 * The real SessionBootstrap + the real RequireAuth + the real refresh module, with
 * only `fetch` stubbed, mounted at a deep link. Decides the user-visible questions:
 * where does the URL end up for a 401, for a 503, and after recovery — and does
 * anything secret reach the console on the way.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter, Route, Routes, useLocation } from "react-router-dom";
import { QueryClientProvider } from "@tanstack/react-query";
import type { SessionDTO } from "@taskboard/shared";
import { useSession } from "../store/session";
import { SessionBootstrap, UNAVAILABLE_RETRY_DELAYS_MS } from "./SessionBootstrap";
import { RequireAuth } from "./RequireAuth";
import { resetRefreshCooldown } from "./refresh";
import { resetAuthPhase } from "./authPhase";
import { ConnectionNotice } from "../features/ConnectionNotice";
import { createAppQueryClient } from "./appQueryClient";
import { RuntimeProvider } from "./runtime";

const AUTH = "https://app.example.test/api/auth";
const SECRET_ACCESS = "SECRET-ACCESS-TOKEN-1";
const SECRET_REFRESH = "SECRET-REFRESH-TOKEN-1";
const USER = {
  id: "0d0c1c0e-6a52-4d54-9d0b-3f6a3d3a7f11", orgId: "5b7f2a4e-7c26-4a35-8f0d-0e6f0a6f9c22", orgName: "Acme", username: "sam", displayName: "Sam", email: "sam@example.test",
  roles: ["member"], plan: "free", avatarUrl: null, mfaEnrolled: false, orgRequireMfaForAdmins: false,
  orgMfaGracePeriodEndsAt: null, themePrefs: null,
} as unknown as SessionDTO["user"];
const SESSION: SessionDTO = { accessToken: SECRET_ACCESS, user: USER, expiresIn: 900 };
const CONFIG = { authBase: AUTH, persistToken: undefined, getRefreshToken: async () => SECRET_REFRESH } as never;

const Where = () => {
  const l = useLocation();
  return <div data-testid="where">{l.pathname + l.search}</div>;
};

function mount(path: string) {
  return render(
    <MemoryRouter initialEntries={[path]}>
      <SessionBootstrap config={CONFIG}>
        <Where />
        <Routes>
          <Route path="/login" element={<div>LOGIN SCREEN</div>} />
          <Route path="/app/*" element={<RequireAuth><div>THE APP</div></RequireAuth>} />
        </Routes>
      </SessionBootstrap>
    </MemoryRouter>,
  );
}
const where = () => screen.getByTestId("where").textContent;
const refreshCalls = (f: ReturnType<typeof vi.fn>) => f.mock.calls.filter((c) => String(c[0]).endsWith("/auth/refresh")).length;

describe("route preservation and recovery", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.spyOn(navigator, "onLine", "get").mockReturnValue(true);
    useSession.getState().setSession({ user: USER, accessToken: "x", expiresIn: 900 });
    useSession.getState().clear();
    useSession.setState({ status: "loading" });
    resetRefreshCooldown();
    resetAuthPhase();
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  it("401 'missing' (signed-out visitor): ONE refresh, then the sign-in screen with the deep link remembered", async () => {
    const fetchMock = vi.fn(async () => new Response(JSON.stringify({ code: "missing" }), { status: 401 }));
    vi.stubGlobal("fetch", fetchMock);
    mount("/app/settings");
    await act(() => vi.advanceTimersByTimeAsync(50));
    expect(screen.getByText("LOGIN SCREEN")).toBeInTheDocument();
    expect(where()).toBe("/login?redirect=%2Fapp%2Fsettings");
    await act(() => vi.advanceTimersByTimeAsync(120_000));
    expect(refreshCalls(fetchMock)).toBe(1); // no loop
    expect(where()).toBe("/login?redirect=%2Fapp%2Fsettings");
  });

  it("503 then recovery: the app appears at /app/settings without ever visiting /login", async () => {
    let up = false;
    const visited: string[] = [];
    const Spy = () => {
      visited.push(useLocation().pathname);
      return null;
    };
    const fetchMock = vi.fn(async () => (up ? new Response(JSON.stringify(SESSION), { status: 200 }) : new Response("", { status: 503 })));
    vi.stubGlobal("fetch", fetchMock);
    render(
      <MemoryRouter initialEntries={["/app/settings"]}>
        <Spy />
        <SessionBootstrap config={CONFIG}>
          <Routes>
            <Route path="/login" element={<div>LOGIN SCREEN</div>} />
            <Route path="/app/*" element={<RequireAuth><div>THE APP</div></RequireAuth>} />
          </Routes>
        </SessionBootstrap>
      </MemoryRouter>,
    );
    await act(() => vi.advanceTimersByTimeAsync(50));
    expect(screen.getByText("The service is temporarily unavailable")).toBeInTheDocument();
    up = true;
    await act(() => vi.advanceTimersByTimeAsync(UNAVAILABLE_RETRY_DELAYS_MS[0] + 100));
    expect(screen.getByText("THE APP")).toBeInTheDocument();
    expect(new Set(visited)).toEqual(new Set(["/app/settings"])); // never /login, never /app, never anything else
    expect(refreshCalls(fetchMock)).toBe(2);
  });

  it("a 503 that never ends: bounded requests, the route is still the deep link, a button is offered", async () => {
    const fetchMock = vi.fn(async () => new Response("", { status: 503 }));
    vi.stubGlobal("fetch", fetchMock);
    mount("/app/settings");
    await act(() => vi.advanceTimersByTimeAsync(10 * 60_000));
    expect(refreshCalls(fetchMock)).toBe(1 + UNAVAILABLE_RETRY_DELAYS_MS.length);
    expect(screen.getByText("Try again")).toBeInTheDocument();
    expect(screen.queryByText("LOGIN SCREEN")).not.toBeInTheDocument();
    fireEvent.click(screen.getByText("Try again"));
    await act(() => vi.advanceTimersByTimeAsync(50));
    expect(refreshCalls(fetchMock)).toBe(2 + UNAVAILABLE_RETRY_DELAYS_MS.length); // exactly one more, then the retries start over
  });

  it("500 refresh_outcome_unknown (commit not acknowledged): NOT treated as an outage — one request, no replay, 'Sign in again' only", async () => {
    const fetchMock = vi.fn(
      async () => new Response(JSON.stringify({ error: { code: "refresh_outcome_unknown" } }), { status: 500 }),
    );
    vi.stubGlobal("fetch", fetchMock);
    mount("/app/settings");
    await act(() => vi.advanceTimersByTimeAsync(10 * 60_000));
    expect(refreshCalls(fetchMock)).toBe(1);
    expect(screen.getByText("Sign in again")).toBeInTheDocument();
    expect(screen.queryByText("Try again")).not.toBeInTheDocument();
  });
});

describe("secrets never reach the console", () => {
  it("across success, 401, 503, 500 and network failure the console never sees a token", async () => {
    vi.useFakeTimers();
    vi.spyOn(navigator, "onLine", "get").mockReturnValue(true);
    const seen: string[] = [];
    for (const m of ["debug", "info", "log", "warn", "error"] as const) {
      vi.spyOn(console, m).mockImplementation((...a: unknown[]) => void seen.push(JSON.stringify(a)));
    }
    const { refreshSessionDetailed, resetRefreshCooldown: reset } = await import("./refresh");
    const responses = [
      () => new Response(JSON.stringify(SESSION), { status: 200 }),
      () => new Response(JSON.stringify({ code: "missing", detail: SECRET_REFRESH }), { status: 401 }),
      () => new Response(JSON.stringify({ code: "reused" }), { status: 401 }),
      () => new Response(SECRET_ACCESS, { status: 503 }),
      () => new Response(`${SECRET_ACCESS} ${SECRET_REFRESH}`, { status: 500 }),
    ];
    for (const make of responses) {
      reset();
      useSession.getState().setSession({ user: USER, accessToken: SECRET_ACCESS, expiresIn: 900 }); // re-arms the breaker
      vi.stubGlobal("fetch", vi.fn(async () => make()));
      await refreshSessionDetailed(AUTH, undefined, async () => SECRET_REFRESH);
    }
    reset();
    vi.stubGlobal("fetch", vi.fn(async () => Promise.reject(new TypeError(`Failed to fetch ${SECRET_ACCESS}`))));
    await refreshSessionDetailed(AUTH, undefined, async () => SECRET_REFRESH);
    await vi.advanceTimersByTimeAsync(60_000);

    expect(seen.length).toBeGreaterThan(0); // the failures ARE logged (instrumentation not suppressed)…
    expect(seen.join("\n")).toContain("[auth] refresh rejected status=503");
    expect(seen.join("\n")).not.toMatch(/SECRET-/); // …but never with a credential in them
    vi.useRealTimers();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });
});

describe("mid-session notice", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.spyOn(navigator, "onLine", "get").mockReturnValue(true);
    useSession.getState().setSession({ user: USER, accessToken: "live", expiresIn: 900 });
    resetRefreshCooldown();
    resetAuthPhase();
  });
  afterEach(() => {
    useSession.getState().clear();
    vi.useRealTimers();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  it("shows while the auth service answers 503, keeps the session, and clears itself when it comes back", async () => {
    let up = false;
    const fetchMock = vi.fn(async () => (up ? new Response(JSON.stringify(SESSION), { status: 200 }) : new Response("", { status: 503 })));
    vi.stubGlobal("fetch", fetchMock);
    const { refreshSessionDetailed } = await import("./refresh");
    const { markBootstrapped } = await import("./authPhase");
    markBootstrapped();
    const client = createAppQueryClient();
    render(
      <QueryClientProvider client={client}>
        <RuntimeProvider config={{ ...(CONFIG as object), wsUrl: "ws://x/ws", router: "browser", kind: "web" } as never}>
          <ConnectionNotice />
        </RuntimeProvider>
      </QueryClientProvider>,
    );
    expect(screen.queryByRole("status")).not.toBeInTheDocument();
    await act(async () => void (await refreshSessionDetailed(AUTH)));
    expect(screen.getByRole("status")).toHaveTextContent("The service is temporarily unavailable");
    expect(useSession.getState()).toMatchObject({ status: "authed", accessToken: "live" });

    up = true;
    fireEvent.click(screen.getByText("Retry now"));
    await act(() => vi.advanceTimersByTimeAsync(50));
    expect(screen.queryByRole("status")).not.toBeInTheDocument();
    expect(useSession.getState().accessToken).toBe(SECRET_ACCESS);
  });
});
