import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { BACKOFF_BASE_MS, BACKOFF_MAX_MS, TelemetryQueue, type FlushPayload } from "./telemetryQueue";

vi.mock("./telemetrySession", () => ({ setSessionId: vi.fn() }));

const ack = { sessionId: "s1" };

function queueWith(opts: {
  send?: (p: FlushPayload) => Promise<{ sessionId: string }>;
  isReady?: () => Promise<boolean>;
} = {}) {
  const send = vi.fn(opts.send ?? (async () => ack));
  const isReady = vi.fn(opts.isReady ?? (async () => true));
  const queue = new TelemetryQueue(send, "web", isReady);
  queue.push({ action: "route.enter", category: "navigation", occurredAt: new Date().toISOString() });
  return { queue, send, isReady };
}

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(new Date("2026-09-21T09:00:00Z"));
});
afterEach(() => vi.useRealTimers());

describe("TelemetryQueue readiness gate", () => {
  it("sends nothing and loses nothing while the gate says not ready", async () => {
    const { queue, send } = queueWith({ isReady: async () => false });

    expect(await queue.flush()).toBe(false);

    expect(send).not.toHaveBeenCalled();
    expect(queue.size).toBe(1);
  });

  it("does not consult the gate when there is nothing to send", async () => {
    const { queue, isReady } = queueWith();
    await queue.flush(); // drains the one queued event

    await queue.flush();

    expect(isReady).toHaveBeenCalledTimes(1);
  });

  it("treats a throwing gate as not ready instead of throwing", async () => {
    const { queue, send } = queueWith({
      isReady: async () => {
        throw new Error("boom");
      },
    });

    await expect(queue.flush()).resolves.toBe(false);
    expect(send).not.toHaveBeenCalled();
  });

  it("lets the goodbye through even when the gate says no", async () => {
    const { queue, send, isReady } = queueWith({ isReady: async () => false });

    expect(await queue.flush({ ended: true })).toBe(true);

    expect(send).toHaveBeenCalledOnce();
    expect(send.mock.calls[0]![0].ended).toBe(true);
    expect(isReady).not.toHaveBeenCalled();
  });

  it("stays single-flight while the gate is still pending", async () => {
    let release!: (ready: boolean) => void;
    const { queue, send } = queueWith({ isReady: () => new Promise<boolean>((r) => (release = r)) });

    const first = queue.flush();
    const second = await queue.flush();
    release(true);
    await first;

    expect(second).toBe(false);
    expect(send).toHaveBeenCalledOnce();
  });
});

describe("TelemetryQueue backoff", () => {
  it("does not retry inside the backoff window, then retries the same batch", async () => {
    // backOff() (see its own comment) subtracts up to 20% jitter so clients
    // that failed together don't retry in lockstep — so a real random draw
    // makes the exact BASE-1/+1 boundary this test checks non-deterministic.
    // Pin the draw to 0 to test the un-jittered boundary the constant itself
    // promises, same as every other test in this block already gets for
    // free by advancing the FULL (never-jittered-up) base instead.
    const randomSpy = vi.spyOn(Math, "random").mockReturnValue(0);
    let fail = true;
    const { queue, send } = queueWith({
      send: async () => {
        if (fail) throw new Error("net::ERR_NAME_NOT_RESOLVED");
        return ack;
      },
    });

    await queue.flush();
    const firstAttempt = send.mock.calls[0]![0];
    fail = false;

    vi.advanceTimersByTime(BACKOFF_BASE_MS - 1);
    expect(await queue.flush()).toBe(false);
    expect(send).toHaveBeenCalledTimes(1);

    vi.advanceTimersByTime(1);
    expect(await queue.flush()).toBe(true);
    expect(send).toHaveBeenCalledTimes(2);
    // The retry is the frozen original, so the server can still dedupe it.
    expect(send.mock.calls[1]![0].clientEventId).toBe(firstAttempt.clientEventId);
    randomSpy.mockRestore();
  });

  it("doubles per consecutive failure and stops at the cap", async () => {
    // Same jitter-determinism note as the test above — pin the draw to 0 to
    // test the un-jittered MAX boundary.
    const randomSpy = vi.spyOn(Math, "random").mockReturnValue(0);
    const { queue, send } = queueWith({
      send: async () => {
        throw new Error("down");
      },
    });

    await queue.flush(); // 1st failure → wait BASE
    vi.advanceTimersByTime(BACKOFF_BASE_MS);
    await queue.flush(); // 2nd failure → wait 2×BASE, capped
    expect(BACKOFF_BASE_MS * 2).toBeGreaterThanOrEqual(BACKOFF_MAX_MS);

    vi.advanceTimersByTime(BACKOFF_MAX_MS - 1);
    await queue.flush();
    expect(send).toHaveBeenCalledTimes(2);

    vi.advanceTimersByTime(1);
    await queue.flush();
    expect(send).toHaveBeenCalledTimes(3);
    randomSpy.mockRestore();
  });

  it("backs off after a not-ready answer too", async () => {
    let ready = false;
    const { queue, isReady } = queueWith({ isReady: async () => ready });

    await queue.flush();
    ready = true;
    await queue.flush();
    expect(isReady).toHaveBeenCalledTimes(1);

    vi.advanceTimersByTime(BACKOFF_BASE_MS);
    expect(await queue.flush()).toBe(true);
  });

  it("clearBackoff (browser back online) allows an immediate retry", async () => {
    let ready = false;
    const { queue, send } = queueWith({ isReady: async () => ready });
    await queue.flush();
    ready = true;

    queue.clearBackoff();

    expect(await queue.flush()).toBe(true);
    expect(send).toHaveBeenCalledOnce();
  });

  it("forgets the backoff after a success", async () => {
    let fail = true;
    const { queue, send } = queueWith({
      send: async () => {
        if (fail) throw new Error("down");
        return ack;
      },
    });
    await queue.flush();
    fail = false;
    vi.advanceTimersByTime(BACKOFF_BASE_MS);
    await queue.flush(); // succeeds

    queue.push({ action: "focus", category: "engagement", occurredAt: new Date().toISOString() });

    expect(await queue.flush()).toBe(true);
    expect(send).toHaveBeenCalledTimes(3);
  });
});

