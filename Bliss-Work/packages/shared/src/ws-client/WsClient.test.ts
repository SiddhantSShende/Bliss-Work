/**
 * close() followed straight away by connect() is how the client changes
 * membership (an org switch) and how a signed-out client is revived. A real
 * socket finishes closing LATER, so the old socket's `onclose` lands after the
 * new socket is already up — and it used to act on the client's shared state:
 * report "closed", stop the NEW socket's heartbeat, and queue a reconnect.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { WsClient, reconnectDelayMs, type WsStatus } from "./WsClient";

class FakeSocket {
  static instances: FakeSocket[] = [];
  readyState = 0;
  sent: string[] = [];
  onopen?: () => void;
  onclose?: (ev?: { code?: number; reason?: string }) => void;
  onmessage?: (ev: { data: string }) => void;
  onerror?: () => void;
  constructor(public url: string) {
    FakeSocket.instances.push(this);
  }
  send(data: string) {
    this.sent.push(data);
  }
  /** Like a real socket, closing starts a handshake; `onclose` fires when it ends. */
  close() {
    this.readyState = 2;
  }
  open() {
    this.readyState = 1;
    this.onopen?.();
  }
  finishClose(reason?: string) {
    this.readyState = 3;
    this.onclose?.(reason === undefined ? undefined : { code: 1008, reason });
  }
}

const pings = (s: FakeSocket) => s.sent.filter((f) => f.includes('"ping"')).length;

function makeClient() {
  const client = new WsClient({
    url: "wss://gateway.test/ws",
    getToken: async () => "token",
    WebSocketImpl: FakeSocket as unknown as typeof WebSocket,
  });
  const statuses: WsStatus[] = [];
  client.onStatus((s) => statuses.push(s));
  return { client, statuses };
}

beforeEach(() => {
  FakeSocket.instances = [];
  vi.useFakeTimers();
});
afterEach(() => vi.useRealTimers());

