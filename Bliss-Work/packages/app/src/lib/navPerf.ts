import { logger } from "@taskboard/shared";

/**
 * Module-navigation timing.
 *
 * "Switching modules feels slow" is not one number: it is click → route chunk
 * fetched and evaluated → route committed, and a stalled chunk looks identical
 * to a slow API from the user's chair. This records the stages we can attribute
 * without a profiler attached, so a slow machine can say WHICH one it was.
 *
 *   chunk:<Name>        `import()` of one route chunk, start → settled (ok or not)
 *   nav:<m>             rail click → the module's page committed ("module shell visible")
 *   nav:<m>:firstRequest  rail click → first non-background query starts
 *   nav:<m>:firstData     rail click → first non-background query succeeds
 *                         (the nearest generic proxy for "first meaningful content")
 *   nav:<m>:settled       rail click → page committed AND every query it started
 *                         has settled ("interactive": nothing left loading)
 *   query:<m>:<key>     one query, fetch start → settled; `retries` counts the
 *                       failed attempts inside it (a 15 s wait shows up as 3-5
 *                       retries here, not as a slow chunk)
 *
 * <m> is the module that was active when the query started; <key> is only the
 * query key's first segment (`tasks`, `unreadCounts`). Never a URL, parameter,
 * id, token or payload.
 *
 * Every sample is also a `performance.measure` (visible in DevTools' Performance
 * panel under Timings) and lands in a bounded in-memory ring. From a packaged
 * app's DevTools console:
 *
 *   __bwNavPerf.summary()   // count / p50 / p95 / p99 per name
 *   __bwNavPerf.entries()   // raw samples
 *
 * Nothing leaves the machine. A sample slower than SLOW_MS is also logged, so
 * a stall is visible without anyone having to ask for the console.
 */

const MAX_SAMPLES = 300;
/** Beyond this a navigation is slow enough to be worth a log line. */
const SLOW_MS = 1_000;
/** A click that never committed (stalled, then errored) is forgotten after this,
 *  so it cannot be paired with an unrelated commit minutes later. */
const STALE_NAV_MS = 60_000;
/**
 * A query that starts this long after the module's page committed is not what the
 * click cost. Mount-time queries start in the commit's own effect phase (single-digit
 * ms later); a page that waterfalls (needs one answer before it can ask the next)
 * still starts the second query within a round trip. Anything later is a poll, a
 * refetch, a socket-driven invalidation or the user doing something else — and
 * attributing it produced "nav:settings:firstRequest slow after 21262ms" for a
 * Settings page that makes NO request on mount: the "first request" was simply the
 * first unrelated query that happened to start in the next half minute. The query's
 * own `query:<m>:<key>` sample is unaffected.
 */
const ATTRIBUTION_WINDOW_MS = 3_000;

export interface NavPerfSample {
  name: string;
  ms: number;
  ok: boolean;
  /** Failed attempts retried inside this sample (queries only). */
  retries?: number;
  /** `performance.now()` when the sample ended. */
  at: number;
}

const samples: NavPerfSample[] = [];
const pendingNav = new Map<string, number>();

const now = () => (typeof performance !== "undefined" ? performance.now() : Date.now());

function push(name: string, start: number, ok: boolean, retries?: number): number {
  const end = now();
  const ms = end - start;
  samples.push({ name, ms, ok, at: end, ...(retries ? { retries } : {}) });
  if (samples.length > MAX_SAMPLES) samples.shift();
  try {
    performance.measure(`bw:${name}`, { start, end });
  } catch {
    // No User Timing (or an exotic embedder): the ring above still has it.
  }
  if (!ok || ms >= SLOW_MS) {
    logger.warn(`[navPerf] ${name} ${ok ? "slow" : "FAILED"} after ${Math.round(ms)}ms${retries ? ` (${retries} retries)` : ""}`);
  }
  return ms;
}

/** Start timing `name`; call the result with `ok` when it settles. */
export function startTiming(name: string): (ok: boolean) => number {
  const start = now();
  return (ok) => push(name, start, ok);
}

