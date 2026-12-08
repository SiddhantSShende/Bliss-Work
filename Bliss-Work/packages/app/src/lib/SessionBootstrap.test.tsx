import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import type { SessionDTO } from "@taskboard/shared";
import { useSession } from "../store/session";
import type { RefreshResult } from "./refresh";

const h = vi.hoisted(() => ({ refresh: vi.fn(), requestSession: vi.fn(), resetCooldown: vi.fn() }));
vi.mock("./refresh", () => ({ refreshSessionDetailed: h.refresh, resetRefreshCooldown: h.resetCooldown }));
vi.mock("./authChannel", () => ({ requestSession: h.requestSession }));

import { SLOW_AFTER_MS, SessionBootstrap, UNAVAILABLE_RETRY_DELAYS_MS } from "./SessionBootstrap";

const USER = { id: "u", orgId: "o", username: "sam", displayName: "Sam", email: "s@e.co", roles: ["member"] } as unknown as SessionDTO["user"];
const CONFIG = { authBase: "https://auth.test", persistToken: undefined, getRefreshToken: undefined } as never;

const settle = (r: RefreshResult) => h.refresh.mockResolvedValue(r);
const never = () => h.refresh.mockReturnValue(new Promise(() => {}));
function mount(path = "/app") {
  return render(
    <MemoryRouter initialEntries={[path]}>
      <SessionBootstrap config={CONFIG}>
        <div>the app</div>
      </SessionBootstrap>
    </MemoryRouter>,
  );
}