describe("WsClient socket replacement", () => {
  it("does not send frames or pings unless the current socket is open", async () => {
    const { client } = makeClient();
    await client.connect();
    const socket = FakeSocket.instances[0]!;
    const frame = { type: "typing", toUserId: "peer", conversationId: "conversation", state: "start" } as const;

    client.sendFrame(frame);
    expect(socket.sent).toHaveLength(0);

    socket.open();
    expect(socket.sent).toHaveLength(1); // hello
    socket.readyState = 2;
    client.sendFrame(frame);
    await vi.advanceTimersByTimeAsync(20_000);

    expect(socket.sent).toHaveLength(1);
  });

  it("keeps message acknowledgements queued until a replacement socket opens", async () => {
    const { client } = makeClient();
    await client.connect();
    const oldSocket = FakeSocket.instances[0]!;
    oldSocket.open();
    oldSocket.onmessage?.({
      data: JSON.stringify({
        type: "message.created",
        eventId: "00000000-0000-4000-8000-000000000001",
        orgId: "00000000-0000-4000-8000-000000000002",
        occurredAt: "2026-09-30T09:00:00.000Z",
        conversationId: "00000000-0000-4000-8000-000000000003",
        messageId: "00000000-0000-4000-8000-000000000004",
        seq: 1,
        senderId: "00000000-0000-4000-8000-000000000005",
        recipientId: "00000000-0000-4000-8000-000000000006",
        body: "hello",
        clientMsgId: "00000000-0000-4000-8000-000000000007",
      }),
    });

    oldSocket.readyState = 2;
    await vi.advanceTimersByTimeAsync(500);
    expect(oldSocket.sent).toHaveLength(1); // hello only

    oldSocket.finishClose();
    await client.connect();
    const newSocket = FakeSocket.instances[1]!;
    newSocket.open();

    expect(newSocket.sent.map((frame) => JSON.parse(frame).type)).toEqual(["hello", "message.ack"]);
    client.close();
  });

  it("recognizes integration activity events emitted by integrations-svc", async () => {
    const { client } = makeClient();
    const socketEvents: string[] = [];
    const warning = vi.spyOn(console, "warn").mockImplementation(() => {});
    client.on((event) => socketEvents.push(event.type));
    await client.connect();
    const socket = FakeSocket.instances[0]!;
    socket.open();

    socket.onmessage?.({
      data: JSON.stringify({
        type: "integration.activity.created",
        eventId: "00000000-0000-4000-8000-000000000001",
        orgId: "00000000-0000-4000-8000-000000000002",
        occurredAt: "2026-09-30T09:00:00.000Z",
        recipientId: "00000000-0000-4000-8000-000000000003",
        activityId: "00000000-0000-4000-8000-000000000004",
        connectionId: "00000000-0000-4000-8000-000000000005",
        provider: "gmail",
        kind: "email",
        direction: "outbound",
      }),
    });
    socket.onmessage?.({
      data: JSON.stringify({
        type: "message.created",
        eventId: "00000000-0000-4000-8000-000000000006",
        orgId: "00000000-0000-4000-8000-000000000002",
        occurredAt: "2026-09-30T09:00:00.000Z",
        conversationId: "00000000-0000-4000-8000-000000000007",
        messageId: "00000000-0000-4000-8000-000000000008",
        seq: 1,
        senderId: "00000000-0000-4000-8000-000000000009",
        recipientId: "00000000-0000-4000-8000-000000000003",
        body: "hello",
        clientMsgId: "00000000-0000-4000-8000-000000000010",
      }),
    });

    expect(socketEvents).toContain("integration.activity.created");
    expect(socketEvents).toContain("message.created");
    expect(warning).not.toHaveBeenCalled();
    warning.mockRestore();
    client.close();
  });

  it("does not create competing sockets when close/connect overlap token lookup", async () => {
    let resolveToken!: (token: string) => void;
    const token = new Promise<string>((resolve) => { resolveToken = resolve; });
    const client = new WsClient({
      url: "wss://gateway.test/ws",
      getToken: () => token,
      WebSocketImpl: FakeSocket as unknown as typeof WebSocket,
    });

    const firstConnect = client.connect();
    client.close();
    const secondConnect = client.connect();
    resolveToken("token");
    await Promise.all([firstConnect, secondConnect]);

    expect(FakeSocket.instances).toHaveLength(1);
  });

  it("is not disturbed by the late close of the socket it replaced", async () => {
    const { client, statuses } = makeClient();
    await client.connect();
    const [oldSocket] = FakeSocket.instances;
    oldSocket!.open();

    client.close();
    await client.connect(); // e.g. the org changed
    const newSocket = FakeSocket.instances[1]!;
    newSocket.open();
    expect(statuses.at(-1)).toBe("open");

    oldSocket!.finishClose(); // the old handshake finishes only now

    expect(statuses.at(-1)).toBe("open"); // not reported as closed
    await vi.advanceTimersByTimeAsync(25_000);
    expect(pings(newSocket)).toBeGreaterThanOrEqual(1); // heartbeat still running
    expect(FakeSocket.instances).toHaveLength(2);
  });

  it("still reconnects when the CURRENT socket drops", async () => {
    const { client, statuses } = makeClient();
    await client.connect();
    const socket = FakeSocket.instances[0]!;
    socket.open();

    socket.finishClose();
    expect(statuses.at(-1)).toBe("closed");
    await vi.advanceTimersByTimeAsync(35_000);

    expect(FakeSocket.instances.length).toBeGreaterThanOrEqual(2);
  });

  it("does not reconnect after a deliberate close", async () => {
    const { client } = makeClient();
    await client.connect();
    const socket = FakeSocket.instances[0]!;
    socket.open();

    client.close();
    socket.finishClose();
    await vi.advanceTimersByTimeAsync(60_000);

    expect(FakeSocket.instances).toHaveLength(1);
  });
});

describe("WsClient handler isolation", () => {
  const msgFrame = (eventId: string) =>
    JSON.stringify({
      type: "message.created",
      eventId,
      orgId: "00000000-0000-4000-8000-000000000002",
      occurredAt: "2026-09-30T09:00:00.000Z",
      conversationId: "00000000-0000-4000-8000-000000000003",
      messageId: "00000000-0000-4000-8000-000000000004",
      seq: 1,
      senderId: "00000000-0000-4000-8000-000000000005",
      recipientId: "00000000-0000-4000-8000-000000000006",
      body: "hello",
      clientMsgId: "00000000-0000-4000-8000-000000000007",
    });

  it("keeps delivering an event to later handlers when an earlier one throws", async () => {
    const { client } = makeClient();
    const err = vi.spyOn(console, "error").mockImplementation(() => {});
    const seen: string[] = [];
    client.on(() => {
      throw new Error("boom");
    });
    client.on((e) => seen.push(e.type));
    await client.connect();
    const socket = FakeSocket.instances[0]!;
    socket.open();

    socket.onmessage?.({ data: msgFrame("00000000-0000-4000-8000-000000000001") });
    expect(seen).toEqual(["message.created"]);
    expect(err).toHaveBeenCalled();

    // The eventId is deduped from now on, so a redelivery must not re-run handlers.
    socket.onmessage?.({ data: msgFrame("00000000-0000-4000-8000-000000000001") });
    expect(seen).toHaveLength(1);
    err.mockRestore();
    client.close();
  });

  it("keeps notifying later status handlers when an earlier one throws", async () => {
    const { client } = makeClient();
    const err = vi.spyOn(console, "error").mockImplementation(() => {});
    const later: WsStatus[] = [];
    client.onStatus(() => {
      throw new Error("boom");
    });
    client.onStatus((s) => later.push(s));
    await client.connect();
    FakeSocket.instances[0]!.open();

    expect(later).toContain("connecting");
    expect(later).toContain("open");
    err.mockRestore();
    client.close();
  });
});