/** The navigation currently being timed, for the phases that follow its commit. */
interface NavRun {
  module: string;
  start: number;
  committed: boolean;
  /** `performance.now()` of the commit (0 until then). */
  committedAt: number;
  firstRequest: boolean;
  firstData: boolean;
  settled: boolean;
  inflight: Set<string>;
}
let run: NavRun | null = null;
let activeModule = "";

/** The module whose page is on screen (or about to be): what a query that starts
 *  now is attributed to. */
export function setActiveModule(module: string): void {
  activeModule = module;
}

/** A rail click. Paired with {@link endNav} when the section's content commits. */
export function beginNav(section: string): void {
  const start = now();
  pendingNav.set(section, start);
  run = { module: section, start, committed: false, committedAt: 0, firstRequest: false, firstData: false, settled: false, inflight: new Set() };
}

/** The section's content committed. A no-op if no click began it (deep link, back button). */
export function endNav(section: string): void {
  const start = pendingNav.get(section);
  if (start === undefined) return;
  pendingNav.delete(section);
  if (now() - start > STALE_NAV_MS) return;
  push(`nav:${section}`, start, true);
  if (run?.module === section) {
    run.committed = true;
    run.committedAt = now();
    maybeSettled(run);
  }
}

function maybeSettled(r: NavRun): void {
  if (r.settled || !r.committed || r.inflight.size > 0) return;
  r.settled = true;
  push(`nav:${r.module}:settled`, r.start, true);
}

/** A non-background query began fetching. `id` is its hash — never recorded. */
export function queryStarted(id: string): void {
  if (!run || run.module !== activeModule) return;
  // A query that starts minutes after the click (a refetch on a screen the user
  // has simply been sitting on) is not what the click cost. Recording it as
  // `firstRequest` produced "nav:settings:firstRequest SLOW after 469187ms" for a
  // module that had been idle for eight minutes. Same rule as endNav: a click
  // older than STALE_NAV_MS is forgotten. The query's own `query:<m>:<key>`
  // sample is unaffected — it is recorded from the query, not the click.
  if (now() - run.start > STALE_NAV_MS) {
    run = null;
    return;
  }
  if (run.committed && now() - run.committedAt > ATTRIBUTION_WINDOW_MS) return; // not this navigation's
  run.inflight.add(id);
  if (!run.firstRequest) {
    run.firstRequest = true;
    push(`nav:${run.module}:firstRequest`, run.start, true);
  }
}

/** A query settled. `key` is the sanitised first key segment. */
export function queryFinished(id: string, key: string, startedAt: number, ok: boolean, retries: number): void {
  push(`query:${activeModule || "shell"}:${key}`, startedAt, ok, retries);
  if (!run) return;
  if (ok && !run.firstData && run.inflight.has(id)) {
    run.firstData = true;
    push(`nav:${run.module}:firstData`, run.start, true);
  }
  if (run.inflight.delete(id)) maybeSettled(run);
}

function percentile(sorted: number[], p: number): number {
  return sorted[Math.min(sorted.length - 1, Math.floor(p * sorted.length))]!;
}

export function summarize(list: readonly NavPerfSample[] = samples) {
  const byName = new Map<string, NavPerfSample[]>();
  for (const s of list) byName.set(s.name, [...(byName.get(s.name) ?? []), s]);
  return [...byName].map(([name, group]) => {
    const ms = group.map((s) => s.ms).sort((a, b) => a - b);
    return {
      name,
      count: group.length,
      failed: group.filter((s) => !s.ok).length,
      retries: group.reduce((n, s) => n + (s.retries ?? 0), 0),
      p50: Math.round(percentile(ms, 0.5)),
      p95: Math.round(percentile(ms, 0.95)),
      p99: Math.round(percentile(ms, 0.99)),
      max: Math.round(ms[ms.length - 1]!),
    };
  });
}

if (typeof window !== "undefined") {
  (window as unknown as { __bwNavPerf: unknown }).__bwNavPerf = {
    entries: () => [...samples],
    summary: () => summarize(),
  };
}
