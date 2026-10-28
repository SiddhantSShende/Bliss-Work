/**
 * Regression test for F1: with an async `onChunk` sink, dc.onmessage
 * dispatches synchronously per frame, so the handler for chunk N+1 used to
 * run — and check `idx !== nextExpected` — before chunk N's `onChunk()`
 * promise resolved. That treated a perfectly in-order chunk as "out of
 * order" and silently dropped it forever, stalling the transfer.
 */
import { describe, expect, it, vi, beforeEach } from "vitest";
import { startReceiverTransfer } from "./rtcTransfer";

class FakeDataChannel {
  binaryType = "arraybuffer";
  onmessage: ((e: { data: unknown }) => void) | null = null;
  send(): void {}
  emit(data: unknown) {
    this.onmessage?.({ data });
  }
}

class FakePC {
  onicecandidate: ((e: unknown) => void) | null = null;
  ondatachannel: ((e: { channel: FakeDataChannel }) => void) | null = null;
  oniceconnectionstatechange: (() => void) | null = null;
  iceConnectionState = "connected";
  connectionState = "connected";
  async setRemoteDescription(): Promise<void> {}
  async createAnswer(): Promise<{ type: string; sdp: string }> {
    return { type: "answer", sdp: "answer-sdp" };
  }
  async setLocalDescription(): Promise<void> {}
  async addIceCandidate(): Promise<void> {}
  close(): void {
    this.connectionState = "closed";
  }
}

function frame(index: number, payload: number[]): ArrayBuffer {
  const buf = new Uint8Array(5 + payload.length);
  buf[0] = 0x01;
  new DataView(buf.buffer).setUint32(1, index, false);
  buf.set(payload, 5);
  return buf.buffer;
}

let pc: FakePC;

beforeEach(() => {
  pc = new FakePC();
  vi.stubGlobal(
    "RTCPeerConnection",
    function RTCPeerConnectionStub(this: unknown) {
      return pc;
    },
  );
});

describe("startReceiverTransfer — async sink ordering (F1)", () => {
  it("writes every chunk, in order, even when onChunk resolves out of step with dc.onmessage dispatch", async () => {
    const written: number[] = [];
    // An async sink whose resolution order/timing doesn't line up with
    // onmessage dispatch order — e.g. a disk write. Chunk 0 resolves on a
    // deliberately later microtask turn than chunk 1's arrival.
    const onChunk = vi.fn((index: number, _payload: ArrayBuffer) => {
      const delayTicks = index === 0 ? 3 : 0;
      return new Promise<void>((resolve) => {
        let n = delayTicks;
        const step = () => (n-- > 0 ? queueMicrotask(step) : (written.push(index), resolve()));
        step();
      });
    });

    const handle = startReceiverTransfer({
      // size must bound at least 4 chunks (CHUNK_SIZE is 256KiB) — the
      // receiver rejects any chunkIndex >= ceil(size / CHUNK_SIZE).
      meta: { offerId: "o1", name: "f.bin", size: 4 * 256 * 1024, sha256: "deadbeef", mimeType: "application/octet-stream" },
      peerUserId: "peer-1",
      wire: {
        sendAnswer: vi.fn(),
        sendIce: vi.fn(),
        sendCancel: vi.fn(),
        onIce: vi.fn(() => () => {}),
      },
      offerSdp: "offer-sdp",
      onProgress: vi.fn(),
      onState: vi.fn(),
      onChunk,
      onDone: vi.fn(async () => true),
    });

    // Let the async answer flow (setRemoteDescription/createAnswer/...) run.
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();

    const dc = new FakeDataChannel();
    pc.ondatachannel?.({ channel: dc as unknown as FakeDataChannel });

    dc.emit(JSON.stringify({ type: "INIT", chunkCount: 4 }));
    // Chunks 0..3 arrive back-to-back, dispatched synchronously, before
    // chunk 0's onChunk promise has resolved.
    dc.emit(frame(0, [1, 2, 3, 4, 5]));
    dc.emit(frame(1, [6, 7, 8, 9, 10]));
    dc.emit(frame(2, [11, 12, 13, 14, 15]));
    dc.emit(frame(3, [16, 17, 18, 19, 20]));

    // Drain microtasks until all writes have landed.
    for (let i = 0; i < 20; i++) await Promise.resolve();

    expect(onChunk).toHaveBeenCalledTimes(4);
    expect(written).toEqual([0, 1, 2, 3]);

    handle.cancel();
  });
});
