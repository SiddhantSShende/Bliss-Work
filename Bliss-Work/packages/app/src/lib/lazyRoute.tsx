import { lazy, type ComponentType, type JSX, type LazyExoticComponent } from "react";
import { logger } from "@taskboard/shared";
import { LoadTimeoutError, withLoadTimeout } from "./withLoadTimeout";
import { reloadForStaleChunk, runInBackground } from "./chunkReloadRecovery";
import { startTiming } from "./navPerf";

/**
 * How long a route chunk gets before it is reported as stuck rather than slow.
 * It is a failure REPORT, not a recovery action: see {@link ChunkLoadError}.
 * (A cold chunk over file:// or a warm HTTP cache lands in single-digit to
 * low-hundreds of milliseconds; anything near this is a stall, not a big file.)
 */
export const ROUTE_CHUNK_TIMEOUT_MS = 15_000;

/**
 * A route chunk that did not arrive.
 *
 *   timeout — still in flight when the deadline passed. The `import()` is NOT
 *             cancelled and may yet complete, so asking again (a new
 *             `lazyRoute` attempt re-awaits the same module-map entry) is safe
 *             and cheap. Reloading the page would throw away every other
 *             module, the query cache and any call in progress to re-run the
 *             same fetch.
 *   failed  — the fetch or evaluation errored. Chromium caches a failed module
 *             for the life of the document, so asking again in place cannot
 *             succeed; only a new document can (a stale deploy's removed chunk
 *             is the usual cause). That is the one case that reloads.
 */
export class ChunkLoadError extends Error {
  constructor(
    readonly chunk: string,
    readonly kind: "timeout" | "failed",
    readonly elapsedMs: number,
    options?: { cause?: unknown },
  ) {
    super(
      kind === "timeout"
        ? `Timed out loading ${chunk} after ${Math.round(elapsedMs)}ms`
        : `Failed to load ${chunk}: ${options?.cause instanceof Error ? options.cause.message : String(options?.cause)}`,
      options,
    );
    this.name = "ChunkLoadError";
  }
}

const loaders = new Map<string, () => Promise<unknown>>();
/** Per route: forget a failed attempt so the next mount makes a fresh one. */
const forgetFailure = new Map<string, () => void>();

/**
 * Let every route whose chunk failed or timed out try again on its next mount.
 *
 * Deliberately NOT done at failure time: React re-renders a component once,
 * synchronously, after it throws, and a fresh attempt started there replaces the
 * error before any boundary sees it — the failure would never surface, and each
 * "retry" would arm another 15 s timer. So the failed attempt stays put until
 * something that knows the user has moved on (Retry, leaving the page) asks for
 * a new one. Cheap when nothing failed.
 */
export function resetFailedChunks(): void {
  for (const forget of forgetFailure.values()) forget();
}

/**
 * `React.lazy` for a NAMED export.
 *
 * Every route in this app is a named export, and React.lazy resolves a module's
 * `default` — so each one needs the same `.then(m => ({ default: m.X }))`
 * adapter. Taking the export name as a string keeps that adapter in one place;
 * the `Record<string, ComponentType<P>>` constraint still makes a name that is
 * not a component export of that module a type error. Chunk naming is left to
 * Rollup, so `Settings.tsx` becomes `Settings-<hash>.js`.
 *
 * ── Why the returned component can swap its inner `lazy` ────────────────────
 * React caches a settled lazy for good, REJECTION included, so a lazy that
 * failed once re-throws the same error on every later render — the route would
 * stay broken until the page reloaded. {@link resetFailedChunks} builds a fresh
 * `lazy` for the next mount; the error boundary's Retry (or navigating away and
 * back) calls it, so those genuinely try again.
 *
 * ── Failure policy ──────────────────────────────────────────────────────────
 * A timeout throws and does nothing else (see ChunkLoadError). Any other
 * failure throws too, and also takes the stale-deploy recovery
 * (chunkReloadRecovery.ts: reload once, loop-guarded), since nothing in-page
 * can fix a cached failed module.
 */
export function lazyRoute<P extends object, K extends string>(
  load: () => Promise<Record<K, ComponentType<P>>>,
  name: K,
): ComponentType<P> {
  loaders.set(name, load);

  const create = (): LazyExoticComponent<ComponentType<P>> =>
    lazy(async () => {
      const done = startTiming(`chunk:${name}`);
      try {
        const mod = await withLoadTimeout(load(), ROUTE_CHUNK_TIMEOUT_MS, `Timed out loading ${name}`);
        done(true);
        return { default: mod[name] as ComponentType<P> };
      } catch (cause) {
        const ms = done(false);
        failed = true;
        const timedOut = cause instanceof LoadTimeoutError;
        if (!timedOut) reloadForStaleChunk();
        throw new ChunkLoadError(name, timedOut ? "timeout" : "failed", ms, { cause });
      }
    });

  let failed = false;
  let Current = create();
  forgetFailure.set(name, () => {
    if (!failed) return;
    failed = false;
    Current = create();
  });
  return function LazyRoute(props: P) {
    return <Current {...(props as P & JSX.IntrinsicAttributes)} />;
  };
}

/** Let the shell's own first requests go out before any warm-up starts. */
const PREFETCH_START_DELAY_MS = 2_000;
/** A warm-up that has not landed by now is abandoned so it cannot hold up the queue. */
const PREFETCH_TIMEOUT_MS = 5_000;

/**
 * Warm the chunks behind the rail while the machine is idle, so the first visit
 * to a module costs what the second does (a module-map hit, ~0.3 ms measured,
 * against 4–115 ms cold over file:// on the same build).
 *
 * Starts after a short delay, goes one chunk at a time, and yields to the
 * browser between chunks, so it never competes with the first paint or a click.
 * Silent on failure: nobody is waiting on this, so a miss must not reload the
 * app or surface an error — the real navigation reports it if the chunk really
 * is unreachable. Skipped entirely when the user asked the browser to save data.
 * Returns a cancel function for the effect cleanup.
 */
export function prefetchRoutes(names: readonly string[]): () => void {
  const saveData = (navigator as Navigator & { connection?: { saveData?: boolean } }).connection?.saveData;
  if (saveData) return () => {};

  let cancelled = false;
  const idle: (cb: () => void) => void =
    typeof requestIdleCallback === "function"
      ? (cb) => requestIdleCallback(cb, { timeout: 2_000 })
      : (cb) => setTimeout(cb, 200);

  const next = (i: number) => {
    if (cancelled || i >= names.length) return;
    idle(() => {
      const load = loaders.get(names[i]!);
      if (cancelled || !load) return next(i + 1);
      runInBackground(() => withLoadTimeout(load(), PREFETCH_TIMEOUT_MS, `Timed out warming ${names[i]}`))
        .catch((e: unknown) => logger.debug(`[prefetch] ${names[i]} skipped`, e))
        .finally(() => next(i + 1));
    });
  };
  const start = setTimeout(() => next(0), PREFETCH_START_DELAY_MS);
  return () => {
    cancelled = true;
    clearTimeout(start);
  };
}
