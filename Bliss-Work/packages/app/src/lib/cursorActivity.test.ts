import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { WireInterval } from "@taskboard/shared";
import { CursorActivity, DOM_TICK_MS, OS_TICK_MS } from "./cursorActivity";
import { IntervalOutbox, MemoryBackend } from "./intervalOutbox";

const T0 = Date.parse("2026-11-05T09:00:00Z");
const MIN = 60_000;

let outbox: IntervalOutbox;
let focus: ReturnType<typeof vi.spyOn>;

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(T0);
  outbox = new IntervalOutbox(async () => new MemoryBackend());
  void outbox.attach("alice");
  focus = vi.spyOn(document, "hasFocus").mockReturnValue(true);
});
afterEach(() => {
  focus.mockRestore();
  vi.useRealTimers();
});

const out = (): Promise<WireInterval[]> => outbox.peek(1000);
const states = async () => (await out()).map((i) => i.state);
const advance = (ms: number) => vi.advanceTimersByTimeAsync(ms);
const key = () => window.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true }));
/** Sustained typing: a lone input is a zero-length ACTIVE span, because ACTIVE ends at the last input. */
async function type(ms: number) {
  for (let t = 0; t < ms; t += 2_000) {
    key();
    await advance(2_000);
  }
}

describe("CursorActivity — window events (web)", () => {
  it("closes ACTIVE at the last input, not when idleness was noticed", async () => {
    const a = new CursorActivity({ outbox, config: {} });
    a.start();
    for (let i = 0; i < 4; i++) {
      key();
      await advance(30_000);
    }
    const lastInput = Date.now() - 30_000;
    await advance(8 * MIN); // well past the 5 min threshold
    a.stop();

    const active = (await out()).find((i) => i.state === "ACTIVE")!;
    expect(active).toBeDefined();
    expect(Date.parse(active.endedAt)).toBe(lastInput);
    expect(active.evidence).toContain("key");
    expect((await states())).toContain("IDLE");
  });

  it("ignores pointer jitter and counts a real movement", async () => {
    const a = new CursorActivity({ outbox, config: {} });
    a.start();
    // A sensor oscillating ±1 px a thousand times goes nowhere.
    for (let i = 0; i < 1000; i++) {
      window.dispatchEvent(Object.assign(new Event("pointermove"), { movementX: i % 2 ? 1 : -1, movementY: 0 }));
    }
    await advance(DOM_TICK_MS);
    expect((await states())).not.toContain("ACTIVE");

    for (let i = 0; i < 20; i++) {
      window.dispatchEvent(Object.assign(new Event("pointermove"), { movementX: 80, movementY: 0 }));
      await advance(1_000);
    }
    a.stop();
    expect((await states())).toContain("ACTIVE");
    expect((await out()).find((i) => i.state === "ACTIVE")!.evidence).toContain("pointer");
  });

  it("never reads which key was pressed", async () => {
    const a = new CursorActivity({ outbox, config: {} });
    a.start();
    const ev = new KeyboardEvent("keydown", { key: "p" });
    for (const prop of ["key", "code", "keyCode", "which", "charCode"]) {
      Object.defineProperty(ev, prop, { get: () => { throw new Error(`read ${prop}`); } });
    }
    expect(() => window.dispatchEvent(ev)).not.toThrow();
    for (let i = 0; i < 10; i++) {
      window.dispatchEvent(Object.defineProperties(new KeyboardEvent("keydown", { key: "p" }), Object.fromEntries(
        ["key", "code", "keyCode", "which", "charCode"].map((p) => [p, { get: () => { throw new Error(`read ${p}`); } }]),
      )));
      await advance(2_000);
    }
    a.stop();
    expect((await states())).toContain("ACTIVE");
    // The record carries a token for the KIND of input and no more.
    expect(JSON.stringify((await out()))).not.toMatch(/"p"/);
  });

  it("says nothing while the window cannot see input, instead of claiming idle", async () => {
    focus.mockReturnValue(false);
    const a = new CursorActivity({ outbox, config: {} });
    a.start(); // starts unfocused
    await advance(20 * MIN);
    a.stop();
    expect((await states())).not.toContain("IDLE");
    expect((await states())).not.toContain("ACTIVE");
  });

  it("stops observing on blur and resumes on focus", async () => {
    const a = new CursorActivity({ outbox, config: {} });
    a.start();
    await type(MIN);
    focus.mockReturnValue(false);
    window.dispatchEvent(new Event("blur"));
    await advance(20 * MIN);
    focus.mockReturnValue(true);
    window.dispatchEvent(new Event("focus"));
    await type(MIN);
    a.stop();
    const active = (await out()).filter((i) => i.state === "ACTIVE");
    expect(active.length).toBeGreaterThanOrEqual(2);
    expect((await out()).some((i) => i.state === "IDLE" && Date.parse(i.endedAt) - Date.parse(i.startedAt) > 10 * MIN)).toBe(false);
  });

  it("has no way to claim a meeting: a device cannot tell a call from a quiet desk, the server's call roster can", async () => {
    const a = new CursorActivity({ outbox, config: {} });
    expect((a as unknown as { setMeeting?: unknown }).setMeeting).toBeUndefined();
    a.start();
    await type(30_000);
    await advance(12 * MIN); // sitting through a call with no input
    a.stop();
    expect((await states())).toContain("IDLE");
    expect((await states())).not.toContain("MEETING");
    expect((await out()).flatMap((i) => i.evidence)).not.toContain("meeting");
  });

  it("honours the org's idle threshold", async () => {
    const a = new CursorActivity({ outbox, config: {} });
    a.reconfigure({ idleThresholdMs: 60_000 });
    a.start();
    key();
    await advance(4 * MIN);
    a.stop();
    expect((await states())).toContain("IDLE"); // 5 min default would still be ACTIVE-pending
    const idle = (await out()).find((i) => i.state === "IDLE")!;
    expect(Date.parse(idle.startedAt)).toBe(T0);
  });

  it("removes every listener and timer when stopped", async () => {
    const add = vi.spyOn(window, "addEventListener");
    const remove = vi.spyOn(window, "removeEventListener");
    const a = new CursorActivity({ outbox, config: {} });
    a.start();
    a.stop();
    expect(remove.mock.calls.map((c) => c[0]).sort()).toEqual(add.mock.calls.map((c) => c[0]).sort());
    expect(vi.getTimerCount()).toBe(0);
    key();
    await advance(DOM_TICK_MS);
    expect((await out()).filter((i) => i.state === "ACTIVE")).toHaveLength(0);
    add.mockRestore();
    remove.mockRestore();
  });
});

