/**
 * Upload progress that can never lie.
 *
 * WHY THE RAW NUMBERS CANNOT BE SHOWN AS-IS (root cause of "progress reaches 200%"):
 * React Native's Android networking layer reports `loaded` as the bytes OkHttp has
 * actually written, but `total` as `RequestBody.contentLength()`. For a multipart
 * file part that length comes from `InputStream.available()`
 * (RequestBodyUtil.create), which is only "how many bytes can be read without
 * blocking" — for a content:// stream (Android's photo/document pickers) that is
 * often a single buffer's worth, far below the real size. `loaded / total` then
 * runs past 1 (2, 3, …) while the file is still going out. The body is also
 * re-written from the start if OkHttp retries the call internally, so `loaded` can
 * even go backwards. The UI printed `Math.round(ratio * 100)` unclamped.
 *
 * What this does instead:
 *  - the denominator is the LARGEST trustworthy size we know: the reported total and
 *    the file's real size from the picker, whichever is bigger;
 *  - a `loaded` beyond every size we know means the total was wrong, so the bar is
 *    held just short of full rather than claiming completion;
 *  - the ratio only moves forward within one attempt, and starts again from 0 when a
 *    new attempt begins (loaded went backwards, or the caller restarts it);
 *  - it never returns 1: only the caller, after the server has actually answered 2xx,
 *    may show 100%.
 */

/** The highest value an in-flight upload may report. 1 is reserved for "the server confirmed it". */
export const MAX_IN_FLIGHT_RATIO = 0.99;

export interface ProgressTracker {
  /** Feed a raw (loaded, total) pair; returns the ratio to display, in [0, MAX_IN_FLIGHT_RATIO]. */
  update(loaded: number, total: number): number;
  /** A fresh attempt starts (a retry after a silent token refresh, say): begin again from 0. */
  restart(): void;
  /** The current ratio. */
  readonly ratio: number;
}

const finitePositive = (n: unknown): n is number => typeof n === 'number' && Number.isFinite(n) && n > 0;

/** @param expectedBytes the file's real size, when the picker reported it. */
export function createProgressTracker(expectedBytes?: number): ProgressTracker {
  let ratio = 0;
  let lastLoaded = 0;
  return {
    update(loaded: number, total: number): number {
      if (typeof loaded !== 'number' || !Number.isFinite(loaded) || loaded < 0) return ratio;
      // Fewer bytes than before: the body is being written again from the start.
      if (loaded < lastLoaded) {
        ratio = 0;
      }
      lastLoaded = loaded;

      const known = Math.max(finitePositive(total) ? total : 0, finitePositive(expectedBytes) ? expectedBytes : 0);
      if (known === 0) return ratio; // nothing to measure against: stay where we were
      const next = loaded > known ? MAX_IN_FLIGHT_RATIO : Math.min(MAX_IN_FLIGHT_RATIO, loaded / known);
      if (next > ratio) ratio = next;
      return ratio;
    },
    restart() {
      ratio = 0;
      lastLoaded = 0;
    },
    get ratio() {
      return ratio;
    },
  };
}

/** A whole percent for display, always within 0..100 whatever it is handed. */
export function percentOf(ratio: number): number {
  if (!Number.isFinite(ratio)) return 0;
  return Math.min(100, Math.max(0, Math.round(ratio * 100)));
}