describe("TelemetryQueue keepalive (hosts that account for time elsewhere)", () => {
  const bareQueue = (opts: { isReady?: () => Promise<boolean> } = {}) => {
    const send = vi.fn(async (_p: FlushPayload) => ack);
    return { queue: new TelemetryQueue(send, "desktop", opts.isReady), send };
  };

  it("an empty queue sends nothing without keepalive", async () => {
    const { queue, send } = bareQueue();
    expect(await queue.flush()).toBe(false);
    expect(send).not.toHaveBeenCalled();
  });

  it("an empty queue sends one empty beacon with keepalive, so the session stays alive", async () => {
    const { queue, send } = bareQueue();
    expect(await queue.flush({ keepalive: true })).toBe(true);
    expect(send).toHaveBeenCalledTimes(1);
    const sent = send.mock.calls[0]![0];
    expect(sent).toMatchObject({ activeMs: 0, idleMs: 0, events: [], ended: false });
    expect(sent.clientEventId).toBeTruthy();
  });

  it("still honours the readiness gate", async () => {
    const { queue, send } = bareQueue({ isReady: async () => false });
    expect(await queue.flush({ keepalive: true })).toBe(false);
    expect(send).not.toHaveBeenCalled();
  });

  it("still honours backoff after a failure", async () => {
    const send = vi.fn(async (_p: FlushPayload): Promise<{ sessionId: string }> => {
      throw new Error("down");
    });
    const queue = new TelemetryQueue(send, "desktop");
    expect(await queue.flush({ keepalive: true })).toBe(false); // fails, backs off
    expect(await queue.flush({ keepalive: true })).toBe(false); // inside the backoff window
    expect(send).toHaveBeenCalledTimes(1);

    await vi.advanceTimersByTimeAsync(BACKOFF_BASE_MS);
    await queue.flush({ keepalive: true });
    expect(send).toHaveBeenCalledTimes(2);
    // The retry resends the SAME frozen attempt rather than minting a new batch.
    expect(send.mock.calls[1]![0].clientEventId).toBe(send.mock.calls[0]![0].clientEventId);
  });

  it("carries real events and time unchanged when there are some", async () => {
    const { queue, send } = bareQueue();
    queue.push({ action: "route.enter", category: "navigation", occurredAt: new Date().toISOString() });
    queue.addTime(1000, 500);
    await queue.flush({ keepalive: true });
    expect(send.mock.calls[0]![0]).toMatchObject({ activeMs: 1000, idleMs: 500 });
    expect(send.mock.calls[0]![0].events).toHaveLength(1);
  });
});

