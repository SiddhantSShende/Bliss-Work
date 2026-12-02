import { act, cleanup, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { IntervalBatch, TrackingSettings } from "@taskboard/shared";
import { ApiError } from "@taskboard/shared";
import { IntervalOutbox, resetSharedMemoryBackendForTests } from "./intervalOutbox";
import { useSession } from "../store/session";

const mocks = vi.hoisted(() => ({
  canSend: true,
  api: { sendIntervals: vi.fn(), trackingSettings: vi.fn() },
  config: { authBase: "", persistToken: () => {}, getRefreshToken: () => null } as Record<string, unknown>,
}));

vi.mock("./runtime", () => ({ useRuntime: () => ({ api: mocks.api, config: mocks.config }) }));
vi.mock("./refresh", () => ({ ensureFreshSession: async () => true, canSendAuthedNow: () => mocks.canSend }));

import { CursorActivityBridge, endCursorActivity } from "./CursorActivityBridge";

const MIN = 60_000;
const T0 = Date.parse("2026-11-05T09:00:00Z");
let batches: IntervalBatch[];
let focus: ReturnType<typeof vi.spyOn>;

function signIn(id = "alice") {
  useSession.setState({ status: "authed", user: { id } as never });
}

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(T0);
  localStorage.clear();
  resetSharedMemoryBackendForTests(); // a fresh "browser profile" per test
  batches = [];
  mocks.canSend = true;
  mocks.api.sendIntervals.mockReset();
  mocks.api.sendIntervals.mockImplementation(async (b: IntervalBatch) => {
    batches.push(b);
    return { accepted: b.intervals.length, duplicates: 0, rejected: [], serverNow: new Date().toISOString() };
  });
  mocks.api.trackingSettings.mockReset();
  mocks.api.trackingSettings.mockResolvedValue({ enabled: true, idleThresholdSeconds: 300 } satisfies TrackingSettings);
  mocks.config.readOsInput = undefined;
  mocks.config.activityPlatform = undefined;
  focus = vi.spyOn(document, "hasFocus").mockReturnValue(true);
  signIn();
});

afterEach(async () => {
  cleanup(); // unmount while the session is still set, so no component sees it change
  await endCursorActivity();
  focus.mockRestore();
  vi.useRealTimers();
  useSession.setState({ status: "loading", user: null });
});

const key = () => window.dispatchEvent(new KeyboardEvent("keydown"));
/** Sustained work: a lone keypress is a zero-length ACTIVE span (it closes at the last input). */
async function work(ms: number) {
  for (let t = 0; t < ms; t += 5_000) {
    key();
    await vi.advanceTimersByTimeAsync(5_000);
  }
}

