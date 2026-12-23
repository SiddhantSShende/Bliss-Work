import { act, cleanup, fireEvent, render } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useSession } from "../store/session";
import type { FlushPayload } from "./telemetryQueue";

const mocks = vi.hoisted(() => ({
  /** Awaited inside the readiness gate, so a test can hold a flush open mid-flight. */
  gate: Promise.resolve() as Promise<void>,
  /** What `canSendAuthedNow` answers: false = the token is expired / session dead. */
  canSend: true,
  api: { sendBeacon: vi.fn(), trackingSettings: vi.fn() },
  config: { authBase: "", persistToken: () => {}, getRefreshToken: () => null } as {
    authBase: string;
    persistToken: () => void;
    getRefreshToken: () => string | null;
    osActivityTracking?: boolean;
    drainActivitySpans?: (final?: boolean) => Promise<unknown>;
    setActivityCapture?: (enabled: boolean) => Promise<void>;
  },
}));

vi.mock("./runtime", () => ({ useRuntime: () => ({ api: mocks.api, config: mocks.config }) }));
vi.mock("./refresh", () => ({
  canSendAuthedNow: () => mocks.canSend,
  ensureFreshSession: async () => {
    await mocks.gate;
    return true;
  },
}));
vi.mock("./telemetrySession", () => ({
  getSessionId: () => "s1",
  setSessionId: vi.fn(),
  endSession: vi.fn(),
  installTelemetrySession: () => () => {},
  onSessionIdChange: () => () => {},
}));

import { TelemetryBridge, endTelemetrySession } from "./telemetry";

const MIN = 60_000;
let payloads: FlushPayload[];

function mount() {
  return render(
    <MemoryRouter initialEntries={["/app/tasks"]}>
      <TelemetryBridge />
    </MemoryRouter>,
  );
}

const sum = (key: "activeMs" | "idleMs") => payloads.reduce((n, p) => n + p[key], 0);
const actions = () => payloads.flatMap((p) => p.events.map((e) => e.action));

function setVisibility(state: "hidden" | "visible") {
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => state });
  document.dispatchEvent(new Event("visibilitychange"));
}

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(new Date("2026-09-21T09:00:00Z"));
  payloads = [];
  mocks.api.sendBeacon.mockReset();
  mocks.api.sendBeacon.mockImplementation(async (p: FlushPayload) => {
    payloads.push(p);
    return { sessionId: "s1", accepted: p.events.length };
  });
  mocks.gate = Promise.resolve();
  mocks.canSend = true;
  mocks.config.osActivityTracking = undefined;
  mocks.config.drainActivitySpans = undefined;
  mocks.config.setActivityCapture = undefined;
  mocks.api.trackingSettings.mockReset();
  mocks.api.trackingSettings.mockResolvedValue({ enabled: true, idleThresholdSeconds: 300 });
  setVisibility("visible");
  useSession.setState({ status: "authed" });
});

afterEach(() => {
  // Unmount WHILE the fake clock is still installed. The bridge's teardown banks the time since its last accrual and flushes; if
  // that ran after useRealTimers() (RTL's own auto-cleanup is registered earlier, so it runs later), Date.now() would jump from the
  // fake September clock to the real one and the bridge would bank ~75 days (6.47e9 ms) of "active" time at every unmount. The 24 h
  // split then fed that out as ~128 pieces of ≈50.5 M ms into the NEXT test's payload list.
  cleanup();
  vi.useRealTimers();
  useSession.setState({ status: "loading" });
});

describe("TelemetryBridge — web (renderer measures idle itself, unchanged)", () => {
  it("accrues active time while there is input and none as idle", async () => {
    mount();
    for (let i = 0; i < 4; i++) {
      await vi.advanceTimersByTimeAsync(30_000);
      fireEvent.pointerDown(window);
    }
    await vi.advanceTimersByTimeAsync(MIN);
    expect(sum("activeMs")).toBeGreaterThan(2 * MIN);
    expect(sum("idleMs")).toBe(0);
    expect(actions()).not.toContain("idle.start");
  });

  it("declares idle after five quiet minutes: idle.start is emitted and idle time accrues", async () => {
    mount();
    await vi.advanceTimersByTimeAsync(8 * MIN);
    expect(actions()).toContain("idle.start");
    expect(sum("idleMs")).toBeGreaterThan(2 * MIN);
    expect(sum("activeMs")).toBeGreaterThan(4 * MIN);
  });

  it("emits section and focus/blur events too — the same set desktop keeps", async () => {
    mount();
    await vi.advanceTimersByTimeAsync(0);
    act(() => setVisibility("hidden"));
    await vi.advanceTimersByTimeAsync(MIN);
    act(() => setVisibility("visible"));
    await vi.advanceTimersByTimeAsync(MIN);
    expect(actions()).toEqual(expect.arrayContaining(["route.enter", "blur", "focus"]));
  });

  it("emits idle.end when input returns", async () => {
    mount();
    await vi.advanceTimersByTimeAsync(8 * MIN);
    fireEvent.pointerDown(window);
    await vi.advanceTimersByTimeAsync(MIN);
    expect(actions()).toContain("idle.end");
  });

  it("never sends an empty beacon (no keepalive): a quiet, hidden-free session is always accruing instead", async () => {
    mount();
    await vi.advanceTimersByTimeAsync(2 * MIN);
    expect(payloads.length).toBeGreaterThan(0);
    expect(payloads.every((p) => p.activeMs > 0 || p.idleMs > 0 || p.events.length > 0)).toBe(true);
  });
});