describe("WsClient mail.delivered", () => {
  it("accepts a frame with `members` stripped, as ws-gateway's DeliveryPayload always sends it", async () => {
    // Regression test for the bug where every mail.delivered frame was
    // dropped: ws-gateway's contract.DeliveryPayload strips the
    // routing-only `members` field from every event before it reaches a
    // client (live or replayed), but the MailDelivered schema used to
    // require that field.
    const { client } = makeClient();
    const warning = vi.spyOn(console, "warn").mockImplementation(() => {});
    const seen: unknown[] = [];
    client.on((e) => seen.push(e));
    await client.connect();
    const socket = FakeSocket.instances[0]!;
    socket.open();

    socket.onmessage?.({
      data: JSON.stringify({
        type: "mail.delivered",
        eventId: "00000000-0000-4000-8000-000000000001",
        orgId: "00000000-0000-4000-8000-000000000002",
        occurredAt: "2026-09-30T09:00:00.000Z",
        mailId: "00000000-0000-4000-8000-000000000003",
        senderId: "00000000-0000-4000-8000-000000000004",
        // no `members` key — this is the actual wire shape in production.
      }),
    });

    expect(seen).toHaveLength(1);
    expect(warning).not.toHaveBeenCalled();
    warning.mockRestore();
    client.close();
  });

  it("still drops a mail.delivered frame missing a required field", async () => {
    const { client } = makeClient();
    const warning = vi.spyOn(console, "warn").mockImplementation(() => {});
    const seen: unknown[] = [];
    client.on((e) => seen.push(e));
    await client.connect();
    const socket = FakeSocket.instances[0]!;
    socket.open();

    socket.onmessage?.({
      data: JSON.stringify({
        type: "mail.delivered",
        eventId: "00000000-0000-4000-8000-000000000001",
        orgId: "00000000-0000-4000-8000-000000000002",
        occurredAt: "2026-09-30T09:00:00.000Z",
        senderId: "00000000-0000-4000-8000-000000000004",
        body: "private message that must not appear in console output",
        senderEmail: "person@example.test",
        // mailId is missing — this must still be rejected.
      }),
    });

    expect(seen).toHaveLength(0);
    expect(warning).toHaveBeenCalledWith("[ws] dropped unrecognized frame", {
      type: "mail.delivered",
      issueCount: 1,
      firstIssue: { path: ["mailId"], code: "invalid_type" },
    });
    expect(JSON.stringify(warning.mock.calls)).not.toContain("private message");
    expect(JSON.stringify(warning.mock.calls)).not.toContain("person@example.test");
    warning.mockRestore();
    client.close();
  });
});

/**
 * Token renewal. The gateway asks (`token.refresh.required`) shortly before the
 * access token expires; the client answers on the SAME socket and the gateway
 * confirms. A successful renewal must cost nothing visible: no close, no status
 * change, no second `hello`, no replay, no resync.
 */
