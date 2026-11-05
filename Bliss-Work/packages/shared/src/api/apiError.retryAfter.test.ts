import { describe, expect, it } from "vitest";
import { ApiError, parseRetryAfter } from "./client";

describe("parseRetryAfter", () => {
  it("reads delta-seconds", () => {
    expect(parseRetryAfter("2")).toBe(2_000);
    expect(parseRetryAfter(" 30 ")).toBe(30_000);
    expect(parseRetryAfter("0")).toBe(0);
  });

  it("reads an HTTP date relative to now", () => {
    const now = Date.parse("2026-11-04T12:00:00Z");
    expect(parseRetryAfter("Wed, 04 Nov 2026 12:00:05 GMT", now)).toBe(5_000);
  });

  it("treats absent, past or garbage values as no hint", () => {
    expect(parseRetryAfter(null)).toBeUndefined();
    expect(parseRetryAfter("")).toBeUndefined();
    expect(parseRetryAfter("soon")).toBeUndefined();
    expect(parseRetryAfter("-5")).toBeUndefined();
    expect(parseRetryAfter("Wed, 04 Nov 2026 11:59:00 GMT", Date.parse("2026-11-04T12:00:00Z"))).toBeUndefined();
  });
});

describe("ApiError.fromResponse", () => {
  it("carries the server's Retry-After and request id", async () => {
    const res = new Response(JSON.stringify({ error: { code: "rate_limited", message: "slow down" } }), {
      status: 429,
      headers: { "retry-after": "3", "x-request-id": "req-1" },
    });
    const err = await ApiError.fromResponse(res);
    expect(err.status).toBe(429);
    expect(err.retryAfterMs).toBe(3_000);
    expect(err.requestId).toBe("req-1");
    expect(err.local).toBe(false);
  });

  it("has no retry hint, and is not 'local', when the server sent neither", async () => {
    const err = await ApiError.fromResponse(new Response("", { status: 503 }));
    expect(err.retryAfterMs).toBeUndefined();
    expect(err.local).toBe(false);
  });
});
