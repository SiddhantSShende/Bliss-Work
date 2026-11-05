import { ApiError } from "@taskboard/shared";

/**
 * Query retry policy.
 *
 * ── What went wrong with one flat policy ─────────────────────────────────────
 * Every query used to share "any non-ApiError is a network failure: 5 retries,
 * 0.5 → 8 s backoff". Measured, a request that could not leave the machine was
 * attempted at 0.1, 0.6, 1.6, 3.6, 7.7 and 15.7 s — the module sat in its
 * loading state for 15.5 s. The same rule also:
 *   - retried deterministic failures: a body that was not JSON (SyntaxError from
 *     a captive portal or proxy page), and this client's own "response failed
 *     validation / exceeded a size limit", which it raises as a 502;
 *   - retried a 30 s client timeout twice (a hung connection pended ~90 s);
 *   - never honoured Retry-After on a 429;
 *   - used no jitter, so every query that failed together retried together.
 *
 * ── What it is now ───────────────────────────────────────────────────────────
 * Failures are classified, and each class has its own bounded budget:
 *
 *   permanent     no retry. 4xx (400/401/403/404/409/422…), anything this client
 *                 raised itself (`ApiError.local`), non-network exceptions.
 *                 401 is NOT handled here: ApiClient refreshes the token once
 *                 and replays the request before the error ever reaches a query.
 *   transport     `fetch` rejected (offline, DNS, connection reset). A transition
 *                 (Wi-Fi ↔ ethernet, VPN, wake) lasts seconds, so interactive
 *                 queries get ~3 s of quick retries; background ones, which
 *                 nobody is waiting on, keep a patient ~15 s.
 *   timeout       ApiClient's own 30 s abort (408). The user has already waited
 *                 30 s; interactive queries do not wait another 30. Background: one.
 *   rate-limited  429, only when the server's Retry-After fits a short wait.
 *   server        500 once; 502/503/504 a bounded few times; other 5xx never.
 *
 * Retrying stops mattering once the budget is spent: the query lands in `error`,
 * and `refetchOnWindowFocus` (errored queries only — see appQueryClient), the
 * browser's `online` event, remounting, and the shell's "Retry now" all bring it
 * back without a timer burning in the background.
 *
 * Delays use "equal jitter" — half fixed, half random — so a burst of failures
 * spreads out, and a global budget caps total retries across ALL queries, so an
 * outage that fails fifty queries cannot become fifty retry loops.
 *
 * Mutations are not here: they default to `retry: 0` (App.tsx) because a write
 * may have landed before the response was lost; idempotency is the server's job.
 */

export type FailureKind = "permanent" | "transport" | "timeout" | "rate-limited" | "server";

/** What a retry-capable caller is allowed to spend, per failure kind. */
interface Budget {
  transport: number;
  timeout: number;
  rateLimited: number;
  /** 502 / 503 / 504 */
  gateway: number;
  baseMs: { transport: number; server: number };
  capMs: { transport: number; server: number };
  /** A Retry-After longer than this is not worth waiting for here. */
  maxRetryAfterMs: number;
}

/** Someone is looking at a loading state: fail fast, recover on events. */
const INTERACTIVE: Budget = {
  transport: 3,
  timeout: 0,
  rateLimited: 1,
  gateway: 2,
  baseMs: { transport: 500, server: 300 },
  capMs: { transport: 4_000, server: 2_000 },
  maxRetryAfterMs: 10_000,
};

/** Nobody is waiting (badges, polls): patience is free, hammering is not. */
const BACKGROUND: Budget = {
  transport: 4,
  timeout: 1,
  rateLimited: 2,
  gateway: 2,
  baseMs: { transport: 1_000, server: 1_000 },
  capMs: { transport: 8_000, server: 8_000 },
  maxRetryAfterMs: 30_000,
};