describe("SessionBootstrap", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    h.refresh.mockReset();
    h.requestSession.mockReset();
    useSession.setState({ status: "loading", user: null, accessToken: null, expiresAt: null });
  });
  afterEach(() => vi.useRealTimers());

  it("says what it is waiting for after 5 s, with no button (the one request is still in flight)", async () => {
    never();
    mount();
    expect(screen.getByText("Loading…")).toBeInTheDocument();
    await act(() => vi.advanceTimersByTimeAsync(SLOW_AFTER_MS - 100));
    expect(screen.queryByRole("status")).not.toBeInTheDocument();

    await act(() => vi.advanceTimersByTimeAsync(200));
    expect(screen.getByRole("status")).toHaveTextContent("Still connecting to the server…");
    expect(screen.queryByRole("button")).not.toBeInTheDocument();
    expect(h.refresh).toHaveBeenCalledTimes(1);
    await act(() => vi.advanceTimersByTimeAsync(60_000));
    expect(h.refresh).toHaveBeenCalledTimes(1); // and it never starts a second one by itself
  });

  it("successful refresh: straight to the app", async () => {
    h.refresh.mockImplementation(async () => {
      useSession.getState().setSession({ user: USER, accessToken: "t", expiresIn: 900 });
      return { session: {} as SessionDTO, outcome: "ok" };
    });
    mount();
    await act(() => vi.advanceTimersByTimeAsync(10));
    expect(screen.getByText("the app")).toBeInTheDocument();
  });

  it.each(["terminal", "rejected", "superseded"] as const)("%s: signed out, app (sign-in) rendered as before — no recovery screen", async (outcome) => {
    useSession.setState({ status: "loading" });
    settle({ session: null, outcome });
    mount();
    await act(() => vi.advanceTimersByTimeAsync(10));
    expect(screen.getByText("the app")).toBeInTheDocument();
    expect(useSession.getState().status).toBe("anon"); // invalid / expired session → cleared
  });

  it("offline (nothing was sent): offers Try again, which makes a fresh attempt", async () => {
    settle({ session: null, outcome: "offline" });
    mount();
    await act(() => vi.advanceTimersByTimeAsync(10));
    expect(screen.getByText("You appear to be offline")).toBeInTheDocument();
    expect(h.refresh).toHaveBeenCalledTimes(1);

    h.refresh.mockImplementation(async () => {
      useSession.getState().setSession({ user: USER, accessToken: "t", expiresIn: 900 });
      return { session: {} as SessionDTO, outcome: "ok" };
    });
    await act(async () => {
      fireEvent.click(screen.getByText("Try again"));
      await vi.advanceTimersByTimeAsync(10);
    });
    expect(h.refresh).toHaveBeenCalledTimes(2);
    expect(screen.getByText("the app")).toBeInTheDocument();
  });

  it("lost response (ambiguous): NO retry of any kind — one request, an explanation, and only 'Sign in again'", async () => {
    useSession.setState({ status: "loading", user: USER, accessToken: "kept", expiresAt: null });
    settle({ session: null, outcome: "ambiguous" });
    mount();
    await act(() => vi.advanceTimersByTimeAsync(10));

    expect(screen.getByText("We couldn't confirm your session")).toBeInTheDocument();
    expect(screen.queryByText("Try again")).not.toBeInTheDocument();
    expect(screen.getAllByRole("button").map((b) => b.textContent)).toEqual(["Sign in again"]); // the only action
    await act(() => vi.advanceTimersByTimeAsync(120_000));
    expect(h.refresh).toHaveBeenCalledTimes(1);
    // the user has not decided yet: the store is untouched, the app is not shown
    expect(useSession.getState().accessToken).toBe("kept");
    expect(screen.queryByText("the app")).not.toBeInTheDocument();

    fireEvent.click(screen.getByText("Sign in again"));
    expect(useSession.getState().status).toBe("anon");
    expect(screen.getByText("the app")).toBeInTheDocument(); // → RequireAuth sends it to /login
    expect(h.refresh).toHaveBeenCalledTimes(1); // signing in again never replays the refresh
  });

  it("an unresponsive auth host ends in the recovery screen, not in an endless Loading…", async () => {
    let fail!: () => void;
    h.refresh.mockReturnValue(new Promise((r) => (fail = () => r({ session: null, outcome: "ambiguous" }))));
    mount();
    await act(() => vi.advanceTimersByTimeAsync(SLOW_AFTER_MS + 10));
    expect(screen.getByText(/Still connecting/)).toBeInTheDocument();
    await act(async () => { fail(); await vi.advanceTimersByTimeAsync(10); });
    expect(screen.queryByText("Loading…")).not.toBeInTheDocument();
    expect(screen.getByText("Sign in again")).toBeInTheDocument();
  });

  describe("auth service unavailable (503)", () => {
    const unavailable: RefreshResult = { session: null, outcome: "unavailable" };

    it("does NOT sign the user out or send them to sign-in: stays put, says why, retries by itself", async () => {
      useSession.setState({ status: "loading", user: USER, accessToken: "kept", expiresAt: null });
      settle(unavailable);
      mount("/app/settings");
      await act(() => vi.advanceTimersByTimeAsync(10));

      expect(screen.getByText("The service is temporarily unavailable")).toBeInTheDocument();
      expect(screen.getByRole("status")).toHaveTextContent("Retrying…");
      expect(screen.queryByText("Sign in again")).not.toBeInTheDocument();
      expect(screen.queryByText("the app")).not.toBeInTheDocument();
      // nothing in the session store was touched
      expect(useSession.getState().status).toBe("loading");
      expect(useSession.getState().accessToken).toBe("kept");
    });

    it("recovers by itself when the service comes back, and the app renders at the same route", async () => {
      settle(unavailable);
      mount("/app/settings");
      await act(() => vi.advanceTimersByTimeAsync(10));
      expect(screen.getByText("The service is temporarily unavailable")).toBeInTheDocument();

      h.refresh.mockResolvedValue({ session: { accessToken: "t", user: USER, expiresIn: 900 }, outcome: "ok" } satisfies RefreshResult);
      useSession.setState({ status: "authed", user: USER, accessToken: "t", expiresAt: Date.now() + 9e5 });
      await act(() => vi.advanceTimersByTimeAsync(UNAVAILABLE_RETRY_DELAYS_MS[0] + 10));
      expect(screen.getByText("the app")).toBeInTheDocument();
      expect(h.refresh).toHaveBeenCalledTimes(2);
    });

    it("retries a BOUNDED number of times (no infinite loop), then offers a button instead", async () => {
      settle(unavailable);
      mount();
      const total = UNAVAILABLE_RETRY_DELAYS_MS.reduce((a, b) => a + b, 0);
      await act(() => vi.advanceTimersByTimeAsync(total + 1_000));
      expect(h.refresh).toHaveBeenCalledTimes(1 + UNAVAILABLE_RETRY_DELAYS_MS.length);
      await act(() => vi.advanceTimersByTimeAsync(10 * 60_000));
      expect(h.refresh).toHaveBeenCalledTimes(1 + UNAVAILABLE_RETRY_DELAYS_MS.length); // stopped

      expect(screen.queryByRole("status")).not.toBeInTheDocument();
      expect(screen.getAllByRole("button").map((b) => b.textContent)).toEqual(["Try again"]);
      expect(screen.queryByText("Sign in again")).not.toBeInTheDocument();
      expect(screen.queryByText("the app")).not.toBeInTheDocument();
    });

    it("Try again makes a fresh attempt that bypasses the burst cooldown, and can succeed", async () => {
      settle(unavailable);
      mount();
      await act(() => vi.advanceTimersByTimeAsync(UNAVAILABLE_RETRY_DELAYS_MS.reduce((a, b) => a + b, 0) + 1_000));
      const calls = h.refresh.mock.calls.length;
      const resets = h.resetCooldown.mock.calls.length;

      h.refresh.mockResolvedValue({ session: null, outcome: "rejected" } satisfies RefreshResult);
      fireEvent.click(screen.getByText("Try again"));
      await act(() => vi.advanceTimersByTimeAsync(10));
      expect(h.refresh).toHaveBeenCalledTimes(calls + 1);
      expect(h.resetCooldown.mock.calls.length).toBeGreaterThan(resets);
      expect(screen.getByText("the app")).toBeInTheDocument(); // answered: no session -> RequireAuth decides
    });

    it("unmounting during the wait cancels the pending retry", async () => {
      settle(unavailable);
      const { unmount } = mount();
      await act(() => vi.advanceTimersByTimeAsync(10));
      unmount();
      await act(() => vi.advanceTimersByTimeAsync(60_000));
      expect(h.refresh).toHaveBeenCalledTimes(1);
    });
  });

  it("missing cookie (401 'missing' -> rejected): a controlled unauthenticated state, straight to the app's own sign-in gate, no retry", async () => {
    settle({ session: null, outcome: "rejected" });
    mount("/app/settings");
    await act(() => vi.advanceTimersByTimeAsync(10));
    expect(screen.getByText("the app")).toBeInTheDocument();
    expect(useSession.getState().status).toBe("anon");
    await act(() => vi.advanceTimersByTimeAsync(60_000));
    expect(h.refresh).toHaveBeenCalledTimes(1);
  });

  it("admin routes never touch the refresh endpoint", async () => {
    mount("/admin/login");
    await act(() => vi.advanceTimersByTimeAsync(10_000));
    expect(h.refresh).not.toHaveBeenCalled();
    expect(screen.getByText("the app")).toBeInTheDocument();
  });
});
