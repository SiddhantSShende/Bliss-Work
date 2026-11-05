/**
 * The activity-state engine: turns "a meaningful input happened at T" into
 * non-overlapping, source-tagged intervals of ACTIVE / IDLE / AWAY / FOCUS.
 *
 * It has no notion of meetings. Whether someone is in a call is the SERVER's knowledge (the call
 * roster in messaging-svc, reconciled in telemetry-svc), not something a device can claim.
 *
 * Pure and clock-free. Every call carries its own timestamp, so the same engine
 * runs in a browser tab, the Electron renderer and the Electron main process, and
 * a test can replay a day in microseconds. It never reads Date.now().
 *
 * ── The rules ───────────────────────────────────────────────────────────────
 *  - A person is ACTIVE while the gap between meaningful inputs stays under the
 *    idle threshold. When the threshold passes with no input, ACTIVE is closed at
 *    the LAST INPUT (not at the moment the threshold elapsed) and IDLE starts
 *    there: the minutes spent waiting to be sure are not credited as activity.
 *  - Only meaningful input extends activity. Callers filter pointer jitter
 *    (PointerFilter) and throttle before calling; the engine additionally ignores
 *    an input that adds nothing, so duplicates are free.
 *  - Lock, suspend and a declared break PAUSE the engine: the open state is
 *    closed and an AWAY interval carries the reason, so a break stays
 *    distinguishable from idleness. Nothing accrues while paused.
 *  - A tick that arrives much later than the last one means the process was
 *    frozen (a suspended VM, a throttled tab): the gap is NOT claimed as any
 *    state. Better an honest hole than invented minutes.
 *  - Long states are cut at `maxIntervalMs` so a crash loses a bounded amount.
 *    ACTIVE is never cut past its last input.
 *  - Intervals never overlap and never run backwards, whatever order the signals
 *    arrive in (tested by fuzz).
 *
 * Cursor movement is evidence of interaction, not of productivity. This engine
 * measures presence at an input device and nothing more.
 */
import type { ActivityEngineConfig } from "./config";
import { resolveActivityConfig } from "./config";
import type {
  ActivityEvidence,
  ActivityInterval,
  AwayReason,
  ClientActivityState,
  InputKind,
} from "./types";

export interface ActivityEngineDeps {
  onInterval: (interval: ActivityInterval) => void;
  /** A fresh unique id (crypto.randomUUID). Injected so tests are deterministic. */
  newId: () => string;
}

type OpenState = "ACTIVE" | "IDLE" | "AWAY";

interface Open {
  state: OpenState;
  start: number;
  evidence: Set<ActivityEvidence>;
  reason?: AwayReason;
  taskId: string | null;
}

const INPUT_EVIDENCE: Record<InputKind, ActivityEvidence> = {
  pointer: "pointer",
  click: "click",
  scroll: "scroll",
  key: "key",
  os: "os_idle",
};

/** Idle / away are cut less often than ACTIVE: losing them to a crash costs nothing. */
const REST_ROLLOVER_FACTOR = 3;
/** A tick this far behind the previous one means the process was not running. */
const OBSERVATION_GAP_MS = 3 * 60_000;

export function confidenceFor(
  state: OpenState,
  evidence: ReadonlySet<ActivityEvidence>,
  reason?: AwayReason,
): number {
  switch (state) {
    case "ACTIVE":
      if (evidence.has("key") || evidence.has("click") || evidence.has("scroll")) return 95;
      if (evidence.has("os_idle")) return 90;
      return 75;
    case "IDLE":
      return evidence.has("os_idle") ? 90 : 65;
    case "AWAY":
      return reason === "break" ? 100 : 95;
  }
}

export class ActivityEngine {
  private readonly cfg: ActivityEngineConfig;
  private open: Open | null = null;
  private lastInputAt: number | null = null;
  /** The end of the last interval handed out: nothing new may start before it. */
  private floor = 0;
  /** The latest time the engine has been advanced to. Never moves backwards. */
  private clock = 0;
  private started = false;
  private observing = true;
  private readonly pauses = new Set<AwayReason>();
  private taskId: string | null = null;

  constructor(
    config: Partial<ActivityEngineConfig>,
    private readonly deps: ActivityEngineDeps,
  ) {
    this.cfg = resolveActivityConfig(config);
  }

  get config(): Readonly<ActivityEngineConfig> {
    return this.cfg;
  }

  get isPaused(): boolean {
    return this.pauses.size > 0;
  }

  /** Begin observing at `at`. Idempotent. */
  start(at: number): void {
    if (this.started) return;
    this.started = true;
    this.floor = at;
    this.clock = at;
    this.lastInputAt = null;
    if (this.observing && !this.isPaused) this.openRest(at);
  }