describe("CursorActivity — OS counter (desktop)", () => {
  const sample = (idleSeconds: number, over: Record<string, unknown> = {}) => ({
    idleSeconds, locked: false, signals: [], ...over,
  });

  it("sees input in other applications and goes IDLE at the OS's own last-input time", async () => {
    let idleSince = 0; // minutes of OS idleness
    const read = vi.fn(async () => sample(idleSince * 60));
    const a = new CursorActivity({ outbox, config: {}, readOsInput: read });
    a.start();
    await advance(10 * OS_TICK_MS); // ~100 s of the person working elsewhere: window sees nothing
    const lastInput = Date.now();
    idleSince = 0.2;
    for (let i = 0; i < 40; i++) {
      idleSince = (Date.now() - lastInput) / 60_000 + 0.01;
      await advance(OS_TICK_MS);
    }
    a.stop();
    const active = (await out()).find((i) => i.state === "ACTIVE")!;
    expect(active.evidence).toContain("os_idle");
    expect(Math.abs(Date.parse(active.endedAt) - lastInput)).toBeLessThan(2 * OS_TICK_MS);
    const idle = (await out()).find((i) => i.state === "IDLE")!;
    expect(idle.evidence).toContain("os_idle");
  });

  it("does not listen to the window at all in this mode", async () => {
    const read = vi.fn(async () => sample(3600)); // idle for an hour
    const a = new CursorActivity({ outbox, config: {}, readOsInput: read });
    const add = vi.spyOn(window, "addEventListener");
    a.start();
    expect(add.mock.calls.filter((c) => ["keydown", "pointermove", "wheel"].includes(c[0] as string))).toHaveLength(0);
    key();
    await advance(OS_TICK_MS * 3);
    a.stop();
    expect((await states())).not.toContain("ACTIVE");
    add.mockRestore();
  });

  it("records a lock as AWAY(lock) and the unlock as the person's return", async () => {
    const world = { idle: 2, locked: false, signals: [] as { signal: string; at: number }[] };
    const read = vi.fn(async () => {
      const s = sample(world.idle, { locked: world.locked, signals: world.signals });
      world.signals = [];
      return s;
    });
    const a = new CursorActivity({ outbox, config: {}, readOsInput: read });
    a.start();
    await advance(OS_TICK_MS * 2);
    world.locked = true;
    world.signals = [{ signal: "lock-screen", at: Date.now() }];
    world.idle = 30;
    await advance(OS_TICK_MS * 6);
    world.locked = false;
    world.signals = [{ signal: "unlock-screen", at: Date.now() }];
    world.idle = 0;
    await advance(OS_TICK_MS * 2);
    a.stop();

    const away = (await out()).find((i) => i.state === "AWAY")!;
    expect(away.reason).toBe("lock");
    expect(Date.parse(away.endedAt) - Date.parse(away.startedAt)).toBeGreaterThanOrEqual(OS_TICK_MS * 5);
    const after = (await out()).filter((i) => i.state === "ACTIVE" && Date.parse(i.startedAt) >= Date.parse(away.endedAt));
    expect(after.length).toBeGreaterThan(0);
  });

  it("treats a lock that began before it was listening as a lock", async () => {
    const read = vi.fn(async () => sample(100, { locked: true }));
    const a = new CursorActivity({ outbox, config: {}, readOsInput: read });
    a.start();
    await advance(OS_TICK_MS * 4);
    a.stop();
    expect((await out()).some((i) => i.state === "AWAY" && i.reason === "lock")).toBe(true);
    expect((await states())).not.toContain("ACTIVE");
  });

  it("claims nothing while the counter cannot be read — silence is not idleness", async () => {
    let ok = true;
    const read = vi.fn(async () => {
      if (!ok) throw new Error("ipc down");
      return sample(1);
    });
    const a = new CursorActivity({ outbox, config: {}, readOsInput: read });
    a.start();
    await advance(OS_TICK_MS * 2);
    const lastGood = Date.now(); // the third poll (t=20 s) is the last one that can still read
    ok = false;
    await advance(20 * MIN);
    a.stop();
    expect((await out()).some((i) => i.state === "ACTIVE")).toBe(true);
    // Nothing is claimed after the counter went silent: every interval ends by the last good read.
    expect(Math.max(...(await out()).map((i) => Date.parse(i.endedAt)))).toBeLessThanOrEqual(lastGood + 1_000);
    expect((await out()).every((i) => i.state !== "IDLE" || Date.parse(i.endedAt) <= lastGood + 1_000)).toBe(true);
  });

  it("treats a malformed sample like a failed read", async () => {
    const read = vi.fn(async () => ({ idleSeconds: "soon", locked: false, signals: [] }));
    const a = new CursorActivity({ outbox, config: {}, readOsInput: read });
    a.start();
    await advance(20 * MIN);
    a.stop();
    expect((await out())).toHaveLength(0);
  });

  it("does not stack polls when a read is slow", async () => {
    let release!: () => void;
    const gate = new Promise<void>((r) => (release = r));
    const read = vi.fn(async () => {
      await gate;
      return sample(1);
    });
    const a = new CursorActivity({ outbox, config: {}, readOsInput: read });
    a.start();
    await advance(OS_TICK_MS * 5);
    expect(read).toHaveBeenCalledTimes(1);
    release();
    await advance(0);
    a.stop();
  });
});
