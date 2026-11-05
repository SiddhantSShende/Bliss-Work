/**
 * Binds the shared ActivityEngine to this device's input and puts what it
 * produces in the outbox. Framework-free so it is testable with a fake clock.
 *
 * ── Two sources, one engine ─────────────────────────────────────────────────
 *  DOM  (web, and desktop platforms without a trustworthy OS counter): pointer,
 *       click, key, scroll and touch events on this window. It can only see
 *       input that lands HERE, so it observes only while the page is visible and
 *       focused — when it cannot see, it says nothing (an unclaimed gap) rather
 *       than "idle". IDLE from this source means "no input in BlissWork".
 *  OS   (desktop, where `readOsInput` exists): the operating system's own
 *       seconds-since-last-input, polled, plus lock/suspend signals. It sees the
 *       whole machine, so someone working in another application is ACTIVE.
 *       DOM listeners are not installed in this mode: counting both would be
 *       redundant and the OS counter is the wider truth.
 *
 * ── Privacy ─────────────────────────────────────────────────────────────────
 * Listeners record THAT an input of a kind happened, at what time — never where,
 * what key, or what was under the pointer. `keydown` is counted without reading
 * `key`/`code`. Pointer movement goes through PointerFilter, which holds only
 * relative offsets for ~1 s. Nothing here can reconstruct a path, a position or
 * a keystroke, because none is ever kept.
 */
import { z } from "zod";
import {
  ActivityEngine,
  PointerFilter,
  toWireInterval,
  type ActivityEngineConfig,
  type InputKind,
} from "@taskboard/shared";
import type { IntervalOutbox } from "./intervalOutbox";

/** How often the engine is advanced / the OS counter is read. */
export const DOM_TICK_MS = 15_000;
export const OS_TICK_MS = 10_000;
/** After this many failed OS reads in a row we stop claiming anything. */
const OS_READ_FAILURES_BEFORE_UNOBSERVED = 2;

export const OsSampleSchema = z.object({
  idleSeconds: z.number().finite().nonnegative(),
  locked: z.boolean(),
  signals: z
    .array(
      z.object({
        signal: z.enum(["lock-screen", "unlock-screen", "suspend", "resume"]),
        at: z.number().finite(),
      }),
    )
    .max(64),
});
export type OsSample = z.infer<typeof OsSampleSchema>;

const DOM_INPUTS: readonly [string, InputKind][] = [
  ["pointerdown", "click"],
  ["keydown", "key"],
  ["wheel", "scroll"],
  ["scroll", "scroll"],
  ["touchstart", "click"],
];

export interface CursorActivityDeps {
  outbox: IntervalOutbox;
  config: Partial<ActivityEngineConfig>;
  /** Present on desktop platforms with a trustworthy OS counter. Resolves to unknown: it crossed IPC. */
  readOsInput?: () => Promise<unknown>;
  now?: () => number;
  win?: Window;
}

export class CursorActivity {
  private engine: ActivityEngine | null = null;
  private teardown: (() => void) | null = null;
  private task: string | null = null;
  private config: Partial<ActivityEngineConfig>;
  private readonly now: () => number;
  private readonly win: Window;

  constructor(private readonly deps: CursorActivityDeps) {
    this.now = deps.now ?? Date.now;
    this.win = deps.win ?? window;
    this.config = deps.config;
  }

  /** Change thresholds (the org's idle setting). Takes effect at the next start(). */
  reconfigure(overrides: Partial<ActivityEngineConfig>): void {
    this.config = { ...this.config, ...overrides };
  }

  get running(): boolean {
    return this.engine !== null;
  }

  /** True when this device measures with the OS counter rather than window events. */
  get usesOsCounter(): boolean {
    return this.deps.readOsInput !== undefined;
  }

  start(): void {
    if (this.engine) return;
    const engine = new ActivityEngine(
      { ...this.config, osValidatedIdle: this.usesOsCounter },
      {
        onInterval: (iv) => this.deps.outbox.push(toWireInterval(iv)),
        newId: () => crypto.randomUUID(),
      },
    );
    this.engine = engine;
    const t = this.now();
    engine.start(t);
    engine.setTask(this.task, t);
    this.teardown = this.usesOsCounter ? this.attachOs(engine) : this.attachDom(engine);
  }

  /** Close the open interval (delivering it to the outbox) and stop observing. */
  stop(): void {
    const engine = this.engine;
    if (!engine) return;
    this.teardown?.();
    this.teardown = null;
    this.engine = null;
    engine.stop(this.now());
  }