  /** Close everything at `at` and stop. A later start() begins afresh. */
  stop(at: number): void {
    if (!this.started) return;
    const t = this.settle(at);
    this.endObservation(t);
    this.started = false;
    this.pauses.clear();
    this.lastInputAt = null;
  }

  /**
   * A meaningful input of `kind` happened at `at`. `now` is the current time when
   * it is observed late (the OS idle counter reports "last input 20 s ago");
   * defaults to `at`.
   */
  input(kind: InputKind, at: number, now: number = at): void {
    if (!this.started || !this.observing) return;
    // An input that was already older than the idle threshold when it was
    // observed is a statement that the person is idle (the OS counter reads
    // "last input 61 minutes ago" after a sleep), not evidence of activity.
    if (now - at >= this.cfg.idleThresholdMs) {
      this.advance(Math.max(now, this.clock));
      return;
    }
    let t = Math.max(at, this.floor);
    this.advance(Math.max(t, this.clock));
    if (this.isPaused) return; // locked / suspended / on a break: input does not wake it
    const open = this.open;
    if (open) t = Math.max(t, open.start);
    // An input that is not newer than the last one adds nothing (jitter between
    // two reads of the OS counter, a duplicate event): note its evidence, move on.
    const fresh = this.lastInputAt === null || t > this.lastInputAt;
    // A not-newer input cannot restart activity that has already lapsed.
    if (!fresh && open?.state !== "ACTIVE") return;
    if (fresh) this.lastInputAt = t;

    if (open?.state === "ACTIVE") {
      open.evidence.add(INPUT_EVIDENCE[kind]);
    } else {
      if (open) this.closeOpen(t);
      this.open = {
        state: "ACTIVE",
        start: t,
        evidence: new Set([INPUT_EVIDENCE[kind]]),
        taskId: this.taskId,
      };
    }
    if (now > t) this.advance(now);
  }

  /** Time passed with nothing to report. Call regularly; it is what ends ACTIVE. */
  tick(now: number): void {
    if (!this.started || !this.observing) return;
    this.advance(Math.max(now, this.clock));
  }

  /** Lock, suspend or a declared break begins. */
  pause(reason: AwayReason, at: number): void {
    if (!this.started) return;
    const t = this.settle(at);
    const had = this.pauses.has(reason);
    this.pauses.add(reason);
    if (!this.observing) return;
    if (this.open?.state === "AWAY") {
      // A declared break must stay visible even if the machine also locked.
      if (reason === "break" && this.open.reason !== "break" && !had) {
        this.closeOpen(t);
        this.openAway("break", t);
      }
      return;
    }
    this.endObservation(t);
    this.openAway(reason, t);
  }

  /**
   * The matching end. `asInput`: unlocking and ending a break are the person's own
   * doing, so they count as interaction; waking from suspend alone does not (a
   * scheduled wake is not a person).
   */
  resume(reason: AwayReason, at: number, asInput = false): void {
    if (!this.started || !this.pauses.has(reason)) return;
    const t = this.settle(at);
    this.pauses.delete(reason);
    if (this.isPaused || !this.observing) {
      // Still paused for another reason: relabel if the declared break just ended.
      if (this.open?.state === "AWAY" && this.open.reason === reason && this.isPaused) {
        this.closeOpen(t);
        this.openAway(this.strongestPause(), t);
      }
      return;
    }
    this.closeOpen(t);
    this.lastInputAt = asInput ? t : this.lastInputAt;
    if (asInput) {
      this.open = {
        state: "ACTIVE",
        start: t,
        evidence: new Set(["os_idle"]),
        taskId: this.taskId,
      };
    } else {
      this.openRest(t);
    }
  }

  /** Whether the window / tab can currently observe input at all. */
  setObserving(on: boolean, at: number): void {
    if (!this.started || on === this.observing) {
      return;
    }
    const t = this.settle(at);
    if (!on) {
      this.endObservation(t);
      this.observing = false;
      return;
    }
    this.observing = true;
    this.clock = Math.max(this.clock, t);
    if (this.isPaused) this.openAway(this.strongestPause(), t);
    else this.openRest(t);
  }

  /** The task being worked on, or null. An id only — never a title. */
  setTask(taskId: string | null, at: number): void {
    if (!this.started || taskId === this.taskId) {
      this.taskId = taskId;
      return;
    }
    const t = this.settle(at);
    this.taskId = taskId;
    if (this.open?.state === "ACTIVE") this.splitOpen(t);
  }

  // ── internals ─────────────────────────────────────────────────────────────

  /** Advance to `at` (never backwards) and return the effective time. */
  private settle(at: number): number {
    const t = Math.max(at, this.floor, this.clock);
    if (this.started && this.observing) this.advance(t);
    else this.clock = t;
    return t;
  }

