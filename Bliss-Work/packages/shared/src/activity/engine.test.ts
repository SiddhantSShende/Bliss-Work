import { describe, expect, it } from "vitest";
import { ActivityEngine } from "./engine";
import type { ActivityEngineConfig } from "./config";
import { CLIENT_ACTIVITY_STATES, type ActivityInterval } from "./types";

const T0 = 1_700_000_000_000;
const S = 1000;
const M = 60 * S;

/**
 * Replays signals the way a real caller does: the engine is ticked regularly
 * (the DOM source ticks every 15 s, the OS source every 5 s), never left silent
 * for minutes. Silence that long is the "process was not running" case, which
 * has its own test and uses the raw engine.
 */
class Driver {
  private cur = T0;
  constructor(readonly raw: ActivityEngine) {}
  private fill(t: number) {
    while (this.cur + 30 * S < t) {
      this.cur += 30 * S;
      this.raw.tick(this.cur);
    }
    this.cur = Math.max(this.cur, t);
  }
  input(kind: Parameters<ActivityEngine["input"]>[0], at: number, now: number = at) {
    this.fill(now);
    this.raw.input(kind, at, now);
  }
  tick(now: number) {
    this.fill(now);
    this.raw.tick(now);
  }
  pause(r: Parameters<ActivityEngine["pause"]>[0], at: number) {
    this.fill(at);
    this.raw.pause(r, at);
  }
  resume(r: Parameters<ActivityEngine["resume"]>[0], at: number, asInput = false) {
    this.fill(at);
    this.raw.resume(r, at, asInput);
  }
  setTask(id: string | null, at: number) {
    this.fill(at);
    this.raw.setTask(id, at);
  }
  setObserving(on: boolean, at: number) {
    this.fill(at);
    this.raw.setObserving(on, at);
  }
  stop(at: number) {
    this.fill(at);
    this.raw.stop(at);
  }
  start(at: number) {
    this.cur = at;
    this.raw.start(at);
  }
}

function harness(cfg: Partial<ActivityEngineConfig> = {}) {
  const out: ActivityInterval[] = [];
  let n = 0;
  const raw = new ActivityEngine(cfg, {
    onInterval: (iv) => out.push(iv),
    newId: () => `id-${++n}`,
  });
  raw.start(T0);
  return { engine: new Driver(raw), raw, out };
}

const span = (iv: ActivityInterval) => [iv.startedAt - T0, iv.endedAt - T0];

