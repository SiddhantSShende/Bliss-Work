/**
 * A hello ends in `replay.done` — or, from a gateway that supports it, in an
 * explicit `replay.failed`. The client must (a) tell the gateway it understands
 * the frame, (b) never treat a failed catch-up as a finished one, (c) retry a
 * bounded number of times on the same socket, and (d) after that, reconnect so
 * the existing backoff and REST resync take over — never wait forever.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { WsClient, type WsStatus } from "./WsClient";
import type { ControlFrame } from "../types/events";

class FakeSocket {
  static instances: FakeSocket[] = [];
  readyState = 0;
  sent: string[] = [];
  onopen?: () => void;
  onclose?: () => void;
  onmessage?: (ev: { data: string }) => void;
  onerror?: () => void;
  constructor(public url: string) {
    FakeSocket.instances.push(this);
  }
  send(data: string) {
    this.sent.push(data);
    // A healthy gateway answers pings; without this the client's own zombie-socket
    // check would close the socket during the long retry waits below.
    if (JSON.parse(data).type === "ping") queueMicrotask(() => this.recv({ type: "pong" }));
  }
  close() {
    this.readyState = 2;
  }
  open() {
    this.readyState = 1;
    this.onopen?.();
  }
  finishClose() {
    this.readyState = 3;
    this.onclose?.();
  }
  recv(frame: unknown) {
    this.onmessage?.({ data: JSON.stringify(frame) });
  }
}

const hellos = (s: FakeSocket) => s.sent.map((f) => JSON.parse(f)).filter((f) => f.type === "hello");

const event = (n: number, at: string) => ({
  type: "message.created",
  eventId: `00000000-0000-4000-8000-0000000000${String(n).padStart(2, "0")}`,
  orgId: "00000000-0000-4000-8000-000000000002",
  occurredAt: at,
  conversationId: "00000000-0000-4000-8000-000000000003",
  messageId: `00000000-0000-4000-8000-0000000001${String(n).padStart(2, "0")}`,
  seq: n,
  senderId: "00000000-0000-4000-8000-000000000005",
  recipientId: "00000000-0000-4000-8000-000000000006",
  body: "hi",
  clientMsgId: `00000000-0000-4000-8000-0000000002${String(n).padStart(2, "0")}`,
});

const failed = (over: Record<string, unknown> = {}) => ({
  type: "replay.failed",
  reason: "unavailable",
  retryable: true,
  retryAfterMs: 10_500,
  ...over,
});

async function open(opts: { lastSeenSeq?: () => number | undefined } = {}) {
  const client = new WsClient({
    url: "wss://gateway.test/ws",
    getToken: async () => "token",
    WebSocketImpl: FakeSocket as unknown as typeof WebSocket,
    ...opts,
  });
  const statuses: WsStatus[] = [];
  client.onStatus((s) => statuses.push(s));
  await client.connect();
  const socket = FakeSocket.instances.at(-1)!;
  socket.open();
  return { client, socket, statuses };
}

beforeEach(() => {
  FakeSocket.instances = [];
  vi.useFakeTimers();
  vi.spyOn(Math, "random").mockReturnValue(0);
  vi.spyOn(console, "warn").mockImplementation(() => {});
});
afterEach(() => {
  vi.restoreAllMocks();
  vi.useRealTimers();
});

describe("WsClient replay outcomes", () => {
  it("tells the gateway it understands replay.failed, and sends its cursor", async () => {
    const { client, socket } = await open({ lastSeenSeq: () => 1234 });
    expect(hellos(socket)).toEqual([{ type: "hello", lastSeenSeq: 1234, caps: ["replay.failed"] }]);
    client.close();
  });

  it("retries a failed catch-up on the same socket after the gateway's wait, from the original cursor", async () => {
    const { client, socket } = await open();
    const seen: string[] = [];
    client.on((e, meta) => seen.push(`${e.type}:${meta.replayed ? "replayed" : "live"}`));

    socket.recv(event(1, "2026-10-23T10:00:00.000Z")); // part of the burst arrives…
    socket.recv(failed()); // …then the gateway reports it could not finish
    await vi.advanceTimersByTimeAsync(0);
    expect(hellos(socket)).toHaveLength(1); // not before the suggested wait

    await vi.advanceTimersByTimeAsync(10_400);
    expect(hellos(socket)).toHaveLength(1);
    await vi.advanceTimersByTimeAsync(700);
    const h = hellos(socket);
    expect(h).toHaveLength(2);
    expect(h[1].lastSeenSeq).toBeUndefined(); // the cursor of the ORIGINAL hello, not of what arrived since
    expect(socket.readyState).toBe(1); // still the same open socket

    // The retry's burst repeats e1: applied once (eventId dedup), e2 is new.
    socket.recv(event(1, "2026-10-23T10:00:00.000Z"));
    socket.recv(event(2, "2026-10-23T10:00:01.000Z"));
    socket.recv({ type: "replay.done" });
    await vi.advanceTimersByTimeAsync(0);
    expect(seen).toEqual(["message.created:replayed", "message.created:replayed"]);
    client.close();
  });

  it("stops treating events as catch-up once the replay has failed, until it asks again", async () => {
    const { client, socket } = await open();
    const flags: boolean[] = [];
    client.on((_e, meta) => flags.push(meta.replayed));
    socket.recv(failed());
    socket.recv(event(1, "2026-10-23T10:00:00.000Z"));
    await vi.advanceTimersByTimeAsync(0);
    expect(flags).toEqual([false]); // a live event is news, not catch-up
    client.close();
  });

  it("gives up after its retry budget: closes the socket so reconnect + REST resync take over", async () => {
    const { client, socket, statuses } = await open();
    socket.recv(failed());
    await vi.advanceTimersByTimeAsync(11_000);
    socket.recv(failed());
    await vi.advanceTimersByTimeAsync(11_000);
    expect(hellos(socket)).toHaveLength(3); // the original + two retries
    expect(socket.readyState).toBe(1);
    socket.recv(failed()); // third failure: no retries left
    await vi.advanceTimersByTimeAsync(0);
    expect(socket.readyState).toBe(2); // closing, not waiting indefinitely

    socket.finishClose();
    expect(statuses.at(-1)).toBe("closed"); // the status the app's reconnect-resync watches for
    await vi.advanceTimersByTimeAsync(2_000);
    expect(FakeSocket.instances).toHaveLength(2); // and a fresh connection follows
    client.close();
  });

  it("a successful retry resets the budget", async () => {
    const { client, socket } = await open();
    socket.recv(failed());
    await vi.advanceTimersByTimeAsync(11_000);
    socket.recv({ type: "replay.done" });
    socket.recv(failed()); // some later, unrelated failure on the same socket
    await vi.advanceTimersByTimeAsync(11_000);
    socket.recv(failed());
    await vi.advanceTimersByTimeAsync(11_000);
    expect(socket.readyState).toBe(1); // two retries available again
    client.close();
  });

  it("reconnects (fresh token, same cursor) on an authentication failure rather than live on without a catch-up", async () => {
    const { client, socket } = await open();
    socket.recv(failed({ reason: "auth", retryable: false, retryAfterMs: undefined }));
    await vi.advanceTimersByTimeAsync(0);
    expect(hellos(socket)).toHaveLength(1);
    expect(socket.readyState).toBe(2);
    client.close();
  });

  it("retries from the cursor of the original hello, not from live events that arrived since", async () => {
    const { client, socket } = await open({ lastSeenSeq: () => 1000 });
    socket.recv(failed());
    // While the replay is failing a LIVE event arrives; it raises the high-water mark.
    socket.recv(event(7, "2026-10-23T10:05:00.000Z"));
    await vi.advanceTimersByTimeAsync(11_000);
    const h = hellos(socket);
    expect(h).toHaveLength(2);
    expect(h[1].lastSeenSeq).toBe(1000); // not 2026-10-23T10:05
    client.close();
  });

  it("keeps asking for the same range across the give-up reconnect, not 'since the newest live event'", async () => {
    const { client, socket } = await open({ lastSeenSeq: () => 1000 });
    socket.recv(failed());
    socket.recv(event(7, "2026-10-23T10:05:00.000Z")); // a live event raises the high-water mark
    await vi.advanceTimersByTimeAsync(11_000);
    socket.recv(failed());
    await vi.advanceTimersByTimeAsync(11_000);
    socket.recv(failed()); // budget spent: the client closes and reconnects
    await vi.advanceTimersByTimeAsync(0);
    socket.finishClose();
    await vi.advanceTimersByTimeAsync(2_000);
    const next = FakeSocket.instances.at(-1)!;
    expect(next).not.toBe(socket);
    next.open();
    expect(hellos(next)[0].lastSeenSeq).toBe(1000);
    // Once a catch-up succeeds the debt is cleared and the cursor moves on normally.
    next.recv({ type: "replay.done" });
    next.finishClose();
    await vi.advanceTimersByTimeAsync(2_000);
    const third = FakeSocket.instances.at(-1)!;
    third.open();
    expect(hellos(third)[0].lastSeenSeq).toBe(Date.parse("2026-10-23T10:05:00.000Z"));
    client.close();
  });

  it("a socket that recovered its catch-up after the stability window counts as stable again", async () => {
    const { client, socket: first } = await open();
    first.finishClose(); // attempt 1
    await vi.advanceTimersByTimeAsync(600);
    const second = FakeSocket.instances.at(-1)!;
    second.open();
    second.recv(failed());
    await vi.advanceTimersByTimeAsync(31_000); // stability window passes while failed
    second.recv({ type: "replay.done" }); // recovered on a retry
    second.finishClose();
    // attempt was reset by the recovery, so the next wait is the FIRST step (500 ms).
    await vi.advanceTimersByTimeAsync(600);
    expect(FakeSocket.instances).toHaveLength(3);
    client.close();
  });

  it("a socket whose catch-up failed does not reset the reconnect backoff, however long it stays up", async () => {
    const { client, socket: first } = await open();
    first.finishClose(); // attempt 1 → next dial in 500 ms
    await vi.advanceTimersByTimeAsync(600);
    const second = FakeSocket.instances.at(-1)!;
    expect(FakeSocket.instances).toHaveLength(2);
    second.open();
    second.recv(failed());
    await vi.advanceTimersByTimeAsync(31_000); // past STABLE_AFTER_MS: would normally reset the backoff
    second.finishClose();
    // Not reset: this is the second step (1000 ms), not the first (500 ms).
    await vi.advanceTimersByTimeAsync(600);
    expect(FakeSocket.instances).toHaveLength(2);
    await vi.advanceTimersByTimeAsync(500);
    expect(FakeSocket.instances).toHaveLength(3);
    client.close();
  });

  it("drops a cursor the gateway rejected, and the host's hint, then asks once for a fresh catch-up", async () => {
    const { client, socket } = await open({ lastSeenSeq: () => 9_999_999_999_999 });
    socket.recv(failed({ reason: "bad_request", retryable: false, retryAfterMs: undefined }));
    await vi.advanceTimersByTimeAsync(11_600);
    const h = hellos(socket);
    expect(h).toHaveLength(2);
    expect(h[1].lastSeenSeq).toBeUndefined();
    client.close();
  });

  it("closes immediately for a non-retryable failure it has no other answer to", async () => {
    const { client, socket } = await open();
    socket.recv(failed({ reason: "something_new", retryable: false, retryAfterMs: undefined }));
    await vi.advanceTimersByTimeAsync(0);
    expect(socket.readyState).toBe(2);
    client.close();
  });

  it("bounds whatever wait the gateway asks for", async () => {
    const { client, socket } = await open();
    socket.recv(failed({ retryAfterMs: 86_400_000 }));
    await vi.advanceTimersByTimeAsync(60_600);
    expect(hellos(socket)).toHaveLength(2);
    client.close();
  });

  it("passes replay.failed to control subscribers, and an unknown reason still parses", async () => {
    const { client, socket } = await open();
    const got: ControlFrame[] = [];
    client.onControl((f) => got.push(f));
    socket.recv(failed({ reason: "reason_from_a_newer_gateway" }));
    await vi.advanceTimersByTimeAsync(0);
    expect(got).toHaveLength(1);
    expect(got[0]).toMatchObject({ type: "replay.failed", reason: "reason_from_a_newer_gateway" });
    client.close();
  });

  it("an older gateway that never answers still leaves catch-up mode (unchanged behaviour)", async () => {
    const { client, socket } = await open();
    const flags: boolean[] = [];
    client.on((_e, meta) => flags.push(meta.replayed));
    socket.recv(event(1, "2026-10-23T10:00:00.000Z"));
    await vi.advanceTimersByTimeAsync(35_001); // REPLAY_GRACE_MS
    socket.recv(event(2, "2026-10-23T10:00:01.000Z"));
    await vi.advanceTimersByTimeAsync(0);
    expect(flags).toEqual([true, false]);
    expect(hellos(socket)).toHaveLength(1);
    client.close();
  });

  it("leaves no timer behind when closed during a pending retry", async () => {
    const { client, socket } = await open();
    socket.recv(failed());
    await vi.advanceTimersByTimeAsync(0);
    client.close();
    expect(vi.getTimerCount()).toBe(0);
    await vi.advanceTimersByTimeAsync(120_000);
    expect(hellos(socket)).toHaveLength(1);
  });

  it("a socket that drops during the retry wait does not send a hello on the dead socket", async () => {
    const { client, socket } = await open();
    socket.recv(failed());
    await vi.advanceTimersByTimeAsync(0);
    socket.finishClose();
    await vi.advanceTimersByTimeAsync(5_000);
    expect(hellos(socket)).toHaveLength(1);
    client.close();
  });
});