  private advance(now: number): void {
    const prev = this.clock;
    if (now < prev) return;
    const open = this.open;
    if (open && !this.isPaused && prev > 0 && now - prev > OBSERVATION_GAP_MS) {
      // The process was not running (or not scheduled) for this long. Close what
      // we knew at the last tick and leave the gap unclaimed.
      this.endObservation(prev);
      this.clock = now;
      this.floor = Math.max(this.floor, prev);
      this.openRest(now);
      return;
    }
    this.clock = now;
    if (!open) return;
    if (
      open.state === "ACTIVE" &&
      !this.isPaused &&
      this.lastInputAt !== null &&
      now - this.lastInputAt >= this.cfg.idleThresholdMs
    ) {
      const end = Math.max(this.lastInputAt, open.start);
      this.closeOpen(end);
      this.openRest(end);
    }
    this.rollover(now);
  }

  /** Cut over-long intervals. ACTIVE is cut only up to its last input. */
  private rollover(now: number): void {
    for (let guard = 0; guard < 1_000 && this.open; guard++) {
      const open = this.open;
      const limit =
        open.state === "ACTIVE" ? this.cfg.maxIntervalMs : this.cfg.maxIntervalMs * REST_ROLLOVER_FACTOR;
      if (now - open.start < limit) return;
      let end: number;
      if (open.state === "ACTIVE") {
        end = Math.min(this.lastInputAt ?? open.start, open.start + limit);
        if (end <= open.start) return; // nothing committed yet; wait for input
      } else {
        end = Math.min(now, open.start + limit);
      }
      const next = this.cloneForRollover(open, end);
      this.closeOpen(end);
      this.open = next;
    }
  }

  private cloneForRollover(open: Open, at: number): Open {
    return {
      ...open,
      start: at,
      evidence: new Set(open.evidence),
      taskId: open.state === "ACTIVE" ? this.taskId : open.taskId,
    };
  }

  /**
   * Observation of this person is ending at `at` (stop, lock/suspend, the tab
   * hiding, a frozen process). ACTIVE ends at the LAST INPUT, exactly as it does
   * when the engine keeps running and the idle threshold later lapses: the quiet
   * time since then was observed with no input, so it is rest, never activity.
   * (Closing ACTIVE at `at` instead credited up to a whole idle threshold of
   * silence as active at the end of every session — measured in Phase 7: 300 s
   * ACTIVE for a person who typed for 58 s.)
   */
  private endObservation(at: number): void {
    const open = this.open;
    if (open?.state === "ACTIVE" && this.lastInputAt !== null && this.lastInputAt < at) {
      const end = Math.max(this.lastInputAt, open.start);
      this.closeOpen(end);
      this.openRest(end);
    }
    this.closeOpen(at);
  }

  /** Close the open interval and reopen the same kind at `at` (a context changed). */
  private splitOpen(at: number): void {
    const open = this.open;
    if (!open || this.isPaused || !this.observing) return;
    if (open.state === "ACTIVE") {
      const next = this.cloneForRollover(open, at);
      this.closeOpen(at);
      this.open = next;
    } else {
      this.closeOpen(at);
      this.openRest(at);
    }
  }

  private openRest(at: number): void {
    if (this.cfg.emitIdle) {
      this.open = {
        state: "IDLE",
        start: at,
        evidence: new Set(this.cfg.osValidatedIdle ? ["os_idle"] : []),
        taskId: null,
      };
    } else {
      this.open = null;
    }
  }

  private openAway(reason: AwayReason, at: number): void {
    this.open = {
      state: "AWAY",
      start: at,
      evidence: new Set([reason]),
      reason,
      taskId: null,
    };
  }

  private strongestPause(): AwayReason {
    for (const r of ["break", "suspend", "lock", "quit"] as const) if (this.pauses.has(r)) return r;
    return "lock";
  }

  /** Emit the open interval ending at `end` (if long enough) and clear it. */
  private closeOpen(end: number): void {
    const open = this.open;
    this.open = null;
    if (!open) return;
    const stop = Math.max(end, open.start);
    this.floor = Math.max(this.floor, stop);
    if (stop - open.start < this.cfg.minIntervalMs) return;
    const evidence = new Set(open.evidence);
    const state: ClientActivityState =
      open.state === "ACTIVE" && open.taskId ? "FOCUS" : open.state;
    const interval: ActivityInterval = {
      id: this.deps.newId(),
      state,
      source: "cursor_primary",
      startedAt: open.start,
      endedAt: stop,
      confidence: confidenceFor(open.state, evidence, open.reason),
      evidence: [...evidence].sort(),
    };
    if (open.state === "ACTIVE" && open.taskId) interval.taskId = open.taskId;
    if (open.reason) interval.reason = open.reason;
    this.deps.onInterval(interval);
  }
}
