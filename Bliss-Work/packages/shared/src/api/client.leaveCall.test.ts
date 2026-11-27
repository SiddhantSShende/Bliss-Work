/**
 * leaveCall: the one request that says "I am no longer in this call".
 *
 * Two different things can produce it, and the server must tell them apart:
 *   - a person pressing Leave  → no body. For a host this ENDS the meeting for everyone;
 *   - LiveKit giving up on a dead connection → {"reason":"connection_lost"}. The server
 *     records the departure and never ends the call.
 *
 * What this pins is the safety property: a lost connection can only ever be sent as a
 * leave request carrying that reason. It can never be sent to /end, never lose its reason,
 * and an old caller that passes nothing still produces exactly the request old servers expect.
 */
import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiClient } from "./client";

const CALL = "22222222-2222-4222-8222-222222222222";
const client = () => new ApiClient({ messagingBase: "http://msg.test", getToken: async () => "tok" } as never);

function stub() {
  const fetchStub = vi.fn(async () => new Response(null, { status: 204 }));
  vi.stubGlobal("fetch", fetchStub);
  return fetchStub;
}
const sent = (f: ReturnType<typeof stub>) => f.mock.calls[0] as unknown as [string, RequestInit];

afterEach(() => vi.unstubAllGlobals());

describe("leaveCall", () => {
  it("with no options sends the exact body-less POST older servers and clients expect", async () => {
    const f = stub();
    await client().leaveCall(CALL);

    const [url, init] = sent(f);
    expect(url).toBe(`http://msg.test/api/v1/calls/${CALL}/leave`);
    expect(init.method).toBe("POST");
    expect(init.body).toBeUndefined();
    expect(init.keepalive).toBe(true);
  });

  it("with connection_lost sends that reason as a small JSON body to /leave", async () => {
    const f = stub();
    await client().leaveCall(CALL, { reason: "connection_lost" });

    const [url, init] = sent(f);
    expect(url).toBe(`http://msg.test/api/v1/calls/${CALL}/leave`);
    expect(init.method).toBe("POST");
    expect(JSON.parse(init.body as string)).toEqual({ reason: "connection_lost" });
    expect(init.keepalive).toBe(true);
  });

  it("never turns a lost connection into an end-the-meeting request", async () => {
    const f = stub();
    await client().leaveCall(CALL, { reason: "connection_lost" });

    for (const [url] of f.mock.calls as unknown as [string][]) {
      expect(url).not.toMatch(/\/end(\b|$)/);
    }
    expect(f).toHaveBeenCalledTimes(1);
  });

  it("an empty options object is still the plain deliberate leave", async () => {
    const f = stub();
    await client().leaveCall(CALL, {});

    expect(sent(f)[1].body).toBeUndefined();
  });
});