describe("ActivityEngine — active / idle", () => {
  it("closes ACTIVE at the LAST INPUT, not when the threshold elapsed", () => {
    const { engine, out } = harness();
    engine.input("click", T0 + 10 * S);
    engine.input("click", T0 + 70 * S);
    engine.input("click", T0 + 130 * S);
    engine.tick(T0 + 130 * S + 6 * M);
    const active = out.filter((i) => i.state === "ACTIVE");
    expect(active).toHaveLength(1);
    expect(span(active[0]!)).toEqual([10 * S, 130 * S]);
    expect(active[0]!.source).toBe("cursor_primary");
  });

  it("starts IDLE at the last input", () => {
    const { engine, out } = harness();
    engine.input("key", T0 + 10 * S);
    engine.input("key", T0 + 40 * S);
    engine.tick(T0 + 40 * S + 5 * M); // exactly the threshold
    engine.input("key", T0 + 20 * M); // wakes, closing the idle interval
    const idle = out.find((i) => i.state === "IDLE" && i.startedAt >= T0 + 40 * S)!;
    expect(idle.startedAt).toBe(T0 + 40 * S);
  });

  it("keeps ACTIVE across a gap shorter than the threshold", () => {
    const { engine, out } = harness();
    engine.input("click", T0 + 10 * S);
    engine.input("click", T0 + 10 * S + 4 * M);
    engine.tick(T0 + 10 * S + 4 * M + 6 * M);
    const active = out.filter((i) => i.state === "ACTIVE");
    expect(active.map(span)).toEqual([[10 * S, 10 * S + 4 * M]]);
  });

  it("does not credit a lone click as an activity session", () => {
    const { engine, out } = harness();
    engine.input("click", T0 + 10 * S);
    engine.tick(T0 + 10 * S + 6 * M);
    expect(out.filter((i) => i.state === "ACTIVE")).toHaveLength(0);
  });

  it("honours a configurable idle threshold", () => {
    const { engine, out } = harness({ idleThresholdMs: 60 * S });
    engine.input("key", T0 + 5 * S);
    engine.input("key", T0 + 30 * S);
    engine.tick(T0 + 95 * S);
    expect(out.find((i) => i.state === "ACTIVE")!.endedAt).toBe(T0 + 30 * S);
  });

  it("a user typing without moving the cursor stays active", () => {
    const { engine, out } = harness();
    for (let t = 10; t <= 600; t += 20) engine.input("key", T0 + t * S);
    engine.tick(T0 + 601 * S);
    engine.stop(T0 + 601 * S);
    const active = out.filter((i) => i.state === "ACTIVE");
    expect(active.reduce((s, i) => s + (i.endedAt - i.startedAt), 0)).toBeGreaterThan(9 * M);
    expect(active.every((i) => i.evidence.includes("key") && !i.evidence.includes("pointer"))).toBe(true);
    // No idleness while typing; only the quiet tail after the LAST input (590 s) is rest.
    const lastInput = T0 + 590 * S;
    expect(out.filter((i) => i.state === "IDLE" && i.startedAt > T0 + 15 * S && i.startedAt < lastInput)).toHaveLength(0);
  });

  it("weighs the evidence: key/click/scroll > os > pointer alone", () => {
    const a = harness();
    a.engine.input("pointer", T0 + 1 * S);
    a.engine.input("pointer", T0 + 30 * S);
    a.engine.stop(T0 + 31 * S);
    const b = harness();
    b.engine.input("os", T0 + 1 * S);
    b.engine.input("os", T0 + 30 * S);
    b.engine.stop(T0 + 31 * S);
    const c = harness();
    c.engine.input("scroll", T0 + 1 * S);
    c.engine.input("scroll", T0 + 30 * S);
    c.engine.stop(T0 + 31 * S);
    const conf = (h: ReturnType<typeof harness>) => h.out.find((i) => i.state === "ACTIVE")!.confidence;
    expect(conf(a)).toBe(75);
    expect(conf(b)).toBe(90);
    expect(conf(c)).toBe(95);
  });

  it("tags idle as OS-validated when the OS counter is the authority", () => {
    const { engine, out } = harness({ osValidatedIdle: true });
    engine.tick(T0 + 20 * S);
    engine.stop(T0 + 20 * S);
    expect(out[0]).toMatchObject({ state: "IDLE", confidence: 90, evidence: ["os_idle"] });
  });

  it("emitIdle:false leaves unobserved idleness as a gap, not an IDLE claim", () => {
    const { engine, out } = harness({ emitIdle: false });
    engine.input("key", T0 + 10 * S);
    engine.input("key", T0 + 60 * S);
    engine.tick(T0 + 20 * M);
    engine.stop(T0 + 20 * M);
    expect(out.map((i) => i.state)).toEqual(["ACTIVE"]);
  });

  it("a backdated OS input is placed at its real time, never before the engine started", () => {
    const { engine, out } = harness({ osValidatedIdle: true });
    // OS says the last input was 20 s ago, at a moment 5 s after start.
    engine.input("os", T0 - 15 * S, T0 + 5 * S);
    engine.input("os", T0 + 40 * S);
    engine.stop(T0 + 41 * S);
    const active = out.find((i) => i.state === "ACTIVE")!;
    expect(active.startedAt).toBeGreaterThanOrEqual(T0);
  });

  it("an input that is not newer cannot revive lapsed activity", () => {
    const { engine, out } = harness();
    engine.input("os", T0 + 10 * S);
    engine.input("os", T0 + 50 * S);
    engine.tick(T0 + 50 * S + 6 * M);
    engine.input("os", T0 + 50 * S, T0 + 50 * S + 6 * M); // the same stale reading again
    engine.stop(T0 + 50 * S + 7 * M);
    expect(out.filter((i) => i.state === "ACTIVE")).toHaveLength(1);
  });
});

