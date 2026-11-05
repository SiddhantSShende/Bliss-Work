import { beforeEach, describe, expect, it } from "vitest";
import type { WireInterval } from "@taskboard/shared";
import { IntervalOutbox, MAX_OUTBOX, MemoryBackend, type OutboxBackend } from "./intervalOutbox";

// The outbox's logic (ordering, ownership, bounds, ack, failure handling) runs here on the
// in-memory backend. The IndexedDB backend itself — transactions, concurrent tabs, a killed tab —
// is exercised in a real browser: packages/app/scripts/verify-outbox-in-chromium.mjs.

const NOW = Date.parse("2026-11-05T12:00:00Z");

let n = 0;
const iv = (minutesAgo: number, over: Partial<WireInterval> = {}): WireInterval => ({
  id: `00000000-0000-4000-8000-${String(++n).padStart(12, "0")}`,
  state: "ACTIVE",
  source: "cursor_primary",
  startedAt: new Date(NOW - (minutesAgo + 1) * 60_000).toISOString(),
  endedAt: new Date(NOW - minutesAgo * 60_000).toISOString(),
  confidence: 90,
  evidence: ["key"],
  ...over,
});

let shared: MemoryBackend;
const make = (backend: OutboxBackend = shared) => new IntervalOutbox(async () => backend, () => NOW);
beforeEach(() => {
  shared = new MemoryBackend();
});

describe("IntervalOutbox", () => {
  it("survives a reload: what was pushed is there for the next instance", async () => {
    const a = make();
    await a.attach("alice");
    const one = iv(5);
    a.push(one);
    await a.settle();

    const b = make(); // a fresh page over the same store
    await b.attach("alice");
    expect(await b.peek(10)).toEqual([one]);
  });

  it("delivers an interval that is still being written: peek sees committed and pending alike", async () => {
    const o = make();
    await o.attach("alice");
    const x = iv(5);
    o.push(x); // not yet awaited / settled
    expect(await o.peek(10)).toEqual([x]);
  });

  it("returns the oldest first, whatever order they were pushed in", async () => {
    const o = make();
    await o.attach("alice");
    const [newest, oldest, middle] = [iv(1), iv(30), iv(10)];
    for (const x of [newest, oldest, middle]) o.push(x);
    expect((await o.peek(10)).map((x) => x.id)).toEqual([oldest.id, middle.id, newest.id]);
  });

  it("removes an interval only when it is acknowledged", async () => {
    const o = make();
    await o.attach("alice");
    const [x, y] = [iv(10), iv(5)];
    o.push(x);
    o.push(y);
    await o.settle();
    expect(await o.peek(10)).toHaveLength(2); // peeking removes nothing
    await o.ack([x.id]);
    const reloaded = make();
    await reloaded.attach("alice");
    expect(await reloaded.peek(10)).toEqual([y]);
  });

  it("an ack that races a slow write still removes the interval (no zombie left behind)", async () => {
    const slow = new MemoryBackend();
    const put = slow.put.bind(slow);
    slow.put = async (r) => {
      await new Promise((res) => setTimeout(res, 20));
      return put(r);
    };
    const o = make(slow);
    await o.attach("alice");
    const x = iv(5);
    o.push(x);
    await o.ack([x.id]); // acknowledged before the write finished
    await o.settle();
    expect(await o.size()).toBe(0);
  });

  it("never stores one interval twice: pushing the same id again is an upsert", async () => {
    const o = make();
    await o.attach("alice");
    const x = iv(5);
    o.push(x);
    o.push(x);
    await o.settle();
    expect(await o.size()).toBe(1);
  });

  it("never hands one user's backlog to the next user, and deletes it", async () => {
    const a = make();
    await a.attach("alice");
    a.push(iv(5));
    await a.settle();

    const b = make();
    await b.attach("bob");
    expect(await b.size()).toBe(0);
    const again = make();
    await again.attach("alice");
    expect(await again.size()).toBe(0); // alice's was removed when bob attached, not parked for later
  });

  it("deletes the backlog on detach (sign-out) and accepts nothing afterwards", async () => {
    const o = make();
    await o.attach("alice");
    o.push(iv(5));
    await o.settle();
    await o.detach();
    expect(await shared.count("alice")).toBe(0);
    o.push(iv(1));
    await o.settle();
    expect(await o.size()).toBe(0);
  });

  it("drops what the server would refuse as too old", async () => {
    const o = make();
    await o.attach("alice");
    o.push(iv(8 * 24 * 60)); // 8 days ago
    const fresh = iv(60);
    o.push(fresh);
    await o.settle();
    expect(await o.peek(10)).toEqual([fresh]);
  });

  it("is bounded: the oldest go first", async () => {
    const o = make();
    await o.attach("alice");
    const all = Array.from({ length: MAX_OUTBOX + 5 }, (_, i) => iv(MAX_OUTBOX + 5 - i));
    for (const x of all) o.push(x);
    await o.settle();
    expect(await shared.count("alice")).toBe(MAX_OUTBOX);
    expect((await o.peek(1))[0]).toEqual(all[5]);
  });

  it("refuses a malformed interval instead of queueing something that can never be sent", async () => {
    const o = make();
    await o.attach("alice");
    o.push({ ...iv(5), state: "NAPPING" } as unknown as WireInterval);
    o.push({ ...iv(5), endedAt: iv(6).startedAt }); // ends before it starts
    o.push({ ...iv(5), state: "MEETING" } as unknown as WireInterval); // a device cannot report meetings
    await o.settle();
    expect(await o.size()).toBe(0);
  });

  it("still delivers this session when storage cannot be opened, and says it is not durable", async () => {
    const o = new IntervalOutbox(async () => {
      throw new Error("IndexedDB unavailable");
    }, () => NOW);
    await o.attach("alice");
    const x = iv(5);
    o.push(x);
    await o.settle();
    expect(await o.peek(10)).toEqual([x]);
    expect(o.durable).toBe(false);
  });

  it("still delivers from memory when writes fail (quota, a closing database)", async () => {
    const broken = new MemoryBackend();
    broken.put = async () => {
      throw new Error("QuotaExceededError");
    };
    const o = make(broken);
    await o.attach("alice");
    const x = iv(5);
    o.push(x);
    await o.settle();
    expect(await o.peek(10)).toEqual([x]); // not lost, and not thrown into the UI
    await o.ack([x.id]);
    expect(await o.size()).toBe(0);
  });

  it("two outboxes on one store (two tabs) never overwrite each other", async () => {
    const tabA = make();
    const tabB = make();
    await Promise.all([tabA.attach("alice"), tabB.attach("alice")]);
    const mineA = Array.from({ length: 50 }, (_, i) => iv(200 - i));
    const mineB = Array.from({ length: 50 }, (_, i) => iv(100 - i));
    for (let i = 0; i < 50; i++) {
      tabA.push(mineA[i]!); // interleaved, as two live tabs would
      tabB.push(mineB[i]!);
    }
    await Promise.all([tabA.settle(), tabB.settle()]);
    const seenByA = new Set((await tabA.peek(500)).map((x) => x.id));
    expect(seenByA.size).toBe(100);
    for (const x of [...mineA, ...mineB]) expect(seenByA.has(x.id)).toBe(true);
  });
});