describe("WsClient token renewal", () => {
  const b64url = (o: object) => Buffer.from(JSON.stringify(o)).toString("base64url");
  /** An unsigned JWT-shaped string; WsClient only reads `exp`. */
  const jwt = (expInSec: number) => `h.${b64url({ exp: Math.floor(Date.now() / 1000) + expInSec })}.s`;
  const frames = (s: FakeSocket) => s.sent.map((f) => JSON.parse(f) as { type: string; token?: string });
  const renews = (s: FakeSocket) => frames(s).filter((f) => f.type === "auth.renew");
  const deliver = (s: FakeSocket, frame: object) => s.onmessage?.({ data: JSON.stringify(frame) });
  const REQUIRED = { type: "token.refresh.required" };

  async function setup(opts: { refresh?: () => Promise<string>; isDead?: () => boolean } = {}) {
    const state = { current: jwt(60) };
    const refreshToken = vi.fn(opts.refresh ?? (async () => (state.current = jwt(300))));
    const client = new WsClient({
      url: "wss://gateway.test/ws",
      getToken: async () => state.current,
      refreshToken,
      isDead: opts.isDead,
      WebSocketImpl: FakeSocket as unknown as typeof WebSocket,
    });
    const statuses: WsStatus[] = [];
    client.onStatus((s) => statuses.push(s));
    await client.connect();
    const socket = FakeSocket.instances[0]!;
    socket.open();
    statuses.length = 0; // only what happens AFTER the socket is up matters
    return { client, socket, state, refreshToken, statuses };
  }

  it("answers the request with auth.renew on the same socket, and an accepted renewal changes nothing else", async () => {
    const { client, socket, refreshToken, statuses } = await setup();
    const helloCount = frames(socket).filter((f) => f.type === "hello").length;

    deliver(socket, REQUIRED);
    await vi.advanceTimersByTimeAsync(0);
    expect(refreshToken).toHaveBeenCalledTimes(1);
    expect(renews(socket)).toHaveLength(1);
    expect(renews(socket)[0]!.token).toMatch(/^h\./);

    deliver(socket, { type: "auth.renewed", expiresAt: 1_900_000_000 });
    await vi.advanceTimersByTimeAsync(0);

    expect(FakeSocket.instances).toHaveLength(1); // no reconnect
    expect(socket.readyState).toBe(1); // not closed
    expect(statuses).toEqual([]); // no "reauth", no "closed", no "open" (so no resync)
    expect(frames(socket).filter((f) => f.type === "hello")).toHaveLength(helloCount); // no new catch-up
    client.close();
  });

  it("uses a newer token already in hand instead of rotating the refresh token again", async () => {
    const { client, socket, state, refreshToken } = await setup();
    state.current = jwt(300); // the app's own proactive refresh got there first

    deliver(socket, REQUIRED);
    await vi.advanceTimersByTimeAsync(0);

    expect(refreshToken).not.toHaveBeenCalled();
    expect(renews(socket)[0]!.token).toBe(state.current);
    client.close();
  });

  it("refreshes when the token in hand is the one the gateway already holds", async () => {
    const { client, socket, refreshToken } = await setup(); // current === the handshake token
    deliver(socket, REQUIRED);
    await vi.advanceTimersByTimeAsync(0);
    expect(refreshToken).toHaveBeenCalledTimes(1);
    client.close();
  });

  it("starts only one renewal per socket however many requests or timers arrive", async () => {
    let release!: (t: string) => void;
    const { client, socket, refreshToken } = await setup({ refresh: () => new Promise<string>((r) => (release = r)) });

    deliver(socket, REQUIRED);
    deliver(socket, REQUIRED);
    deliver(socket, REQUIRED);
    await vi.advanceTimersByTimeAsync(0);
    expect(refreshToken).toHaveBeenCalledTimes(1);

    release(jwt(300));
    await vi.advanceTimersByTimeAsync(0);
    expect(renews(socket)).toHaveLength(1);
    client.close();
  });

  it("lets a later request start a fresh renewal once the previous one is confirmed", async () => {
    const { client, socket, refreshToken } = await setup();
    deliver(socket, REQUIRED);
    await vi.advanceTimersByTimeAsync(0);
    deliver(socket, { type: "auth.renewed" });
    await vi.advanceTimersByTimeAsync(0);

    deliver(socket, REQUIRED); // next token lifetime
    await vi.advanceTimersByTimeAsync(0);
    expect(refreshToken).toHaveBeenCalledTimes(2);
    expect(renews(socket)).toHaveLength(2);
    client.close();
  });

  it("releases the guard if an older gateway never confirms, without touching the socket", async () => {
    const { client, socket, refreshToken } = await setup();
    deliver(socket, REQUIRED);
    await vi.advanceTimersByTimeAsync(0);
    await vi.advanceTimersByTimeAsync(10_000); // RENEW_ACK_TIMEOUT_MS

    expect(socket.readyState).toBe(1);
    deliver(socket, REQUIRED);
    await vi.advanceTimersByTimeAsync(0);
    // The token from the first attempt is still the newest one in hand, so it is
    // simply sent again — no second rotation of the refresh token.
    expect(refreshToken).toHaveBeenCalledTimes(1);
    expect(renews(socket)).toHaveLength(2);
    client.close();
  });

  it("retries once with a freshly refreshed token after an 'invalid' refusal", async () => {
    const { client, socket, refreshToken } = await setup();
    deliver(socket, REQUIRED);
    await vi.advanceTimersByTimeAsync(0);
    deliver(socket, { type: "auth.renew_failed", reason: "invalid" });
    await vi.advanceTimersByTimeAsync(0);

    expect(refreshToken).toHaveBeenCalledTimes(2);
    expect(renews(socket)).toHaveLength(2);
    expect(socket.readyState).toBe(1); // still bounded: one retry, socket kept for now
    client.close();
  });

  it("gives up after the retry is also refused, closes, and reconnects with a fresh handshake token", async () => {
    const { client, socket, state } = await setup();
    deliver(socket, REQUIRED);
    await vi.advanceTimersByTimeAsync(0);
    deliver(socket, { type: "auth.renew_failed", reason: "invalid" });
    await vi.advanceTimersByTimeAsync(0);
    deliver(socket, { type: "auth.renew_failed", reason: "invalid" });
    await vi.advanceTimersByTimeAsync(0);

    expect(renews(socket)).toHaveLength(2); // no third attempt
    expect(socket.readyState).toBe(2); // closing

    state.current = jwt(300);
    socket.finishClose();
    await vi.advanceTimersByTimeAsync(2_000); // first backoff step
    expect(FakeSocket.instances).toHaveLength(2);
    expect(FakeSocket.instances[1]!.url).toContain(encodeURIComponent(state.current));
    client.close();
  });

  it.each(["identity_mismatch", "session_mismatch"])("treats '%s' as final: no retry, socket closed", async (reason) => {
    const { client, socket, refreshToken } = await setup();
    deliver(socket, REQUIRED);
    await vi.advanceTimersByTimeAsync(0);
    deliver(socket, { type: "auth.renew_failed", reason });
    await vi.advanceTimersByTimeAsync(0);

    expect(refreshToken).toHaveBeenCalledTimes(1);
    expect(renews(socket)).toHaveLength(1);
    expect(socket.readyState).toBe(2);
    client.close();
  });

  it("keeps the socket and sends nothing when the refresh itself fails (the gateway will ask again)", async () => {
    const { client, socket, refreshToken } = await setup({ refresh: async () => Promise.reject(new Error("offline")) });
    deliver(socket, REQUIRED);
    await vi.advanceTimersByTimeAsync(0);

    expect(renews(socket)).toHaveLength(0);
    expect(socket.readyState).toBe(1);
    deliver(socket, REQUIRED); // the reminder
    await vi.advanceTimersByTimeAsync(0);
    expect(refreshToken).toHaveBeenCalledTimes(2);
    client.close();
  });

  it("parks the socket when the refresh fails because the session is dead", async () => {
    let dead = false;
    const { client, socket } = await setup({
      refresh: async () => {
        dead = true;
        throw new Error("revoked");
      },
      isDead: () => dead,
    });
    deliver(socket, REQUIRED);
    await vi.advanceTimersByTimeAsync(0);

    expect(socket.readyState).toBe(2);
    socket.finishClose();
    await vi.advanceTimersByTimeAsync(60_000);
    expect(FakeSocket.instances).toHaveLength(1); // no reconnect storm into a dead session
    client.close();
  });

  it("sends nothing and leaves no timers behind when closed while the refresh is in flight", async () => {
    let release!: (t: string) => void;
    const { client, socket } = await setup({ refresh: () => new Promise<string>((r) => (release = r)) });
    deliver(socket, REQUIRED);
    await vi.advanceTimersByTimeAsync(0);

    client.close();
    release(jwt(300));
    await vi.advanceTimersByTimeAsync(0);

    expect(renews(socket)).toHaveLength(0);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("does not send a renewal for an old socket onto its replacement", async () => {
    let release!: (t: string) => void;
    const { client, socket } = await setup({ refresh: () => new Promise<string>((r) => (release = r)) });
    deliver(socket, REQUIRED);
    await vi.advanceTimersByTimeAsync(0);

    socket.readyState = 2;
    socket.finishClose(); // old socket gone; the client schedules a reconnect
    await vi.advanceTimersByTimeAsync(2_000);
    const replacement = FakeSocket.instances[1]!;
    replacement.open();

    release(jwt(300));
    await vi.advanceTimersByTimeAsync(0);
    expect(renews(replacement)).toHaveLength(0);
    expect(renews(socket)).toHaveLength(0);
    client.close();
  });

  it("clears its confirmation timer when the socket closes", async () => {
    const { client, socket } = await setup();
    deliver(socket, REQUIRED);
    await vi.advanceTimersByTimeAsync(0);
    client.close();
    expect(vi.getTimerCount()).toBe(0);
  });
});

describe("reconnectDelayMs", () => {
  it("doubles the window from 1s to the 30s cap, with half of each step fixed", () => {
    const steps = [1, 2, 3, 4, 5, 6, 7, 8].map((n) => 1_000 * 2 ** (n - 1));
    steps.forEach((step, i) => {
      const capped = Math.min(30_000, step);
      expect(reconnectDelayMs(i + 1, () => 0)).toBe(capped / 2);
      expect(reconnectDelayMs(i + 1, () => 1)).toBe(capped);
    });
  });

  it("never exceeds the cap, however many attempts have failed", () => {
    for (const n of [10, 50, 1_000, 100_000]) {
      expect(reconnectDelayMs(n, () => 1)).toBe(30_000);
      expect(reconnectDelayMs(n, () => 0)).toBe(15_000);
    }
  });

  it("is spread across a real range rather than a narrow band", () => {
    const samples = Array.from({ length: 200 }, (_, i) => reconnectDelayMs(4, () => i / 199));
    expect(Math.min(...samples)).toBe(4_000);
    expect(Math.max(...samples)).toBe(8_000);
    expect(new Set(samples).size).toBeGreaterThan(150);
  });
});

describe("WsClient reconnect loop", () => {
  const dialCount = () => FakeSocket.instances.length;

  /** Fails the newest socket the way a refused/unreachable dial does. */
  const failDial = () => FakeSocket.instances.at(-1)!.finishClose();

  afterEach(() => vi.restoreAllMocks());

  it("backs off exponentially across repeated failures and keeps recovering", async () => {
    vi.spyOn(Math, "random").mockReturnValue(0); // the shortest wait of each step
    const { client } = makeClient();
    await client.connect();
    expect(dialCount()).toBe(1);

    // Waits: 500, 1000, 2000, 4000 ms.
    for (const [wait, expected] of [[500, 2], [1_000, 3], [2_000, 4], [4_000, 5]] as const) {
      failDial();
      await vi.advanceTimersByTimeAsync(wait - 1);
      expect(dialCount()).toBe(expected - 1); // not yet
      await vi.advanceTimersByTimeAsync(1);
      expect(dialCount()).toBe(expected);
    }
    client.close();
  });

  it("recovers promptly once the gateway is back: the first success ends the failures", async () => {
    vi.spyOn(Math, "random").mockReturnValue(0);
    const { client, statuses } = makeClient();
    await client.connect();
    for (let i = 0; i < 3; i++) {
      failDial();
      await vi.advanceTimersByTimeAsync(30_000);
    }
    FakeSocket.instances.at(-1)!.open();
    expect(statuses.at(-1)).toBe("open");
    client.close();
  });

  it("does not reset the backoff just because the upgrade succeeded and the socket then died", async () => {
    vi.spyOn(Math, "random").mockReturnValue(0);
    const { client } = makeClient();
    await client.connect();

    // Accept-then-close, repeatedly: the old behaviour redialed at the first
    // step every time.
    FakeSocket.instances[0]!.open();
    FakeSocket.instances[0]!.finishClose(); // attempt 1 -> 500ms
    await vi.advanceTimersByTimeAsync(500);
    FakeSocket.instances[1]!.open();
    FakeSocket.instances[1]!.finishClose(); // attempt 2 -> 1000ms
    await vi.advanceTimersByTimeAsync(999);
    expect(dialCount()).toBe(2);
    await vi.advanceTimersByTimeAsync(1);
    expect(dialCount()).toBe(3);
    FakeSocket.instances[2]!.open();
    FakeSocket.instances[2]!.finishClose(); // attempt 3 -> 2000ms
    await vi.advanceTimersByTimeAsync(1_999);
    expect(dialCount()).toBe(3);
    await vi.advanceTimersByTimeAsync(1);
    expect(dialCount()).toBe(4);
    client.close();
  });

  it("resets the backoff once a socket has stayed up long enough", async () => {
    vi.spyOn(Math, "random").mockReturnValue(0);
    const { client } = makeClient();
    await client.connect();
    for (let i = 0; i < 3; i++) {
      failDial();
      await vi.advanceTimersByTimeAsync(30_000);
    }
    const stable = FakeSocket.instances.at(-1)!;
    stable.open();
    await vi.advanceTimersByTimeAsync(30_000); // proves itself
    const before = dialCount();
    stable.finishClose();
    await vi.advanceTimersByTimeAsync(500); // back at the first step
    expect(dialCount()).toBe(before + 1);
    client.close();
  });

  it("lets a host-forwarded connect() recover promptly, and leaves exactly one attempt in flight", async () => {
    vi.spyOn(Math, "random").mockReturnValue(0);
    const { client } = makeClient();
    await client.connect();
    for (let i = 0; i < 2; i++) {
      failDial();
      await vi.advanceTimersByTimeAsync(30_000);
    }
    const before = dialCount();

    failDial(); // another drop: a reconnect wait is armed
    await client.connect(); // the host forwards a fresh token
    expect(dialCount()).toBe(before + 1); // dialed now rather than after the wait
    await client.connect(); // while that socket is still connecting: no second one
    expect(dialCount()).toBe(before + 1);

    // The superseded wait must not fire a second, competing dial.
    await vi.advanceTimersByTimeAsync(60_000);
    expect(dialCount()).toBe(before + 1);
    client.close();
  });

  it("runs one reconnect chain however many triggers fire", async () => {
    vi.spyOn(Math, "random").mockReturnValue(0);
    const { client } = makeClient();
    await client.connect();
    const socket = FakeSocket.instances[0]!;
    socket.open();

    socket.finishClose();
    socket.finishClose(); // a duplicate close notification
    expect(vi.getTimerCount()).toBe(1); // a single pending reconnect

    await client.connect(); // a host forward during the wait
    await vi.advanceTimersByTimeAsync(5_000);
    expect(dialCount()).toBe(2);
    client.close();
  });

  it("leaves no timers behind after close(), whatever phase it lands in", async () => {
    vi.spyOn(Math, "random").mockReturnValue(0);
    const { client } = makeClient();
    await client.connect();
    const socket = FakeSocket.instances[0]!;
    socket.open(); // ping, replay, stability and connect timers are now live
    socket.finishClose(); // reconnect wait pending
    client.close();
    expect(vi.getTimerCount()).toBe(0);
    await vi.advanceTimersByTimeAsync(120_000);
    expect(dialCount()).toBe(1);

    // And while a socket is still inside its stability window.
    const { client: c2 } = makeClient();
    await c2.connect();
    FakeSocket.instances.at(-1)!.open();
    c2.close();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("stability timer of a replaced socket cannot reset the backoff of its successor", async () => {
    vi.spyOn(Math, "random").mockReturnValue(0);
    const { client } = makeClient();
    await client.connect();
    failDial();
    await vi.advanceTimersByTimeAsync(500);
    failDial();
    await vi.advanceTimersByTimeAsync(1_000); // third dial, attempt counter is 2
    const third = FakeSocket.instances.at(-1)!;
    third.open();
    third.finishClose(); // before 30s: attempt becomes 3 (wait 2000)
    await vi.advanceTimersByTimeAsync(1_999);
    expect(dialCount()).toBe(3);
    await vi.advanceTimersByTimeAsync(1);
    expect(dialCount()).toBe(4);
    client.close();
  });
});

describe("WsClient refresh after a refused token", () => {
  const b64url = (o: object) => Buffer.from(JSON.stringify(o)).toString("base64url");
  /** Unsigned JWT-shaped string; `tag` makes two live tokens distinguishable. WsClient only reads `exp`. */
  const jwt = (tag: string) => `h.${b64url({ exp: Math.floor(Date.now() / 1000) + 600, tag })}.s`;
  const tokenOf = (s: FakeSocket) => new URL(s.url).searchParams.get("token");

  afterEach(() => vi.restoreAllMocks());

  function setup(refresh?: () => Promise<string>) {
    vi.spyOn(Math, "random").mockReturnValue(0);
    const state = { current: jwt("stale") };
    const refreshToken = vi.fn(refresh ?? (async () => (state.current = jwt("fresh"))));
    const client = new WsClient({
      url: "wss://gateway.test/ws",
      getToken: async () => state.current,
      refreshToken,
      WebSocketImpl: FakeSocket as unknown as typeof WebSocket,
    });
    return { client, state, refreshToken };
  }

  it("refreshes BEFORE redialling after the gateway closes an open socket as 'authorization changed'", async () => {
    const { client, refreshToken } = setup();
    await client.connect();
    const first = FakeSocket.instances[0]!;
    first.open();
    expect(refreshToken).not.toHaveBeenCalled();

    first.finishClose("authorization changed");
    await vi.advanceTimersByTimeAsync(1_000);

    expect(refreshToken).toHaveBeenCalledTimes(1);
    expect(FakeSocket.instances).toHaveLength(2);
    client.close();
  });

  it("dials with the refreshed token, not the stale one", async () => {
    const { client, state } = setup();
    const stale = state.current;
    await client.connect();
    FakeSocket.instances[0]!.open();
    FakeSocket.instances[0]!.finishClose("authorization changed");
    await vi.advanceTimersByTimeAsync(1_000);

    const dialled = tokenOf(FakeSocket.instances[1]!);
    expect(dialled).toBe(state.current);
    expect(dialled).not.toBe(stale);
    client.close();
  });

  it("does not refresh after an ordinary close of an open socket", async () => {
    const { client, refreshToken } = setup();
    await client.connect();
    FakeSocket.instances[0]!.open();
    FakeSocket.instances[0]!.finishClose(); // network blip: no reason
    await vi.advanceTimersByTimeAsync(1_000);
    FakeSocket.instances[1]!.open();
    FakeSocket.instances[1]!.finishClose("going away");
    await vi.advanceTimersByTimeAsync(1_000);

    expect(refreshToken).not.toHaveBeenCalled();
    expect(FakeSocket.instances).toHaveLength(3);
    client.close();
  });

  it("spends one refresh on a run of refused handshakes, not one per backoff step", async () => {
    const { client, refreshToken } = setup();
    await client.connect();
    for (let i = 0; i < 5; i++) {
      FakeSocket.instances.at(-1)!.finishClose(); // never opened: the handshake was refused
      await vi.advanceTimersByTimeAsync(30_000);
    }
    expect(FakeSocket.instances).toHaveLength(6);
    expect(refreshToken).toHaveBeenCalledTimes(1);
    client.close();
  });

  it("gives the allowance back once a socket opens", async () => {
    const { client, refreshToken } = setup();
    await client.connect();
    FakeSocket.instances[0]!.finishClose(); // refused
    await vi.advanceTimersByTimeAsync(30_000);
    expect(refreshToken).toHaveBeenCalledTimes(1);

    FakeSocket.instances[1]!.open();
    FakeSocket.instances[1]!.finishClose("going away");
    await vi.advanceTimersByTimeAsync(30_000);
    FakeSocket.instances[2]!.finishClose(); // refused again, later
    await vi.advanceTimersByTimeAsync(30_000);

    expect(refreshToken).toHaveBeenCalledTimes(2);
    client.close();
  });

  it("still dials with the token in hand when the refresh itself fails", async () => {
    const { client, state, refreshToken } = setup(async () => {
      throw new Error("offline");
    });
    await client.connect();
    FakeSocket.instances[0]!.open();
    FakeSocket.instances[0]!.finishClose("authorization changed");
    await vi.advanceTimersByTimeAsync(1_000);

    expect(refreshToken).toHaveBeenCalledTimes(1);
    expect(FakeSocket.instances).toHaveLength(2);
    expect(tokenOf(FakeSocket.instances[1]!)).toBe(state.current);
    client.close();
  });

  it("does not dial at all when the refresh reveals the session is over", async () => {
    let dead = false;
    vi.spyOn(Math, "random").mockReturnValue(0);
    const client = new WsClient({
      url: "wss://gateway.test/ws",
      getToken: async () => jwt("stale"),
      refreshToken: async () => {
        dead = true;
        throw new Error("revoked");
      },
      isDead: () => dead,
      WebSocketImpl: FakeSocket as unknown as typeof WebSocket,
    });
    await client.connect();
    FakeSocket.instances[0]!.open();
    FakeSocket.instances[0]!.finishClose("authorization changed");
    await vi.advanceTimersByTimeAsync(60_000);

    expect(FakeSocket.instances).toHaveLength(1);
    client.close();
  });
});