// What `fetch` rejects with when the request never produced a response. Chromium
// (Electron, Chrome, Edge): "Failed to fetch"; WebKit: "Load failed"; Firefox:
// "NetworkError when attempting to fetch resource". A TypeError that matches none
// of these is a bug in our code, which asking again will not fix.
const NETWORK_FAILURE = /failed to fetch|networkerror|load failed|network request failed|fetch failed|err_[a-z_]+/i;

/** No HTTP response: `fetch` itself rejected (DNS, offline, connection reset, …). */
export function isTransportError(error: unknown): boolean {
  return error instanceof TypeError && NETWORK_FAILURE.test(error.message);
}

export function classifyFailure(error: unknown): FailureKind {
  if (isTransportError(error)) return "transport";
  if (!(error instanceof ApiError) || error.local) return "permanent";
  if (error.status === 408) return "timeout";
  if (error.status === 429) return "rate-limited";
  if (error.status >= 500) return "server";
  return "permanent";
}

// ── Global retry budget ──────────────────────────────────────────────────────
/** At most this many retries, across every query, per window. */
const BUDGET_MAX_RETRIES = 24;
const BUDGET_WINDOW_MS = 10_000;
let retryStamps: number[] = [];

/** Spend one retry from the shared budget. False means "storm: surface the error". */
function takeRetry(now: number): boolean {
  retryStamps = retryStamps.filter((t) => now - t < BUDGET_WINDOW_MS);
  if (retryStamps.length >= BUDGET_MAX_RETRIES) return false;
  retryStamps.push(now);
  return true;
}

/** Test seam: forget what has been spent. */
export function resetRetryBudget(): void {
  retryStamps = [];
}

// ── Decision + delay ─────────────────────────────────────────────────────────
function allowedByKind(budget: Budget, failureCount: number, error: unknown): boolean {
  switch (classifyFailure(error)) {
    case "transport":
      return failureCount < budget.transport;
    case "timeout":
      return failureCount < budget.timeout;
    case "rate-limited": {
      const wait = (error as ApiError).retryAfterMs;
      return failureCount < budget.rateLimited && (wait === undefined || wait <= budget.maxRetryAfterMs);
    }
    case "server": {
      const status = (error as ApiError).status;
      if (status === 500) return failureCount < 1;
      return (status === 502 || status === 503 || status === 504) && failureCount < budget.gateway;
    }
    default:
      return false;
  }
}

/** Half fixed, half random: bounded below (so it does back off) and spread out. */
function equalJitter(ms: number, random: () => number): number {
  return ms / 2 + (ms / 2) * random();
}

function delayFor(budget: Budget, attempt: number, error: unknown, random: () => number): number {
  const kind = classifyFailure(error);
  if (kind === "rate-limited") {
    // The server said when. Honour it, plus a little spread so clients that were
    // all told "1" do not all return in the same millisecond.
    const hinted = (error as ApiError).retryAfterMs;
    return (hinted ?? 1_000) + random() * 250;
  }
  const side = kind === "transport" ? "transport" : "server";
  const exp = Math.min(budget.baseMs[side] * 2 ** attempt, budget.capMs[side]);
  return equalJitter(exp, random);
}

function makePolicy(budget: Budget) {
  return {
    retry: (failureCount: number, error: unknown): boolean =>
      allowedByKind(budget, failureCount, error) && takeRetry(Date.now()),
    retryDelay: (attempt: number, error: unknown, random: () => number = Math.random): number =>
      delayFor(budget, attempt, error, random),
  };
}

const interactive = makePolicy(INTERACTIVE);
const background = makePolicy(BACKGROUND);

/** Default for every query: someone is watching a loading state. Also mobile's. */
export const shouldRetryQuery = interactive.retry;
export const queryRetryDelay = interactive.retryDelay;

/** For queries nobody waits on — unread badges, availability polls. */
export const shouldRetryBackgroundQuery = background.retry;
export const backgroundQueryRetryDelay = background.retryDelay;