describe("ActivityEngine — rollover", () => {
  it("cuts a long session into bounded, contiguous intervals", () => {
    const { engine, out } = harness();
    for (let t = 10; t <= 14 * 60; t += 30) engine.input("click", T0 + t * S);
    engine.stop(T0 + 14 * M + 5 * S);
    const active = out.filter((i) => i.state === "ACTIVE");
    expect(active.length).toBeGreaterThanOrEqual(3);
    for (const iv of active) expect(iv.endedAt - iv.startedAt).toBeLessThanOrEqual(5 * M);
    for (let i = 1; i < active.length; i++) expect(active[i]!.startedAt).toBe(active[i - 1]!.endedAt);
  });

  it("never commits ACTIVE time past the last input", () => {
    const { engine, out } = harness();
    engine.input("click", T0 + 5 * S);
    engine.input("click", T0 + 20 * S);
    engine.tick(T0 + 5 * M + 10 * S); // rollover boundary, still inside the idle threshold
    expect(out.every((i) => i.endedAt <= T0 + 20 * S || i.state !== "ACTIVE")).toBe(true);
  });

  it("chunks a very long idle stretch instead of emitting one huge interval", () => {
    const { engine, out } = harness();
    for (let t = 0; t <= 6 * 60; t++) engine.tick(T0 + t * M); // ticks every minute for 6 h
    engine.stop(T0 + 6 * 60 * M);
    for (const iv of out) expect(iv.endedAt - iv.startedAt).toBeLessThanOrEqual(15 * M);
    expect(out.reduce((s, i) => s + (i.endedAt - i.startedAt), 0)).toBe(6 * 60 * M);
  });
});

describe("ActivityEngine — lock, sleep, break", () => {
  it("lock pauses: ACTIVE ends at the last input, the silence before the lock is IDLE, AWAY carries the reason", () => {
    const { engine, out } = harness();
    engine.input("key", T0 + 10 * S);
    engine.input("key", T0 + 60 * S);
    engine.pause("lock", T0 + 90 * S);
    engine.resume("lock", T0 + 10 * M, true);
    engine.input("key", T0 + 10 * M + 5 * S);
    engine.stop(T0 + 11 * M);
    const away = out.find((i) => i.state === "AWAY")!;
    expect(away).toMatchObject({ reason: "lock", confidence: 95 });
    expect(span(away)).toEqual([90 * S, 10 * M]);
    // ACTIVE ends at the last input (60 s); the 30 s of silence before the lock is observed rest.
    expect(span(out.find((i) => i.state === "ACTIVE")!)).toEqual([10 * S, 60 * S]);
    expect(span(out.find((i) => i.state === "IDLE" && i.startedAt === T0 + 60 * S)!)).toEqual([60 * S, 90 * S]);
    // unlocking is the person's own doing: activity resumes at the unlock
    expect(out.filter((i) => i.state === "ACTIVE")[1]!.startedAt).toBe(T0 + 10 * M);
  });

  it("accrues nothing while paused, whatever input arrives", () => {
    const { engine, out } = harness();
    engine.pause("suspend", T0 + 10 * S);
    engine.input("key", T0 + 20 * S);
    engine.input("os", T0 + 30 * S);
    engine.resume("suspend", T0 + 2 * M);
    engine.stop(T0 + 3 * M);
    expect(out.filter((i) => i.state === "ACTIVE")).toHaveLength(0);
  });

  it("waking from suspend is NOT an input: IDLE until a real interaction", () => {
    const { engine, out } = harness();
    engine.pause("suspend", T0 + 10 * S);
    engine.resume("suspend", T0 + 2 * M);
    engine.input("key", T0 + 3 * M);
    engine.stop(T0 + 4 * M);
    const idle = out.find((i) => i.state === "IDLE" && i.startedAt >= T0 + 2 * M)!;
    expect(span(idle)).toEqual([2 * M, 3 * M]);
  });

  it("a stale OS idle reading across sleep cannot backdate activity into the sleep", () => {
    const { engine, out } = harness();
    engine.input("os", T0 + 5 * S);
    engine.input("os", T0 + 20 * S);
    engine.pause("suspend", T0 + 30 * S);
    engine.resume("suspend", T0 + 1 * 60 * M);
    // the OS counter still says "last input 61 min ago" — before the sleep
    engine.input("os", T0 + 20 * S, T0 + 1 * 60 * M + 1 * S);
    engine.stop(T0 + 61 * M);
    expect(out.filter((i) => i.state === "ACTIVE")).toHaveLength(1);
    expect(out.filter((i) => i.state === "AWAY").at(-1)!.endedAt).toBe(T0 + 60 * M);
  });

  it("a declared break stays distinguishable from idleness", () => {
    const { engine, out } = harness();
    engine.input("key", T0 + 5 * S);
    engine.input("key", T0 + 30 * S);
    engine.pause("break", T0 + 40 * S);
    engine.resume("break", T0 + 20 * M, true);
    engine.stop(T0 + 21 * M);
    const away = out.find((i) => i.state === "AWAY")!;
    expect(away).toMatchObject({ reason: "break", confidence: 100 });
    expect(out.some((i) => i.state === "IDLE" && i.startedAt >= T0 + 40 * S && i.endedAt <= T0 + 20 * M)).toBe(false);
  });

  it("a break declared during a lock relabels the AWAY interval as a break", () => {
    const { engine, out } = harness();
    engine.pause("lock", T0 + 10 * S);
    engine.pause("break", T0 + 5 * M);
    engine.resume("break", T0 + 15 * M);
    engine.resume("lock", T0 + 16 * M);
    engine.stop(T0 + 17 * M);
    expect(out.filter((i) => i.state === "AWAY").map((i) => i.reason)).toEqual(["lock", "break", "lock"]);
  });
});