describe("TelemetryBridge — beacon cadence follows tab visibility", () => {
  /** When each beacon left, on the fake clock. */
  function stampBeacons(): number[] {
    const at: number[] = [];
    mocks.api.sendBeacon.mockImplementation(async (p: FlushPayload) => {
      payloads.push(p);
      at.push(Date.now());
      return { sessionId: "s1", accepted: p.events.length };
    });
    return at;
  }

  it("a visible tab beacons every ~30 s (unchanged)", async () => {
    const at = stampBeacons();
    mount();
    await vi.advanceTimersByTimeAsync(10 * MIN);
    expect(at.length).toBeGreaterThanOrEqual(18);
    expect(at.length).toBeLessThanOrEqual(24);
  });

  it("a hidden tab beacons ~every 90 s, not every 30 s — and never goes quiet for the server's 180 s session timeout", async () => {
    const at = stampBeacons();
    mount();
    await vi.advanceTimersByTimeAsync(5_000);
    act(() => setVisibility("hidden"));
    await vi.advanceTimersByTimeAsync(5_000); // the flush-on-hide settles
    at.length = 0;

    await vi.advanceTimersByTimeAsync(30 * MIN);

    // 30 min / 90 s = 20. At the old 30 s cadence this was ~60 (and the heartbeat timer added nothing).
    expect(at.length).toBeGreaterThanOrEqual(18);
    expect(at.length).toBeLessThanOrEqual(24);
    const gaps = at.slice(1).map((t, i) => t - at[i]!);
    expect(Math.max(...gaps)).toBeLessThanOrEqual(120_000); // telemetry-svc closes a session after 180 s of silence
    expect(Math.min(...gaps)).toBeGreaterThanOrEqual(60_000); // and the two timers (flush + heartbeat) do not double up
  });

  it("a tab that STARTS hidden (opened in the background) beacons at the hidden cadence from the first tick", async () => {
    const at = stampBeacons();
    setVisibility("hidden");
    mount();
    at.length = 0;
    await vi.advanceTimersByTimeAsync(30 * MIN);
    expect(at.length).toBeLessThanOrEqual(24);
    expect(at.length).toBeGreaterThanOrEqual(18);
    const gaps = at.slice(1).map((t, i) => t - at[i]!);
    expect(Math.min(...gaps)).toBeGreaterThanOrEqual(60_000);
  });

  it("returning to the tab restores the 30 s cadence", async () => {
    const at = stampBeacons();
    mount();
    act(() => setVisibility("hidden"));
    await vi.advanceTimersByTimeAsync(10 * MIN);
    act(() => setVisibility("visible"));
    await vi.advanceTimersByTimeAsync(5_000);
    at.length = 0;
    await vi.advanceTimersByTimeAsync(10 * MIN);
    expect(at.length).toBeGreaterThanOrEqual(18);
  });
});

