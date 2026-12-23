import { beforeEach, describe, expect, it, vi } from "vitest";

type Handler = (e: unknown, ...args: unknown[]) => unknown;
const h = vi.hoisted(() => ({ on: new Map<string, Handler>(), handle: new Map<string, Handler>() }));

vi.mock("electron", () => ({
  ipcMain: {
    on: (ch: string, fn: Handler) => void h.on.set(ch, fn),
    handle: (ch: string, fn: Handler) => void h.handle.set(ch, fn),
  },
}));
vi.mock("./notifier", () => ({ userIdFromToken: (t: string | null) => (t ? t.replace(/^tok-/, "") : null) }));
vi.mock("./session-token", () => ({ getRefreshToken: vi.fn(), setRefreshToken: vi.fn(), clearRefreshToken: vi.fn() }));
vi.mock("./cache", () => ({ setTasks: vi.fn() }));
vi.mock("./ws-supervisor", () => ({ postToWsProcess: vi.fn() }));

import { createActivityOutbox } from "./activity-outbox";
import { registerAuthIpc } from "./ipc-auth";
import type { ActivityTracker } from "./activity-tracker";

const MAIN = { sender: "main" };
const OTHER = { sender: "sticky" };

function setup() {
  h.on.clear();
  h.handle.clear();
  let running = false;
  const start = vi.fn(() => void (running = true));
  const stop = vi.fn(() => void (running = false));
  const tracker: ActivityTracker = {
    get running() {
      return running;
    },
    async tick() {},
    start,
    stop,
  };
  let session: string | null = null;
  registerAuthIpc({
    fromMainWindow: (e) => (e as unknown as { sender: string }).sender === "main",
    activityOutbox: createActivityOutbox(),
    activityTracker: tracker,
    osInput: null,
    getSessionUserId: () => session,
    setSessionUserId: (id) => void (session = id),
    setActivityOwner: vi.fn(),
    sticky: { prunePinned: vi.fn(), setTasks: vi.fn() } as never,
    chatSticky: { pinnedIds: () => [], unpin: vi.fn() } as never,
    updateTray: vi.fn(),
  });
  return {
    start,
    stop,
    running: () => running,
    token: (e: unknown, t: string | null) => h.on.get("auth:token")!(e, t),
    drain: (e: unknown, ...a: unknown[]) => h.handle.get("activity:drain")!(e, ...a),
    capture: (e: unknown, ...a: unknown[]) => h.handle.get("activity:capture")!(e, ...a),
  };
}

describe("desktop foreground/idle capture and the workspace switch (activity:capture)", () => {
  beforeEach(() => vi.clearAllMocks());

  it("is registered", () => {
    setup();
    expect(h.handle.has("activity:capture")).toBe(true);
  });

  it("the periodic drain leaves the tracker running; only the final (sign-out) drain stops it", () => {
    const s = setup();
    s.token(MAIN, "tok-u1");
    expect(s.running()).toBe(true);
    s.stop.mockClear(); // signing in itself stops-then-starts (closes any previous user's span)
    s.drain(MAIN); // periodic, as the renderer's 30 s timer calls it
    s.drain(MAIN, false);
    expect(s.stop).not.toHaveBeenCalled();
    expect(s.running()).toBe(true);
    s.drain(MAIN, true); // sign-out
    expect(s.stop).toHaveBeenCalledTimes(1);
  });

  it("switch OFF stops sampling now, and a token refresh does NOT restart it", () => {
    const s = setup();
    s.token(MAIN, "tok-u1");
    s.capture(MAIN, false);
    expect(s.running()).toBe(false);
    s.token(MAIN, "tok-u1"); // refresh of the same user's token
    s.token(MAIN, "tok-u1");
    expect(s.running()).toBe(false);
  });

  it("switch back ON resumes for the signed-in user, and does nothing when nobody is signed in", () => {
    const s = setup();
    s.capture(MAIN, true);
    expect(s.start).not.toHaveBeenCalled(); // no session: nothing to track
    s.token(MAIN, "tok-u1");
    s.capture(MAIN, false);
    s.capture(MAIN, true);
    expect(s.running()).toBe(true);
  });

  it("a workspace that is OFF stays off for the next sign-in until the renderer reads the new workspace's setting", () => {
    const s = setup();
    s.token(MAIN, "tok-u1");
    s.capture(MAIN, false);
    s.token(MAIN, null);
    s.token(MAIN, "tok-u2");
    expect(s.running()).toBe(false);
    s.capture(MAIN, true); // the renderer found the second workspace has tracking ON
    expect(s.running()).toBe(true);
  });

  it("only the main window can change it, and only with a boolean", () => {
    const s = setup();
    s.token(MAIN, "tok-u1");
    s.capture(OTHER, false);
    s.capture(MAIN, "false" as unknown as boolean);
    s.capture(MAIN, undefined);
    expect(s.running()).toBe(true);
    expect(s.drain(OTHER)).toEqual([]);
  });
});