describe("ActivityEngine — task, and no notion of meetings", () => {
  it("a device never reports MEETING or a meeting marker: that is the server's knowledge", () => {
    const { engine, out } = harness();
    engine.input("key", T0 + 1 * S);
    engine.input("key", T0 + 20 * S);
    engine.tick(T0 + 3 * 60 * M); // sits through "a call" with no input: that is idleness as far as a device can tell
    engine.stop(T0 + 3 * 60 * M + S);
    expect(out.some((i) => i.state === "IDLE")).toBe(true);
    for (const i of out) {
      expect(CLIENT_ACTIVITY_STATES as readonly string[]).toContain(i.state);
      expect(i.evidence as readonly string[]).not.toContain("meeting");
    }
    expect((engine as unknown as { setMeeting?: unknown }).setMeeting).toBeUndefined();
  });

  it("task focus labels active time FOCUS with the task id and splits at the boundary", () => {
    const { engine, out } = harness();
    engine.input("key", T0 + 5 * S);
    engine.input("key", T0 + 20 * S);
    engine.setTask("task-1", T0 + 30 * S);
    engine.input("key", T0 + 50 * S);
    engine.setTask(null, T0 + 80 * S);
    engine.input("key", T0 + 90 * S);
    engine.stop(T0 + 100 * S);
    const states = out.filter((i) => i.state === "ACTIVE" || i.state === "FOCUS");
    expect(states.map((i) => i.state)).toEqual(["ACTIVE", "FOCUS", "ACTIVE"]);
    expect(states[1]).toMatchObject({ taskId: "task-1" });
    expect(states[0]!.taskId).toBeUndefined();
  });
});

describe("ActivityEngine — observation", () => {
  it("a hidden tab produces no intervals and resumes cleanly", () => {
    const { engine, out } = harness();
    engine.input("key", T0 + 5 * S);
    engine.input("key", T0 + 30 * S);
    engine.setObserving(false, T0 + 40 * S);
    engine.input("key", T0 + 50 * S); // ignored: not observing
    engine.tick(T0 + 60 * M);
    engine.setObserving(true, T0 + 61 * M);
    engine.stop(T0 + 62 * M);
    expect(out.some((i) => i.startedAt > T0 + 40 * S && i.endedAt < T0 + 61 * M)).toBe(false);
  });

  it("does not claim a gap in which the process was not running", () => {
    const { raw: engine, out } = harness();
    engine.tick(T0 + 30 * S);
    engine.tick(T0 + 2 * 60 * M); // two hours later with nothing between
    engine.stop(T0 + 2 * 60 * M + 10 * S);
    const claimed = out.reduce((s, i) => s + (i.endedAt - i.startedAt), 0);
    expect(claimed).toBeLessThan(5 * M);
  });

  it("stop() is idempotent and an engine can be restarted", () => {
    const { engine, out } = harness();
    engine.input("key", T0 + 5 * S);
    engine.input("key", T0 + 30 * S);
    engine.stop(T0 + 40 * S);
    engine.stop(T0 + 50 * S);
    const n = out.length;
    engine.start(T0 + 10 * M);
    engine.stop(T0 + 11 * M);
    expect(out.length).toBeGreaterThan(n);
  });
});

