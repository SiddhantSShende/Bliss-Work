import type { PowerSource } from "./activity-tracker";

/**
 * What the renderer's cursor-activity engine needs from the operating system,
 * and nothing more: how long since the last keyboard/pointer input, whether the
 * screen is locked, and the lock/suspend transitions it may have missed.
 *
 * Main reads no input and records nothing about it. `getSystemIdleTime()` is a
 * single number from the OS ("last input N seconds ago"); there are no hooks, no
 * positions, no key codes. The renderer asks (`activity:os-input`) from its own
 * timer — the same pull model as the span outbox — so a window that is hidden,
 * reloading or signed out simply is not asking and nothing is sent anywhere.
 *
 * Signals are kept in a small ring so a transition that happens between two polls
 * still reaches the engine with its real time, and are discarded once stale: a
 * lock from hours ago must not pause whoever signs in next.
 */
export const MAX_SIGNALS = 32;
/** A signal older than this when it is sampled is history, not news. */
export const SIGNAL_TTL_MS = 10 * 60_000;

type Signal = "lock-screen" | "unlock-screen" | "suspend" | "resume";
const SIGNALS: Signal[] = ["lock-screen", "unlock-screen", "suspend", "resume"];

export interface OsInputSample {
  idleSeconds: number;
  locked: boolean;
  signals: { signal: Signal; at: number }[];
}

export interface OsInputSampler {
  sample(): OsInputSample;
  dispose(): void;
}

export interface OsInputDeps {
  power: PowerSource;
  readIdleSeconds: () => number;
  now: () => number;
}

export function createOsInputSampler({ power, readIdleSeconds, now }: OsInputDeps): OsInputSampler {
  let pending: { signal: Signal; at: number }[] = [];
  let locked = false;
  let listeners: (readonly [Signal, () => void])[] | null = null;

  // Attached on the first sample, not at construction: Electron's powerMonitor
  // cannot be used before the app's `ready`, and the first sample can only come
  // from a renderer, which exists only after it. (activity-tracker.ts defers its
  // listeners to start() for the same reason.)
  const attach = () => {
    listeners = SIGNALS.map((signal) => {
      const listener = () => {
        if (signal === "lock-screen") locked = true;
        if (signal === "unlock-screen") locked = false;
        pending.push({ signal, at: now() });
        if (pending.length > MAX_SIGNALS) pending = pending.slice(-MAX_SIGNALS);
      };
      power.on(signal, listener);
      return [signal, listener] as const;
    });
  };

  return {
    sample() {
      if (!listeners) attach();
      const t = now();
      const signals = pending.filter((s) => t - s.at < SIGNAL_TTL_MS);
      pending = [];
      return { idleSeconds: Math.max(0, readIdleSeconds()), locked, signals };
    },
    dispose() {
      for (const [signal, listener] of listeners ?? []) power.removeListener(signal, listener);
      listeners = null;
    },
  };
}
