/**
 * Every threshold the activity engine uses, in one place. Nothing else in the
 * app may hardcode an idle or debounce number: read it from here, or from the
 * org's setting (telemetry-svc /telemetry/settings) which overrides
 * `idleThresholdMs` for everyone in the org.
 */
export interface ActivityEngineConfig {
  /** No meaningful input for this long and the person is idle. */
  idleThresholdMs: number;
  /**
   * An unbroken state is closed and reopened this often. It bounds what a crash
   * can lose and keeps every interval small. Rollover never commits time past
   * the last input.
   */
  maxIntervalMs: number;
  /** Shorter stretches are noise (a click is not a work session) and are dropped. */
  minIntervalMs: number;
  /**
   * Minimum gap between two accepted inputs of the same kind. The DOM source
   * applies it before the engine ever sees an event, so a 1000 Hz mouse costs
   * one comparison per event and one engine call per second.
   */
  inputThrottleMs: number;
  /** Pointer travel (in CSS pixels, summed) that counts as meaningful movement… */
  pointerMinDistancePx: number;
  /** …when it happens inside this window. Jitter and a brushed desk stay below it. */
  pointerWindowMs: number;
  /**
   * Whether this engine may report IDLE. False for the desktop renderer, whose
   * window cannot see input that goes to other applications — the main-process
   * OS engine is the authority on idleness there, and a window-only IDLE would
   * contradict it.
   */
  emitIdle: boolean;
  /** Whether idle is validated by the OS counter (tags IDLE with `os_idle`). */
  osValidatedIdle: boolean;
}

export const DEFAULT_ACTIVITY_CONFIG: Readonly<ActivityEngineConfig> = Object.freeze({
  idleThresholdMs: 5 * 60_000,
  maxIntervalMs: 5 * 60_000,
  minIntervalMs: 1_000,
  inputThrottleMs: 1_000,
  pointerMinDistancePx: 32,
  pointerWindowMs: 1_000,
  emitIdle: true,
  osValidatedIdle: false,
});

/** The org may tune the idle threshold within this range (seconds). */
export const IDLE_THRESHOLD_BOUNDS_S = { min: 60, max: 3600 } as const;

const clamp = (n: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, n));

/** Merge overrides over the defaults and clamp every number into a sane range. */
export function resolveActivityConfig(
  overrides: Partial<ActivityEngineConfig> = {},
): ActivityEngineConfig {
  const merged = { ...DEFAULT_ACTIVITY_CONFIG, ...overrides };
  const finite = (n: number, fallback: number) => (Number.isFinite(n) ? n : fallback);
  return {
    idleThresholdMs: clamp(
      finite(merged.idleThresholdMs, DEFAULT_ACTIVITY_CONFIG.idleThresholdMs),
      IDLE_THRESHOLD_BOUNDS_S.min * 1000,
      IDLE_THRESHOLD_BOUNDS_S.max * 1000,
    ),
    maxIntervalMs: clamp(finite(merged.maxIntervalMs, 300_000), 30_000, 30 * 60_000),
    minIntervalMs: clamp(finite(merged.minIntervalMs, 1_000), 0, 60_000),
    inputThrottleMs: clamp(finite(merged.inputThrottleMs, 1_000), 0, 60_000),
    pointerMinDistancePx: clamp(finite(merged.pointerMinDistancePx, 32), 1, 2_000),
    pointerWindowMs: clamp(finite(merged.pointerWindowMs, 1_000), 50, 10_000),
    emitIdle: merged.emitIdle,
    osValidatedIdle: merged.osValidatedIdle,
  };
}