// ── Approved accounting contract (Phase 6B): events and their time are counted ONCE across the live queue, one frozen retry and
// split pieces; a failed send keeps its exact payload; later pieces return to the live queue in order. Delivery stays at-least-once
// (idempotency is the server's, by clientEventId) — these tests make no exactly-once claim.
describe("TelemetryQueue accounting contract", () => {
  const H = 3_600_000;
  const DAY = 86_400_000;
  const ev = (n: number) => ({ action: `e${n}`, category: "navigation" as const, occurredAt: new Date().toISOString() });
  /** Everything this client has been told was ACCEPTED, as [activeMs, idleMs, actions]. */
  function recorder(failOnCall: (n: number) => boolean = () => false) {
    const calls: FlushPayload[] = [];
    const accepted: FlushPayload[] = [];
    const send = vi.fn(async (p: FlushPayload) => {
      calls.push(p);
      if (failOnCall(calls.length)) throw new Error("network");
      accepted.push(p);
      return ack;
    });
    const queue = new TelemetryQueue(send, "web", async () => true);
    return { queue, send, calls, accepted };
  }
  const total = (ps: FlushPayload[], k: "activeMs" | "idleMs") => ps.reduce((n, p) => n + p[k], 0);
  const actions = (ps: FlushPayload[]) => ps.flatMap((p) => p.events.map((e) => e.action));

  it("1/15: a normal flush delivers events and time once and empties the live queue", async () => {
    const { queue, accepted } = recorder();
    queue.push(ev(1));
    queue.addTime(5000, 2000);
    expect(await queue.flush()).toBe(true);
    expect(await queue.flush()).toBe(false); // nothing left to say
    expect(accepted).toHaveLength(1);
    expect([total(accepted, "activeMs"), total(accepted, "idleMs"), actions(accepted)]).toEqual([5000, 2000, ["e1"]]);
    expect(queue.size).toBe(0);
  });

  it("2/3/15: a failed send is retried with identical ids and time, and the time is not counted twice", async () => {
    const { queue, calls, accepted } = recorder((n) => n <= 2);
    queue.push(ev(1));
    queue.addTime(600_000, 0);
    expect(await queue.flush()).toBe(false);
    expect(queue.size).toBe(0); // frozen out of the live queue at build time, not left behind
    queue.clearBackoff();
    expect(await queue.flush()).toBe(false); // a second failure of the same frozen payload
    queue.clearBackoff();
    expect(await queue.flush()).toBe(true);
    expect(calls).toHaveLength(3);
    expect(calls[1]).toEqual(calls[0]);
    expect(calls[2]).toEqual(calls[0]);
    expect(total(accepted, "activeMs")).toBe(600_000);
    expect(actions(accepted)).toEqual(["e1"]);
    queue.clearBackoff();
    expect(await queue.flush()).toBe(false); // nothing resurfaces afterwards
  });

  it("4/5/6: events, active and idle time accrued WHILE a retry is pending stay out of the frozen payload", async () => {
    const { queue, calls, accepted } = recorder((n) => n === 1);
    queue.push(ev(1));
    queue.addTime(1000, 100);
    await queue.flush(); // fails -> frozen {e1, 1000, 100}
    queue.push(ev(2));
    queue.addTime(7000, 300);
    queue.clearBackoff();
    await queue.flush(); // the retry goes first, unchanged
    expect(calls[1]).toEqual(calls[0]);
    expect([calls[1]!.activeMs, calls[1]!.idleMs, actions([calls[1]!])]).toEqual([1000, 100, ["e1"]]);
    await queue.flush(); // then the new telemetry, as its own batch with its own id
    expect(calls[2]!.clientEventId).not.toBe(calls[0]!.clientEventId);
    expect([total(accepted, "activeMs"), total(accepted, "idleMs"), actions(accepted)]).toEqual([8000, 400, ["e1", "e2"]]);
  });

  it("7/8: an oversized active (or idle) total is split into pieces that each respect the server cap and sum to the original", async () => {
    for (const [a, i] of [[3 * DAY + 5, 0], [0, 2 * DAY + 7]] as const) {
      const { queue, accepted } = recorder();
      queue.push(ev(1));
      queue.push(ev(2));
      queue.addTime(a, i);
      expect(await queue.flush()).toBe(true);
      expect(accepted.length).toBeGreaterThan(1);
      expect(accepted.every((p) => p.activeMs <= DAY && p.idleMs <= DAY)).toBe(true);
      expect([total(accepted, "activeMs"), total(accepted, "idleMs"), actions(accepted)]).toEqual([a, i, ["e1", "e2"]]);
      expect(new Set(accepted.map((p) => p.clientEventId)).size).toBe(accepted.length); // each piece its own id
    }
  });

  it("9/11/12/17: the FIRST piece fails -> it is the frozen retry, the rest return to the live queue in order, and nothing is lost", async () => {
    const { queue, calls, accepted } = recorder((n) => n === 1);
    for (let k = 1; k <= 4; k++) queue.push(ev(k));
    queue.addTime(3 * DAY, 3_600_000);
    expect(await queue.flush()).toBe(false);
    expect(queue.size).toBeGreaterThan(0); // later pieces' events are back in the live queue
    const frozen = calls[0]!;
    queue.clearBackoff();
    while (await queue.flush()) {
      /* drain */
    }
    queue.clearBackoff();
    for (let n = 0; n < 8 && (await queue.flush()); n++) {
      /* drain */
    }
    expect(accepted[0]).toEqual(frozen); // retried verbatim: same id, same events, same time
    expect(total(accepted, "activeMs")).toBe(3 * DAY);
    expect(total(accepted, "idleMs")).toBe(H);
    expect(actions(accepted)).toEqual(["e1", "e2", "e3", "e4"]); // order preserved, each exactly once
    expect(queue.size).toBe(0);
  });

  it("10/17: a MIDDLE piece fails after earlier pieces were accepted -> accepted pieces are not resent; the rest is preserved", async () => {
    const { queue, calls, accepted } = recorder((n) => n === 3);
    for (let k = 1; k <= 4; k++) queue.push(ev(k));
    queue.addTime(5 * DAY, 0); // 8 pieces
    expect(await queue.flush()).toBe(false);
    const before = accepted.length;
    expect(before).toBe(2); // pieces 1 and 2 landed
    const failed = calls[2]!;
    queue.clearBackoff();
    for (let n = 0; n < 12; n++) {
      queue.clearBackoff();
      if (!(await queue.flush())) break;
    }
    expect(accepted.slice(0, before).map((p) => p.clientEventId)).toEqual(calls.slice(0, 2).map((p) => p.clientEventId));
    expect(accepted[before]).toEqual(failed); // 12: the failed piece succeeds on retry, unchanged
    expect(total(accepted, "activeMs")).toBe(5 * DAY);
    expect(actions(accepted)).toEqual(["e1", "e2", "e3", "e4"]);
    // no accepted piece was ever sent twice
    const ids = accepted.map((p) => p.clientEventId);
    expect(new Set(ids).size).toBe(ids.length);
  });

  it("13: a session-ending flush with a frozen retry AND newer telemetry sends the retry unchanged first, then closes with the new data", async () => {
    const { queue, calls, accepted } = recorder((n) => n === 1);
    queue.push(ev(1));
    queue.addTime(1000, 0);
    await queue.flush(); // frozen retry {e1}
    queue.push(ev(2));
    queue.addTime(4000, 0);
    expect(await queue.flush({ ended: true })).toBe(true);
    expect(calls[1]).toEqual(calls[0]); // retry NOT upgraded to ended: it must not close the session ahead of e2
    expect(calls[1]!.ended).toBe(false);
    expect(calls[2]!.ended).toBe(true);
    expect([total(accepted, "activeMs"), actions(accepted)]).toEqual([5000, ["e1", "e2"]]);
  });

  it("13/14: a session-ending flush that FAILS discards nothing — retry and new telemetry both stay for the next attempt", async () => {
    const { queue, accepted } = recorder((n) => n <= 2);
    queue.push(ev(1));
    queue.addTime(1000, 0);
    await queue.flush(); // fails (call 1)
    queue.push(ev(2));
    queue.addTime(4000, 0);
    expect(await queue.flush({ ended: true })).toBe(false); // retry fails again (call 2)
    expect(queue.size).toBe(1); // e2 still live
    expect(await queue.flush({ ended: true })).toBe(true); // second goodbye: retry, then the closing batch
    expect([total(accepted, "activeMs"), actions(accepted)]).toEqual([5000, ["e1", "e2"]]);
    expect(accepted.at(-1)!.ended).toBe(true);
  });

  it("16: a gap of many days between accruals cannot create unbounded batches: every piece stays within the cap", async () => {
    const { queue, accepted } = recorder();
    queue.addTime(75 * DAY, 0); // e.g. a laptop asleep across a clock jump
    expect(await queue.flush()).toBe(true);
    expect(accepted.every((p) => p.activeMs <= DAY)).toBe(true);
    expect(total(accepted, "activeMs")).toBe(75 * DAY);
  });
});