  /** A declared break (a future UI affordance): distinguishable from idleness. */
  setBreak(on: boolean): void {
    if (!this.engine) return;
    if (on) this.engine.pause("break", this.now());
    else this.engine.resume("break", this.now(), true);
  }

  /** The task being worked on (an id, never a title), or null. */
  setTask(taskId: string | null): void {
    this.task = taskId;
    this.engine?.setTask(taskId, this.now());
  }

  // ── DOM source ──────────────────────────────────────────────────────────────
  private attachDom(engine: ActivityEngine): () => void {
    const win = this.win;
    const doc = win.document;
    const cfg = engine.config;
    const filter = new PointerFilter(cfg.pointerMinDistancePx, cfg.pointerWindowMs);
    const lastAt = new Map<InputKind, number>();

    const accept = (kind: InputKind) => {
      const t = this.now();
      const prev = lastAt.get(kind);
      if (prev !== undefined && t - prev < cfg.inputThrottleMs) return;
      lastAt.set(kind, t);
      engine.input(kind, t);
    };
    const onPointerMove = (e: Event) => {
      const p = e as PointerEvent;
      if (filter.step(p.movementX ?? 0, p.movementY ?? 0, this.now())) accept("pointer");
    };
    const observe = () => {
      const visible = doc.visibilityState !== "hidden";
      const focused = typeof doc.hasFocus === "function" ? doc.hasFocus() : true;
      engine.setObserving(visible && focused, this.now());
    };

    const opts = { passive: true, capture: true } as const;
    win.addEventListener("pointermove", onPointerMove, opts);
    const listeners = DOM_INPUTS.map(([name, kind]) => {
      const fn = () => accept(kind);
      win.addEventListener(name, fn, opts);
      return [name, fn] as const;
    });
    doc.addEventListener("visibilitychange", observe);
    win.addEventListener("focus", observe);
    win.addEventListener("blur", observe);
    observe();
    const timer = win.setInterval(() => engine.tick(this.now()), DOM_TICK_MS);

    return () => {
      win.clearInterval(timer);
      win.removeEventListener("pointermove", onPointerMove, opts);
      for (const [name, fn] of listeners) win.removeEventListener(name, fn, opts);
      doc.removeEventListener("visibilitychange", observe);
      win.removeEventListener("focus", observe);
      win.removeEventListener("blur", observe);
      filter.reset();
    };
  }

  // ── OS source ───────────────────────────────────────────────────────────────
  private attachOs(engine: ActivityEngine): () => void {
    const read = this.deps.readOsInput!;
    let failures = 0;
    let alive = true;
    let busy = false;
    let lockedKnown = false;
    // Nothing is claimed until the counter has actually been read once: a freshly
    // started engine would otherwise open an IDLE interval on no evidence at all.
    let observing = false;
    // When the counter was last actually READ. If it stops answering, observation
    // ended then — not when the second failure was noticed — so the silent stretch
    // in between is never claimed as idleness.
    let lastGoodRead = this.now();
    engine.setObserving(false, lastGoodRead);

    const apply = (s: OsSample) => {
      const t = this.now();
      for (const { signal, at } of [...s.signals].sort((a, b) => a.at - b.at)) {
        const when = Math.min(at, t);
        if (signal === "lock-screen") engine.pause("lock", when);
        else if (signal === "unlock-screen") engine.resume("lock", when, true);
        else if (signal === "suspend") engine.pause("suspend", when);
        else engine.resume("suspend", when, false);
      }
      // A lock that began before we were listening is only visible as state.
      if (s.locked && !lockedKnown && !engine.isPaused) engine.pause("lock", t);
      lockedKnown = s.locked;
      if (!s.locked) engine.input("os", t - s.idleSeconds * 1000, t);
      engine.tick(t);
    };

    const poll = async () => {
      if (busy) return;
      busy = true;
      try {
        const parsed = OsSampleSchema.safeParse(await read());
        if (!alive) return;
        if (!parsed.success) throw new Error("bad sample");
        failures = 0;
        if (!observing) {
          observing = true;
          engine.setObserving(true, this.now());
        }
        apply(parsed.data);
        lastGoodRead = this.now();
      } catch {
        if (!alive) return;
        // Cannot read the counter: ticking on would turn silence into "idle".
        // Stop claiming anything until it can be read again.
        if (++failures >= OS_READ_FAILURES_BEFORE_UNOBSERVED && observing) {
          observing = false;
          engine.setObserving(false, lastGoodRead);
        }
      } finally {
        busy = false;
      }
    };

    void poll();
    const timer = this.win.setInterval(() => void poll(), OS_TICK_MS);
    return () => {
      alive = false;
      this.win.clearInterval(timer);
    };
  }
}
