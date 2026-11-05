import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ApiError, type IntervalAck, type IntervalBatch, type WireInterval } from "@taskboard/shared";
import { IntervalOutbox, MemoryBackend } from "./intervalOutbox";
import { IntervalUploader, UPLOAD_BATCH } from "./intervalUploader";

const T0 = Date.parse("2026-11-05T12:00:00Z");
const DEVICE = "11111111-1111-4111-8111-111111111111";

const ack = (over: Partial<IntervalAck> = {}): IntervalAck => ({
  accepted: 1, duplicates: 0, rejected: [], serverNow: new Date().toISOString(), ...over,
});

let n = 0;
const iv = (minutesAgo: number): WireInterval => ({
  id: `00000000-0000-4000-8000-${String(++n).padStart(12, "0")}`,
  state: "ACTIVE",
  source: "cursor_primary",
  startedAt: new Date(T0 - (minutesAgo + 1) * 60_000).toISOString(),
  endedAt: new Date(T0 - minutesAgo * 60_000).toISOString(),
  confidence: 90,
  evidence: ["key"],
});

async function rig(send: (b: IntervalBatch) => Promise<IntervalAck>, count = 3, isReady?: () => Promise<boolean>) {
  const outbox = new IntervalOutbox(async () => new MemoryBackend(), () => T0);
  await outbox.attach("alice");
  for (let i = 0; i < count; i++) outbox.push(iv(count - i));
  await outbox.settle();
  const spy = vi.fn(send);
  const uploader = new IntervalUploader({
    outbox, send: spy, deviceId: () => DEVICE, platform: "web", isReady, now: () => Date.now(),
  });
  return { outbox, uploader, send: spy };
}

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(T0);
});
afterEach(() => vi.useRealTimers());

describe("IntervalUploader", () => {
  it("sends the batch with its device, platform and clock, and clears the outbox on a 200", async () => {
    const { uploader, outbox, send } = await rig(async () => ack());
    expect(await uploader.flush()).toBe(true);
    const batch = send.mock.calls[0]![0];
    expect(batch.deviceId).toBe(DEVICE);
    expect(batch.platform).toBe("web");
    expect(batch.clientNow).toBe(new Date(T0).toISOString());
    expect(batch.intervals).toHaveLength(3);
    expect((await outbox.size())).toBe(0);
  });

  it("treats permanent refusals as settled — they are not resent forever", async () => {
    const { uploader, outbox } = await rig(async (b) =>
      ack({ accepted: 0, rejected: b.intervals.map((i) => ({ id: i.id, reason: "tracking_disabled" })) }),
    );
    expect(await uploader.flush()).toBe(true);
    expect((await outbox.size())).toBe(0);
  });

  it("keeps everything on a failure and reuses the batch id on the retry", async () => {
    let fail = true;
    const { uploader, outbox, send } = await rig(async () => {
      if (fail) throw new ApiError(503, "down");
      return ack();
    });
    expect(await uploader.flush()).toBe(false);
    expect((await outbox.size())).toBe(3);

    fail = false;
    vi.advanceTimersByTime(120_000); // past the backoff
    expect(await uploader.flush()).toBe(true);
    expect(send.mock.calls[1]![0].batchId).toBe(send.mock.calls[0]![0].batchId);
    expect((await outbox.size())).toBe(0);
  });

  it("backs off after a failure instead of retrying on the next timer tick", async () => {
    const { uploader, send } = await rig(async () => {
      throw new ApiError(503, "down");
    });
    await uploader.flush();
    await uploader.flush();
    expect(send).toHaveBeenCalledTimes(1);
    vi.advanceTimersByTime(120_000);
    await uploader.flush();
    expect(send).toHaveBeenCalledTimes(2);
  });

  it("the final flush ignores backoff and readiness: it is the only chance", async () => {
    const { uploader, send } = await rig(async () => ack(), 2, async () => false);
    expect(await uploader.flush()).toBe(false); // not ready
    expect(send).not.toHaveBeenCalled();
    expect(await uploader.flush({ final: true })).toBe(true);
    expect(send).toHaveBeenCalledTimes(1);
  });

  it("does not send into a gate that says the network or token is not ready", async () => {
    const { uploader, outbox, send } = await rig(async () => ack(), 2, async () => false);
    await uploader.flush();
    expect(send).not.toHaveBeenCalled();
    expect((await outbox.size())).toBe(2);
  });

  it("drops a batch the server will never accept so it cannot wedge everything behind it", async () => {
    const { uploader, outbox } = await rig(async () => {
      throw new ApiError(422, "contract moved on");
    });
    await uploader.flush();
    expect((await outbox.size())).toBe(0);
  });

  it.each([401, 403, 404, 405, 408, 409, 429])("keeps the data on a %i — that is 'not now' (404: a server older than this client), not 'never'", async (status) => {
    const { uploader, outbox } = await rig(async () => {
      throw new ApiError(status, "later");
    });
    await uploader.flush();
    expect((await outbox.size())).toBe(3);
  });

  it("is single-flight: a second flush while one is in the air sends nothing", async () => {
    let release!: () => void;
    const gate = new Promise<void>((r) => (release = r));
    const { uploader, send } = await rig(async () => {
      await gate;
      return ack();
    });
    const first = uploader.flush();
    await vi.waitFor(() => expect(send).toHaveBeenCalledTimes(1)); // the first is now genuinely in the air
    expect(await uploader.flush()).toBe(false);
    expect(send).toHaveBeenCalledTimes(1);
    release();
    await first;
  });

  it("splits a large backlog into batches that fit a keepalive request", async () => {
    const { uploader, outbox, send } = await rig(async () => ack(), UPLOAD_BATCH + 20);
    expect(await uploader.flush()).toBe(true);
    expect(send).toHaveBeenCalledTimes(2);
    expect(send.mock.calls[0]![0].intervals).toHaveLength(UPLOAD_BATCH);
    expect((await outbox.size())).toBe(0);
  });

  it("never throws, whatever the transport does", async () => {
    const { uploader } = await rig(async () => {
      throw new TypeError("network");
    });
    await expect(uploader.flush()).resolves.toBe(false);
  });
});