describe("ActivityEngine — invariants (fuzz)", () => {
  function lcg(seed: number) {
    let s = seed >>> 0;
    return () => ((s = (Math.imul(s, 1664525) + 1013904223) >>> 0) / 2 ** 32);
  }

  for (const seed of [1, 2, 3, 42, 1337]) {
    it(`never overlaps, never runs backwards, stays bounded (seed ${seed})`, () => {
      const rnd = lcg(seed);
      const { raw: engine, out } = harness({ emitIdle: rnd() > 0.3 });
      let t = T0;
      const kinds = ["pointer", "click", "scroll", "key", "os"] as const;
      for (let i = 0; i < 4000; i++) {
        t += Math.floor(rnd() * 90 * S) + (rnd() < 0.02 ? Math.floor(rnd() * 30 * M) : 0);
        const r = rnd();
        if (r < 0.55) engine.input(kinds[Math.floor(rnd() * 5)]!, t - Math.floor(rnd() * 20 * S), t);
        else if (r < 0.7) engine.tick(t);
        else if (r < 0.75) engine.pause(rnd() < 0.5 ? "lock" : rnd() < 0.5 ? "suspend" : "break", t);
        else if (r < 0.8) engine.resume(rnd() < 0.5 ? "lock" : rnd() < 0.5 ? "suspend" : "break", t, rnd() < 0.5);
        else if (r < 0.85) engine.tick(t);
        else if (r < 0.9) engine.setTask(rnd() < 0.5 ? null : "t" + Math.floor(rnd() * 3), t);
        else if (r < 0.93) engine.setObserving(rnd() < 0.5, t);
        else engine.tick(t);
      }
      engine.stop(t + M);
      expect(out.length).toBeGreaterThan(100);
      for (let i = 0; i < out.length; i++) {
        const iv = out[i]!;
        expect(iv.endedAt).toBeGreaterThan(iv.startedAt);
        expect(iv.endedAt - iv.startedAt).toBeLessThanOrEqual(15 * M);
        expect(iv.confidence).toBeGreaterThanOrEqual(0);
        expect(iv.confidence).toBeLessThanOrEqual(100);
        if (iv.state === "AWAY") expect(iv.reason).toBeDefined();
        else expect(iv.reason).toBeUndefined();
        if (iv.taskId) expect(iv.state).toBe("FOCUS");
        if (i > 0) expect(iv.startedAt).toBeGreaterThanOrEqual(out[i - 1]!.endedAt);
      }
    });
  }
});

describe("ActivityEngine — observation ending never credits silence as activity (Phase 7)", () => {
  const typeFor = (engine: Pick<ActivityEngine, "input">, secs: number) => {
    for (let t = 0; t < secs; t += 2) engine.input("key", T0 + t * S);
  };
  const activeMs = (out: ActivityInterval[]) =>
    out.filter((i) => i.state === "ACTIVE").reduce((n, i) => n + (i.endedAt - i.startedAt), 0);

  it("stop() four quiet minutes after typing credits only the typing (was 300 s for 58 s typed)", () => {
    const { engine, out } = harness();
    typeFor(engine, 60);
    for (let t = 60; t <= 300; t += 15) engine.tick(T0 + t * S);
    engine.stop(T0 + 300 * S);
    expect(activeMs(out)).toBe(58 * S);
    expect(out.find((i) => i.state === "IDLE" && i.startedAt === T0 + 58 * S)).toBeDefined();
  });

  it("the same quiet time is IDLE whether the engine stops early or keeps running past the threshold", () => {
    const early = harness();
    typeFor(early.engine, 60);
    early.engine.stop(T0 + 240 * S);
    const late = harness();
    typeFor(late.engine, 60);
    for (let t = 60; t <= 700; t += 15) late.engine.tick(T0 + t * S);
    late.engine.stop(T0 + 700 * S);
    expect(activeMs(early.out)).toBe(activeMs(late.out));
  });

  it("the tab hiding (setObserving false) ends ACTIVE at the last input", () => {
    const { engine, out } = harness();
    typeFor(engine, 30);
    engine.setObserving(false, T0 + 200 * S);
    engine.stop(T0 + 300 * S);
    expect(activeMs(out)).toBe(28 * S);
  });

  it("a frozen process (gap > 3 min) ends ACTIVE at the last input, not at the last tick", () => {
    const { engine, out } = harness();
    typeFor(engine, 30);
    engine.tick(T0 + 120 * S);
    engine.tick(T0 + 120 * S + 10 * M); // thawed ten minutes later
    engine.stop(T0 + 11 * M);
    expect(activeMs(out)).toBe(28 * S);
  });
});