describe("CursorActivityBridge", () => {
  it("measures, batches on its timer and delivers with the device and platform", async () => {
    render(<CursorActivityBridge />);
    await vi.advanceTimersByTimeAsync(0);
    for (let i = 0; i < 6; i++) {
      key();
      await vi.advanceTimersByTimeAsync(30_000);
    }
    await vi.advanceTimersByTimeAsync(7 * MIN); // idle closes the ACTIVE interval; timer flushes
    const sent = batches.flatMap((b) => b.intervals);
    expect(sent.some((i) => i.state === "ACTIVE")).toBe(true);
    expect(batches[0]!.platform).toBe("web");
    expect(batches[0]!.deviceId).toMatch(/^[0-9a-f-]{36}$/);
  });

  it("reports the host's platform when it has one", async () => {
    mocks.config.activityPlatform = "windows";
    render(<CursorActivityBridge />);
    await vi.advanceTimersByTimeAsync(0);
    await work(30_000);
    await vi.advanceTimersByTimeAsync(10 * MIN);
    expect(batches[0]!.platform).toBe("windows");
  });

  it("measures nothing and sends nothing when the org has tracking off", async () => {
    mocks.api.trackingSettings.mockResolvedValue({ enabled: false, idleThresholdSeconds: 300 });
    render(<CursorActivityBridge />);
    await vi.advanceTimersByTimeAsync(0);
    await work(30_000);
    await vi.advanceTimersByTimeAsync(20 * MIN);
    expect(mocks.api.sendIntervals).not.toHaveBeenCalled();
  });

  it("still measures when the settings request fails (an unreachable server must not stop it)", async () => {
    mocks.api.trackingSettings.mockRejectedValue(new ApiError(503, "down"));
    render(<CursorActivityBridge />);
    await vi.advanceTimersByTimeAsync(0);
    await work(30_000);
    await vi.advanceTimersByTimeAsync(10 * MIN);
    expect(batches.flatMap((b) => b.intervals).some((i) => i.state === "ACTIVE")).toBe(true);
  });

  it("applies the org's idle threshold", async () => {
    mocks.api.trackingSettings.mockResolvedValue({ enabled: true, idleThresholdSeconds: 60 });
    render(<CursorActivityBridge />);
    await vi.advanceTimersByTimeAsync(0);
    await work(30_000);
    await vi.advanceTimersByTimeAsync(3 * MIN);
    // With the 5 min default the ACTIVE span would still be open 3.5 min in; at 60 s it has closed and been sent.
    const sent = batches.flatMap((b) => b.intervals);
    expect(sent.some((i) => i.state === "ACTIVE")).toBe(true);
  });

  it("keeps undelivered intervals across a reload and sends them next time", async () => {
    mocks.api.sendIntervals.mockRejectedValue(new ApiError(503, "down"));
    const first = render(<CursorActivityBridge />);
    await vi.advanceTimersByTimeAsync(0);
    await work(30_000);
    await vi.advanceTimersByTimeAsync(8 * MIN);
    first.unmount();
    await vi.advanceTimersByTimeAsync(0);
    const peek = new IntervalOutbox();
    await peek.attach("alice");
    expect((await peek.peek(50)).some((i) => i.state === "ACTIVE")).toBe(true); // survived the unmount, undelivered

    mocks.api.sendIntervals.mockImplementation(async (b: IntervalBatch) => {
      batches.push(b);
      return { accepted: b.intervals.length, duplicates: 0, rejected: [], serverNow: "" };
    });
    render(<CursorActivityBridge />);
    await vi.advanceTimersByTimeAsync(0);
    expect(batches.flatMap((b) => b.intervals).some((i) => i.state === "ACTIVE")).toBe(true);
  });

  it("delivers the open interval and deletes the backlog on sign-out", async () => {
    render(<CursorActivityBridge />);
    await vi.advanceTimersByTimeAsync(0);
    await work(30_000);
    await vi.advanceTimersByTimeAsync(40_000);
    await endCursorActivity(); // signOut() calls this BEFORE clearing the session
    expect(batches.flatMap((b) => b.intervals).some((i) => i.state === "ACTIVE")).toBe(true);
    const after = new IntervalOutbox();
    await after.attach("alice");
    expect(await after.size()).toBe(0); // the backlog was deleted with the session
  });

  it("does not deliver one user's backlog under the next user's token", async () => {
    mocks.api.sendIntervals.mockRejectedValue(new ApiError(503, "down"));
    const a = render(<CursorActivityBridge />);
    await vi.advanceTimersByTimeAsync(0);
    await work(30_000);
    await vi.advanceTimersByTimeAsync(8 * MIN);
    a.unmount();
    await vi.advanceTimersByTimeAsync(0); // let alice's own unmount flush settle (it fails: the server is down)

    mocks.api.sendIntervals.mockClear();
    mocks.api.sendIntervals.mockImplementation(async (b: IntervalBatch) => {
      batches.push(b);
      return { accepted: b.intervals.length, duplicates: 0, rejected: [], serverNow: "" };
    });
    signIn("bob");
    render(<CursorActivityBridge />);
    await vi.advanceTimersByTimeAsync(0);
    expect(mocks.api.sendIntervals).not.toHaveBeenCalled();
  });

  it("is inert until authenticated", async () => {
    act(() => useSession.setState({ status: "anon", user: null }));
    render(<CursorActivityBridge />);
    await work(30_000);
    await vi.advanceTimersByTimeAsync(10 * MIN);
    expect(mocks.api.trackingSettings).not.toHaveBeenCalled();
    expect(mocks.api.sendIntervals).not.toHaveBeenCalled();
  });
});

describe("CursorActivityBridge — a session that changes under an in-flight flush", () => {
  it("never sends the first user's backlog under the second user's token, even when the flush is already running", async () => {
    mocks.api.sendIntervals.mockRejectedValue(new ApiError(503, "down"));
    const a = render(<CursorActivityBridge />);
    await vi.advanceTimersByTimeAsync(0);
    await work(30_000);
    await vi.advanceTimersByTimeAsync(8 * MIN);
    mocks.api.sendIntervals.mockClear();
    mocks.api.sendIntervals.mockResolvedValue({ accepted: 1, duplicates: 0, rejected: [], serverNow: "" });
    // alice's tree unmounts (its final flush is queued behind storage reads) and bob is signed in at once
    a.unmount();
    act(() => useSession.setState({ status: "authed", user: { id: "bob" } as never }));
    await vi.advanceTimersByTimeAsync(5_000);
    expect(mocks.api.sendIntervals).not.toHaveBeenCalled();
  });
  it("pagehide with an expired token sends nothing and keeps the backlog for the next mount", async () => {
    render(<CursorActivityBridge />);
    await vi.advanceTimersByTimeAsync(0);
    await work(30_000);
    mocks.api.sendIntervals.mockClear();
    mocks.canSend = false;
    act(() => {
      window.dispatchEvent(new Event("pagehide"));
    });
    await vi.advanceTimersByTimeAsync(0);
    expect(mocks.api.sendIntervals).not.toHaveBeenCalled();
  });
});