describe("TelemetryBridge — desktop with OS-level activity tracking", () => {
  beforeEach(() => {
    mocks.config.osActivityTracking = true;
  });

  it("accrues no active or idle time of its own, however long the window sits quiet", async () => {
    mount();
    await vi.advanceTimersByTimeAsync(20 * MIN);
    expect(sum("activeMs")).toBe(0);
    expect(sum("idleMs")).toBe(0);
  });

  it("accrues none even with in-window input", async () => {
    mount();
    for (let i = 0; i < 6; i++) {
      await vi.advanceTimersByTimeAsync(MIN);
      fireEvent.pointerDown(window);
      fireEvent.keyDown(window);
    }
    expect(sum("activeMs")).toBe(0);
    expect(sum("idleMs")).toBe(0);
  });

  it("emits no idle.start / idle.end of its own", async () => {
    mount();
    await vi.advanceTimersByTimeAsync(20 * MIN);
    fireEvent.pointerDown(window);
    await vi.advanceTimersByTimeAsync(MIN);
    expect(actions().filter((a) => a.startsWith("idle."))).toEqual([]);
  });

  it("registers no input listeners and no idle timer", () => {
    const add = vi.spyOn(window, "addEventListener");
    const { unmount } = mount();
    const inputEvents = ["pointerdown", "keydown", "wheel", "touchstart", "scroll"];
    expect(add.mock.calls.filter(([type]) => inputEvents.includes(type)).length).toBe(0);
    // flush + heartbeat only; the 30s idle poll is not started.
    expect(vi.getTimerCount()).toBe(2);
    unmount();
    expect(vi.getTimerCount()).toBe(0);
    add.mockRestore();
  });

  it("still asserts presence with empty keepalive beacons, so the session is not swept", async () => {
    mount();
    await vi.advanceTimersByTimeAsync(5 * MIN);
    const empty = payloads.filter((p) => !p.events.length && p.activeMs === 0 && p.idleMs === 0);
    expect(empty.length).toBeGreaterThanOrEqual(4);
    // Never a longer silence than the server's three-minute timeout.
    expect(payloads.length).toBeGreaterThanOrEqual(5 * 2 - 1);
  });

  it("keeps the non-accounting events: section enter and window focus/blur", async () => {
    mount();
    await vi.advanceTimersByTimeAsync(0);
    act(() => setVisibility("hidden"));
    await vi.advanceTimersByTimeAsync(MIN);
    act(() => setVisibility("visible"));
    await vi.advanceTimersByTimeAsync(MIN);
    expect(actions()).toEqual(expect.arrayContaining(["route.enter", "blur", "focus"]));
  });
});

// ── Desktop: main-process spans become the active/idle accounting ───────────
const BASE = Date.UTC(2026, 0, 5, 10, 0, 0);
const at = (min: number) => BASE + min * MIN;
const app = (name: string, from: number, to: number) => ({
  kind: "app", name, startedAt: at(from), endedAt: at(to), durationMs: (to - from) * MIN,
});
const idleSpan = (from: number, to: number) => ({
  kind: "idle", startedAt: at(from), endedAt: at(to), durationMs: (to - from) * MIN,
});

/** A drain that hands out `batches` one per call, then nothing — as main's outbox does. */
function drainOf(...batches: unknown[][]) {
  const queue = [...batches];
  const fn = vi.fn(async () => queue.shift() ?? []);
  mocks.config.drainActivitySpans = fn;
  return fn;
}
const events = (action: string) => payloads.flatMap((p) => p.events).filter((e) => e.action === action);

