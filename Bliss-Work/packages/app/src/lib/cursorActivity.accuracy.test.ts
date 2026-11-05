/**
 * Phase 7 accuracy scenarios: scripted input with KNOWN durations through the real
 * CursorActivity controller, engine, outbox and uploader, on a fake clock.
 *
 * This is a simulation of input, not a device test: it proves the software
 * classifies a known script correctly, not that a real keyboard or OS behaves as
 * the script assumes. Each scenario asserts its own tolerance AND records the
 * intervals it produced; when P7_OUT is set they are written there as JSON so the
 * server-side validation (telemetry-svc tests/integration/test_validation_e2e.py)
 * can feed the very same intervals to the real service and compare dashboards.
 */
import { writeFileSync } from "node:fs";
import { afterAll, afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ApiError, type WireInterval } from "@taskboard/shared";
import { CursorActivity } from "./cursorActivity";
import { IntervalOutbox, MemoryBackend } from "./intervalOutbox";
import { IntervalUploader } from "./intervalUploader";

const S = 1000;
const TEN_MIN = 600 * S;
const TASK = "5f1c3b6e-2a77-4d5e-9d11-0c9f4c1a7e21";
// Yesterday 03:00 UTC: the whole script stays inside one UTC day and in the past.
const ANCHOR = (() => {
  const d = new Date();
  return Date.UTC(d.getUTCFullYear(), d.getUTCMonth(), d.getUTCDate() - 1, 3, 0, 0);
})();

type Expect = { active: number; idle: number; away: number; meeting: number; task: number };
interface Recorded { name: string; expected: Expect; devices: WireInterval[][]; note: string; stints?: { startMs: number; endMs: number }[] }
const recorded: Recorded[] = [];

let focus: ReturnType<typeof vi.spyOn>;
beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(ANCHOR);
  focus = vi.spyOn(document, "hasFocus").mockReturnValue(true);
});
afterEach(() => {
  focus.mockRestore();
  vi.useRealTimers();
});

const key = () => window.dispatchEvent(new KeyboardEvent("keydown"));
const move = () => window.dispatchEvent(Object.assign(new Event("pointermove"), { movementX: 40, movementY: 0 }));
const scroll = () => window.dispatchEvent(new Event("wheel"));

/** Advance `ms` in 1 s steps, calling `each` once per step. */
async function run(ms: number, each?: (second: number) => void) {
  for (let t = 0; t < ms; t += S) {
    each?.(t / S);
    await vi.advanceTimersByTimeAsync(S);
  }
}

function sum(devices: WireInterval[][]) {
  // What the SERVER would count for ONE device: durations by state; union across devices is its job.
  const out = { ACTIVE: 0, IDLE: 0, AWAY: 0, MEETING: 0, task: 0, FOCUS: 0 };
  for (const iv of devices[0]!) {
    const d = Date.parse(iv.endedAt) - Date.parse(iv.startedAt);
    out[iv.state] += d;
    if (iv.taskId && (iv.state === "ACTIVE" || iv.state === "FOCUS")) out.task += d;
  }
  return out;
}

function make(readOsInput?: () => Promise<unknown>) {
  const outbox = new IntervalOutbox(async () => new MemoryBackend());
  void outbox.attach("u");
  const a = new CursorActivity({ outbox, config: {}, readOsInput });
  return { outbox, a, all: () => outbox.peek(10_000) };
}

function record(name: string, expected: Expect, devices: WireInterval[][], note: string, stints?: Recorded["stints"]) {
  recorded.push({ name, expected, devices, note, stints });
}

