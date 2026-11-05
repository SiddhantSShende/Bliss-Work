import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import type { SessionDTO } from "@taskboard/shared";
import { useSession } from "../store/session";
import type { RefreshResult } from "./refresh";

const h = vi.hoisted(() => ({ refresh: vi.fn(), requestSession: vi.fn() }));
vi.mock("./refresh", () => ({ refreshSessionDetailed: h.refresh }));
vi.mock("./authChannel", () => ({ requestSession: h.requestSession }));

import { SLOW_AFTER_MS, SessionBootstrap } from "./SessionBootstrap";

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

  it("admin routes never touch the refresh endpoint", async () => {
    mount("/admin/login");
    await act(() => vi.advanceTimersByTimeAsync(10_000));
    expect(h.refresh).not.toHaveBeenCalled();
    expect(screen.getByText("the app")).toBeInTheDocument();
  });
});
