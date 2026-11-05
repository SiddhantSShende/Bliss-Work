import { beforeEach, describe, expect, it } from "vitest";
import { ApiError } from "@taskboard/shared";
import {
  backgroundQueryRetryDelay,
  classifyFailure,
  queryRetryDelay,
  resetRetryBudget,
  shouldRetryBackgroundQuery,
  shouldRetryQuery,
} from "./retryPolicy";

const http = (status: number, opts: ConstructorParameters<typeof ApiError>[2] = {}) => new ApiError(status, "x", opts);
const offline = () => new TypeError("Failed to fetch");
/** How many retries a query would be granted for this error. */
function retriesGranted(error: unknown, retry = shouldRetryQuery): number {
  let n = 0;
  while (retry(n, error)) n += 1;
  return n;
}

describe("retry policy — classification", () => {
  beforeEach(resetRetryBudget);

  it.each([400, 401, 403, 404, 409, 410, 422])("never retries HTTP %i", (status) => {
    expect(classifyFailure(http(status))).toBe("permanent");
    expect(retriesGranted(http(status))).toBe(0);
  });

  it("never retries what this client rejected itself, even though it reports 502", () => {
    expect(retriesGranted(http(502, { local: true }))).toBe(0);
  });

  it("never retries a body that was not JSON, or a bug", () => {
    expect(retriesGranted(new SyntaxError("Unexpected token < in JSON"))).toBe(0);
    expect(retriesGranted(new TypeError("Cannot read properties of undefined (reading 'x')"))).toBe(0);
    expect(retriesGranted(new Error("boom"))).toBe(0);
  });

  it.each(["Failed to fetch", "Load failed", "NetworkError when attempting to fetch resource.", "net::ERR_CONNECTION_RESET"])(
    "treats %j as a network failure",
    (message) => {
      expect(classifyFailure(new TypeError(message))).toBe("transport");
    },
  );
});

describe("retry policy — budgets", () => {
  beforeEach(resetRetryBudget);

  it("gives an interactive query ~3 quick transport retries, not 5", () => {
    expect(retriesGranted(offline())).toBe(3);
  });

  it("keeps background queries patient, but still bounded", () => {
    expect(retriesGranted(offline(), shouldRetryBackgroundQuery)).toBe(4);
  });

  it("does not wait out a second 30 s client timeout interactively (408)", () => {
    expect(retriesGranted(http(408))).toBe(0);
    expect(retriesGranted(http(408), shouldRetryBackgroundQuery)).toBe(1);
  });

  it("retries 500 once, 502/503/504 twice, other 5xx never", () => {
    expect(retriesGranted(http(500))).toBe(1);
    for (const s of [502, 503, 504]) expect(retriesGranted(http(s))).toBe(2);
    for (const s of [501, 505]) expect(retriesGranted(http(s))).toBe(0);
  });

  it("retries a 429 once, and only when Retry-After is short", () => {
    expect(retriesGranted(http(429))).toBe(1);
    expect(retriesGranted(http(429, { retryAfterMs: 2_000 }))).toBe(1);
    expect(retriesGranted(http(429, { retryAfterMs: 120_000 }))).toBe(0);
  });
});

describe("retry policy — delays", () => {
  it("waits for Retry-After on a 429 (plus a little spread)", () => {
    const d = queryRetryDelay(0, http(429, { retryAfterMs: 3_000 }), () => 0);
    expect(d).toBe(3_000);
    expect(queryRetryDelay(0, http(429, { retryAfterMs: 3_000 }), () => 1)).toBe(3_250);
  });

  it("backs off exponentially within equal-jitter bounds, capped", () => {
    const lo = (a: number) => queryRetryDelay(a, offline(), () => 0);
    const hi = (a: number) => queryRetryDelay(a, offline(), () => 1);
    expect([lo(0), hi(0)]).toEqual([250, 500]);
    expect([lo(1), hi(1)]).toEqual([500, 1000]);
    expect([lo(2), hi(2)]).toEqual([1000, 2000]);
    expect(hi(10)).toBe(4_000); // cap
  });

  it("an interactive transport failure is over in under 3.5 s in the worst case", () => {
    const worst = [0, 1, 2].reduce((sum, a) => sum + queryRetryDelay(a, offline(), () => 1), 0);
    expect(worst).toBeLessThanOrEqual(3_500);
  });

  it("background transport retries stay inside ~15 s", () => {
    const worst = [0, 1, 2, 3].reduce((sum, a) => sum + backgroundQueryRetryDelay(a, offline(), () => 1), 0);
    expect(worst).toBeLessThanOrEqual(15_000);
  });
});

describe("retry policy — storm control", () => {
  beforeEach(resetRetryBudget);

  it("stops granting retries once the shared budget is spent, across queries", () => {
    let granted = 0;
    for (let q = 0; q < 50; q++) if (shouldRetryQuery(0, offline())) granted += 1;
    expect(granted).toBe(24);
  });

  it("does not spend budget on errors it would not retry anyway", () => {
    for (let q = 0; q < 100; q++) shouldRetryQuery(0, http(404));
    expect(shouldRetryQuery(0, offline())).toBe(true);
  });
});
