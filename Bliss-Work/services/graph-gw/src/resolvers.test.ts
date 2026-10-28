import { describe, expect, it, vi } from "vitest";
import { MAX_INBOX_PEERS } from "@taskboard/shared";
import { resolvers } from "./resolvers.js";

describe("inbox peer resolver response limits", () => {
  it("rejects too many malformed rows before validating elements", async () => {
    const upstream = {
      get: vi.fn(async () => Array.from({ length: MAX_INBOX_PEERS + 1 }, () => null)),
    };
    const result = await resolvers.Query.inboxPeers(
      null,
      { kinds: [] },
      {
        cfg: { messagingBase: "http://messaging.test" },
        caller: { authorization: "Bearer test", forwarded: {} },
        upstream,
      } as never,
    ).catch((error: unknown) => error);

    expect(result).toMatchObject({
      message: "messaging-svc returned too many inbox peers",
    });
    expect(upstream.get).toHaveBeenCalledWith(
      "messaging-svc",
      "http://messaging.test",
      "/api/v1/inbox/peers",
      { authorization: "Bearer test", forwarded: {} },
      { maxResponseBytes: expect.any(Number) },
    );
  });

  it("accepts the full messaging-service peer count", async () => {
    const upstream = {
      get: vi.fn(async () =>
        Array.from({ length: MAX_INBOX_PEERS }, (_, index) => ({
          peerId: `00000000-0000-4000-8000-${index.toString(16).padStart(12, "0")}`,
          username: "peer",
          displayName: "Peer",
          lastEventAt: "2026-10-26T00:00:00Z",
          unreadCount: 0,
          itemCount: 1,
        })),
      ),
    };
    const result = await resolvers.Query.inboxPeers(
      null,
      { kinds: [] },
      {
        cfg: { messagingBase: "http://messaging.test" },
        caller: { authorization: "******", forwarded: {} },
        upstream,
      } as never,
    );

    expect(result).toHaveLength(MAX_INBOX_PEERS);
  });
});
