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
});