describe("TelemetryBridge — desktop: main-process spans are the accounting", () => {
  beforeEach(() => {
    mocks.config.osActivityTracking = true;
  });

  it("A+B+E. app → idle → app arrive as events and as exactly the right active/idle totals", async () => {
    drainOf([app("chrome.exe", 0, 20), idleSpan(20, 40), app("chrome.exe", 40, 50)]);
    mount();
    await vi.advanceTimersByTimeAsync(MIN);
    expect(sum("activeMs")).toBe(30 * MIN);
    expect(sum("idleMs")).toBe(20 * MIN);
    expect(events("app.focus").map((e) => [e.targetId, e.durationMs])).toEqual([
      ["chrome.exe", 20 * MIN],
      ["chrome.exe", 10 * MIN],
    ]);
    expect(events("os.idle")).toHaveLength(1);
  });

  it("D. an app switch produces two correct app events, in order", async () => {
    drainOf([app("chrome.exe", 0, 30), app("Code.exe", 30, 45)]);
    mount();
    await vi.advanceTimersByTimeAsync(MIN);
    expect(events("app.focus").map((e) => [e.targetId, e.occurredAt])).toEqual([
      ["chrome.exe", new Date(at(0)).toISOString()],
      ["Code.exe", new Date(at(30)).toISOString()],
    ]);
  });

  it("collects whatever main finished before the window was ready, as soon as it mounts", async () => {
    const drain = drainOf([app("chrome.exe", 0, 10)]);
    mount();
    await vi.advanceTimersByTimeAsync(0);
    expect(drain).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(30_000);
    expect(sum("activeMs")).toBe(10 * MIN);
  });

  it("F+J. spans are counted once however many keepalive beacons follow, and keepalives add no time", async () => {
    drainOf([app("chrome.exe", 0, 20), idleSpan(20, 40)]);
    mount();
    await vi.advanceTimersByTimeAsync(10 * MIN); // ~20 beacons, almost all empty keepalives
    expect(payloads.length).toBeGreaterThan(10);
    expect(sum("activeMs")).toBe(20 * MIN);
    expect(sum("idleMs")).toBe(20 * MIN);
    expect(events("app.focus")).toHaveLength(1);
    expect(events("os.idle")).toHaveLength(1);
    expect(payloads.filter((p) => !p.events.length).every((p) => p.activeMs === 0 && p.idleMs === 0)).toBe(true);
  });

  it("does not also accrue the renderer's own time while spans arrive", async () => {
    drainOf([app("chrome.exe", 0, 5)]);
    mount();
    for (let i = 0; i < 4; i++) {
      await vi.advanceTimersByTimeAsync(MIN);
      fireEvent.pointerDown(window);
    }
    expect(sum("activeMs")).toBe(5 * MIN);
    expect(sum("idleMs")).toBe(0);
  });

  it("H. a collection that lands while the old user's goodbye is still being sent is discarded", async () => {
    let release: (v: unknown) => void = () => {};
    mocks.config.drainActivitySpans = vi.fn(() => new Promise((r) => (release = r)));
    await vi.advanceTimersByTimeAsync(0);
    const view = mount();
    await vi.advanceTimersByTimeAsync(0);
    // Hold the goodbye flush open at its readiness gate, then let the collection land inside that window.
    let openGate: () => void = () => {};
    mocks.gate = new Promise<void>((r) => (openGate = r));
    view.unmount(); // sign-out
    release([app("chrome.exe", 0, 30)]);
    await vi.advanceTimersByTimeAsync(0);
    openGate();
    await vi.advanceTimersByTimeAsync(5 * MIN);
    expect(events("app.focus")).toEqual([]);
    expect(sum("activeMs")).toBe(0);
  });

  it("H. the next sign-in starts from a clean queue: the previous user's spans are not re-sent", async () => {
    drainOf([app("chrome.exe", 0, 30)]);
    const first = mount();
    await vi.advanceTimersByTimeAsync(MIN);
    first.unmount();
    payloads.length = 0;

    drainOf(); // main's outbox handed the new user nothing
    mount();
    await vi.advanceTimersByTimeAsync(5 * MIN);
    expect(sum("activeMs")).toBe(0);
    expect(events("app.focus")).toEqual([]);
  });

  it("I. a failing collection (window reloading, host busy) does not break telemetry, and recovers", async () => {
    let calls = 0;
    mocks.config.drainActivitySpans = vi.fn(async () => {
      if (++calls <= 2) throw new Error("no handler");
      return calls === 3 ? [app("chrome.exe", 0, 10)] : []; // main hands each span over once
    });
    mount();
    await vi.advanceTimersByTimeAsync(3 * MIN);
    expect(sum("activeMs")).toBe(10 * MIN);
    expect(payloads.length).toBeGreaterThan(0); // presence carried on throughout
  });

  it("sign-out takes the spans main has already finished before closing the session", async () => {
    drainOf([app("chrome.exe", 0, 10)]);
    mount();
    await vi.advanceTimersByTimeAsync(0);
    payloads.length = 0;
    drainOf([idleSpan(10, 20)]);
    await endTelemetrySession();
    const goodbye = payloads.at(-1)!;
    expect(goodbye.ended).toBe(true);
    expect(goodbye.idleMs).toBe(10 * MIN);
  });

  it("without a drain function it still runs (presence only), and never throws", async () => {
    mocks.config.drainActivitySpans = undefined;
    mount();
    await vi.advanceTimersByTimeAsync(2 * MIN);
    expect(sum("activeMs")).toBe(0);
    expect(payloads.length).toBeGreaterThan(0);
  });
});