describe("controlled scenarios (known durations, simulated input)", () => {
  it("10 minutes of keyboard activity", async () => {
    const { a, all } = make();
    a.start();
    await run(TEN_MIN, (s) => s % 2 === 0 && key());
    a.stop();
    const t = sum([(await all())]);
    record("keyboard_10min", { active: TEN_MIN, idle: 0, away: 0, meeting: 0, task: 0 }, [(await all())], "key every 2 s");
    expect(Math.abs(t.ACTIVE - TEN_MIN)).toBeLessThanOrEqual(3 * S);
    expect(t.IDLE).toBeLessThanOrEqual(3 * S);
    expect((await all()).flatMap((i) => i.evidence)).toContain("key");
  });

  it("10 minutes of mouse movement", async () => {
    const { a, all } = make();
    a.start();
    await run(TEN_MIN, () => move());
    a.stop();
    const t = sum([(await all())]);
    record("mouse_10min", { active: TEN_MIN, idle: 0, away: 0, meeting: 0, task: 0 }, [(await all())], "40 px move every 1 s");
    expect(Math.abs(t.ACTIVE - TEN_MIN)).toBeLessThanOrEqual(3 * S);
    expect((await all()).flatMap((i) => i.evidence)).toContain("pointer");
  });

  it("10 minutes of scrolling", async () => {
    const { a, all } = make();
    a.start();
    await run(TEN_MIN, () => scroll());
    a.stop();
    const t = sum([(await all())]);
    record("scroll_10min", { active: TEN_MIN, idle: 0, away: 0, meeting: 0, task: 0 }, [(await all())], "wheel every 1 s");
    expect(Math.abs(t.ACTIVE - TEN_MIN)).toBeLessThanOrEqual(3 * S);
  });

  it("10 minutes of inactivity is idle, not active", async () => {
    const { a, all } = make();
    a.start();
    await run(TEN_MIN);
    a.stop();
    const t = sum([(await all())]);
    record("inactivity_10min", { active: 0, idle: TEN_MIN, away: 0, meeting: 0, task: 0 }, [(await all())], "no input");
    expect(t.ACTIVE).toBe(0);
    expect(Math.abs(t.IDLE - TEN_MIN)).toBeLessThanOrEqual(S);
  });

  it("10 minutes in a meeting without interaction: the DEVICE reports idle; the server's call roster supplies the meeting", async () => {
    const { a, all } = make();
    a.start();
    await run(TEN_MIN); // the person is in a call and touches nothing
    a.stop();
    const t = sum([(await all())]);
    // What the server's roster would hold for this person: one stint covering exactly this window.
    const stint = { startMs: ANCHOR, endMs: ANCHOR + TEN_MIN };
    record("meeting_10min", { active: 0, idle: 0, away: 0, meeting: TEN_MIN, task: 0 }, [(await all())],
      "device sees only silence (IDLE); meeting time arrives as a server stint", [stint]);
    expect(t.ACTIVE).toBe(0);
    expect(t.MEETING).toBe(0); // a device never reports MEETING
    expect(Math.abs(t.IDLE - TEN_MIN)).toBeLessThanOrEqual(S);
  });

  it("10 minutes of explicit task focus is attributed to the task", async () => {
    const { a, all } = make();
    a.start();
    a.setTask(TASK);
    await run(TEN_MIN, (s) => s % 2 === 0 && key());
    a.stop();
    const t = sum([(await all())]);
    record("task_focus_10min", { active: TEN_MIN, idle: 0, away: 0, meeting: 0, task: TEN_MIN }, [(await all())], "setTask + typing");
    expect(Math.abs(t.task - TEN_MIN)).toBeLessThanOrEqual(3 * S);
  });

  it("10 minutes of device sleep (desktop OS counter) is AWAY(suspend)", async () => {
    const world = { idle: 1, locked: false, signals: [] as { signal: string; at: number }[] };
    const read = async () => {
      const s = { idleSeconds: world.idle, locked: world.locked, signals: world.signals };
      world.signals = [];
      return s;
    };
    const { a, all } = make(read);
    a.start();
    await run(30 * S); // working: OS says last input 1 s ago
    world.signals = [{ signal: "suspend", at: Date.now() }];
    await run(TEN_MIN, () => (world.idle += 1)); // the machine is asleep: counters keep growing
    world.signals = [{ signal: "resume", at: Date.now() }];
    world.idle = 700;
    await run(10 * S);
    a.stop();
    const t = sum([(await all())]);
    record("sleep_10min_desktop", { active: 30 * S, idle: 10 * S, away: TEN_MIN, meeting: 0, task: 0 }, [(await all())], "suspend/resume signals");
    expect(Math.abs(t.AWAY - TEN_MIN)).toBeLessThanOrEqual(12 * S);
    expect((await all()).find((i) => i.state === "AWAY")?.reason).toBe("suspend");
    expect(t.ACTIVE).toBeLessThanOrEqual(45 * S);
  });

  it("10 minutes of web-tab freeze (laptop sleep) is an unclaimed hole, never active", async () => {
    const { a, all } = make();
    a.start();
    await run(60 * S, (s) => s % 2 === 0 && key());
    // The browser is frozen: no timer fires for ten minutes, then time has simply jumped.
    vi.setSystemTime(Date.now() + TEN_MIN);
    await vi.advanceTimersByTimeAsync(15 * S); // the next tick after the thaw
    a.stop();
    const t = sum([(await all())]);
    record("sleep_10min_web", { active: 60 * S, idle: 0, away: 0, meeting: 0, task: 0 }, [(await all())], "10 min clock jump, unobserved");
    // active only for the typed minute; the frozen ten minutes are NOT claimed as any state
    expect(t.ACTIVE).toBeLessThanOrEqual(62 * S);
    expect(t.ACTIVE + t.IDLE + t.AWAY + t.MEETING).toBeLessThanOrEqual(62 * S + 20 * S);
  });

  it("10 minutes with the network down loses nothing and delivers everything after reconnect", async () => {
    const { a, outbox, all } = make();
    let online = false;
    const delivered: WireInterval[] = [];
    const up = new IntervalUploader({
      outbox, deviceId: () => "11111111-1111-4111-8111-111111111111", platform: "web",
      send: async (b) => {
        if (!online) throw new ApiError(0 as number, "offline");
        delivered.push(...b.intervals);
        return { accepted: b.intervals.length, duplicates: 0, rejected: [], serverNow: "" };
      },
    });
    a.start();
    await run(TEN_MIN, (s) => {
      s % 2 === 0 && key();
      if (s % 30 === 0) void up.flush();
    });
    a.stop();
    const before = (await all());
    expect(before.length).toBeGreaterThan(0); // held, not dropped
    online = true;
    up.clearBackoff();
    await up.flush({ final: true });
    await up.flush();
    expect(await outbox.size()).toBe(0);
    const ids = new Set(delivered.map((d) => d.id));
    expect(ids.size).toBe(delivered.length); // no duplicates sent
    expect(before.every((i) => ids.has(i.id))).toBe(true); // every interval that was held arrived
    record("network_down_10min", { active: TEN_MIN, idle: 0, away: 0, meeting: 0, task: 0 }, [delivered], "delivered after reconnect");
    expect(Math.abs(sum([delivered]).ACTIVE - TEN_MIN)).toBeLessThanOrEqual(3 * S);
  });

  it("two devices active at the same time are each correct (the server unions them)", async () => {
    const d1 = make();
    const d2 = make();
    d1.a.start();
    d2.a.start();
    await run(TEN_MIN, (s) => s % 2 === 0 && key());
    d1.a.stop();
    d2.a.stop();
    record("two_devices_10min", { active: TEN_MIN, idle: 0, away: 0, meeting: 0, task: 0 }, [(await d1.all()), (await d2.all())], "same input to two controllers");
    for (const d of [d1, d2]) expect(Math.abs(sum([(await d.all())]).ACTIVE - TEN_MIN)).toBeLessThanOrEqual(3 * S);
  });

  it("a hidden tab cannot generate active time, even with input events delivered to it", async () => {
    const { a, all } = make();
    Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "hidden" });
    focus.mockReturnValue(false);
    a.start();
    await run(5 * 60 * S, (s) => s % 2 === 0 && key()); // events fire while hidden (e.g. a synthetic script)
    a.stop();
    Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "visible" });
    const t = sum([(await all())]);
    record("hidden_tab_5min", { active: 0, idle: 0, away: 0, meeting: 0, task: 0 }, [(await all())], "events while hidden");
    expect(t.ACTIVE).toBe(0);
    expect((await all())).toHaveLength(0); // it says nothing at all while it cannot observe
  });
});

afterAll(() => {
  const out = process.env.P7_OUT;
  if (out) writeFileSync(out, JSON.stringify({ anchor: ANCHOR, scenarios: recorded }, null, 1));
});