describe("TelemetryBridge — desktop: the workspace tracking switch governs OS capture", () => {
  beforeEach(() => {
    mocks.config.osActivityTracking = true;
  });
  const capture = () => {
    const fn = vi.fn(async (_enabled: boolean) => {});
    mocks.config.setActivityCapture = fn;
    return fn;
  };

  it("switch OFF: tells the host to stop sampling, and discards what it still held — nothing is uploaded", async () => {
    mocks.api.trackingSettings.mockResolvedValue({ enabled: false, idleThresholdSeconds: 300 });
    const setCapture = capture();
    const drain = drainOf([app("chrome.exe", 0, 10), idleSpan(10, 20)]);
    mount();
    await vi.advanceTimersByTimeAsync(MIN);
    expect(setCapture).toHaveBeenCalledWith(false);
    expect(drain).toHaveBeenCalled(); // the host's outbox is still emptied...
    expect(events("app.focus")).toHaveLength(0); // ...but nothing reaches a beacon
    expect(events("os.idle")).toHaveLength(0);
    expect(sum("activeMs") + sum("idleMs")).toBe(0);
  });

  it("switch ON: tells the host to run (it may still hold a previous workspace's OFF) and uploads as before", async () => {
    const setCapture = capture();
    drainOf([app("chrome.exe", 0, 10)]);
    mount();
    await vi.advanceTimersByTimeAsync(MIN);
    expect(setCapture).toHaveBeenCalledTimes(1);
    expect(setCapture).toHaveBeenCalledWith(true);
    expect(events("app.focus")).toHaveLength(1);
  });

  it("holds finished spans back until the switch has been read once (nothing is sent that may have to be discarded)", async () => {
    let release!: (v: unknown) => void;
    mocks.api.trackingSettings.mockReturnValue(new Promise((r) => (release = r)));
    capture();
    const drain = drainOf([app("chrome.exe", 0, 10)]);
    mount();
    await vi.advanceTimersByTimeAsync(MIN);
    expect(drain).not.toHaveBeenCalled();
    release({ enabled: false, idleThresholdSeconds: 300 });
    await vi.advanceTimersByTimeAsync(MIN);
    expect(events("app.focus")).toHaveLength(0);
  });

  it("an unreachable server keeps measuring (fail-open, like the cursor engine) and does not tell the host to stop", async () => {
    mocks.api.trackingSettings.mockRejectedValue(new Error("offline"));
    const setCapture = capture();
    drainOf([app("chrome.exe", 0, 10)]);
    mount();
    await vi.advanceTimersByTimeAsync(MIN);
    expect(setCapture).not.toHaveBeenCalled();
    expect(events("app.focus")).toHaveLength(1);
  });

  it("an admin switching it off later stops capture at the next re-read, and switching it back on resumes it", async () => {
    const setCapture = capture();
    drainOf();
    mount();
    await vi.advanceTimersByTimeAsync(MIN);
    mocks.api.trackingSettings.mockResolvedValue({ enabled: false, idleThresholdSeconds: 300 });
    await vi.advanceTimersByTimeAsync(5 * MIN);
    expect(setCapture).toHaveBeenLastCalledWith(false);
    mocks.api.trackingSettings.mockResolvedValue({ enabled: true, idleThresholdSeconds: 300 });
    await vi.advanceTimersByTimeAsync(5 * MIN);
    expect(setCapture).toHaveBeenLastCalledWith(true);
  });

  it("the periodic drain does NOT ask the host to stop its tracker; only the sign-out drain does", async () => {
    const drain = drainOf();
    mount();
    await vi.advanceTimersByTimeAsync(2 * MIN);
    expect(drain.mock.calls.length).toBeGreaterThan(1);
    for (const call of drain.mock.calls) expect((call as unknown[])[0] ?? false).toBe(false);
    await endTelemetrySession();
    expect((drain.mock.calls.at(-1) as unknown[])[0]).toBe(true);
  });
});

describe("TelemetryBridge — G. web is untouched by the span path", () => {
  it("never collects spans, even if a host offered the function, and keeps its own accounting", async () => {
    const drain = drainOf([app("chrome.exe", 0, 30)]);
    mocks.config.osActivityTracking = undefined;
    mount();
    await vi.advanceTimersByTimeAsync(8 * MIN);
    expect(drain).not.toHaveBeenCalled();
    expect(events("app.focus")).toEqual([]);
    expect(actions()).toContain("idle.start");
    expect(sum("activeMs")).toBeGreaterThan(4 * MIN);
    expect(sum("activeMs")).toBeLessThan(30 * MIN);
  });
});

describe("TelemetryBridge — pagehide goodbye", () => {
  it("sends the closing beacon while the token is live", async () => {
    mount();
    await vi.advanceTimersByTimeAsync(0);
    act(() => {
      window.dispatchEvent(new Event("pagehide"));
    });
    await vi.advanceTimersByTimeAsync(0);
    expect(payloads.some((p) => p.ended)).toBe(true);
  });

  it("does not fire a request that is certain to 401 when the token has expired", async () => {
    mount();
    await vi.advanceTimersByTimeAsync(0);
    mocks.api.sendBeacon.mockClear();
    mocks.canSend = false;
    act(() => {
      window.dispatchEvent(new Event("pagehide"));
    });
    await vi.advanceTimersByTimeAsync(0);
    expect(mocks.api.sendBeacon).not.toHaveBeenCalled();
  });
});
