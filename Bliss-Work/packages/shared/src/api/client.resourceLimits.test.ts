import { afterEach, describe, expect, it, vi } from "vitest";
import { z } from "zod";
import { ApiClient, ApiError } from "./client";
import {
  MAX_AUTH_DIRECTORY_ROWS,
  MAX_GRAPHQL_INBOX_RESPONSE_BYTES,
  MAX_INBOX_PEER_RESPONSE_BYTES,
  MAX_INBOX_PEERS,
} from "./responseLimits";

const client = () =>
  new ApiClient({
    authBase: "http://auth.test",
    messagingBase: "http://msg.test",
    graphBase: "http://graph.test",
    getToken: async () => "token",
  } as never);

const json = (body: unknown) => new Response(JSON.stringify(body), { status: 200 });

afterEach(() => vi.unstubAllGlobals());

describe("inbox peer response limits", () => {
  it("rejects oversized malformed arrays before validating their elements", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => json(Array.from({ length: MAX_INBOX_PEERS + 1 }, () => null))));

    await expect(client().inboxPeers()).rejects.toMatchObject({
      status: 502,
      message: "response exceeded configured collection limit",
    } satisfies Partial<ApiError>);
  });

  describe("directory response limits", () => {
    it("rejects an oversized malformed directory before validating its rows", async () => {
      vi.stubGlobal("fetch", vi.fn(async () => json(Array.from({ length: MAX_AUTH_DIRECTORY_ROWS + 1 }, () => null))));

      await expect(client().directory()).rejects.toMatchObject({
        status: 502,
        message: "response exceeded configured collection limit",
      } satisfies Partial<ApiError>);
    });
  });

  it("rejects an oversized malformed JSON body before parsing it", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => new Response("[".padEnd(MAX_INBOX_PEER_RESPONSE_BYTES + 1, "x"))));

    await expect(client().inboxPeers()).rejects.toMatchObject({
      status: 502,
      message: "response exceeded configured size limit",
    } satisfies Partial<ApiError>);
  });

  it("accepts the full service-contract peer count", async () => {
    const peers = Array.from({ length: MAX_INBOX_PEERS }, (_, index) => ({
      peerId: `${index.toString(16).padStart(8, "0")}-0000-4000-8000-000000000000`,
      username: "peer",
      displayName: "Peer",
      lastEventAt: "2026-01-01T00:00:00Z",
      unreadCount: 0,
      itemCount: 1,
    }));
    vi.stubGlobal("fetch", vi.fn(async () => json(peers)));

    await expect(client().inboxPeers()).resolves.toHaveLength(MAX_INBOX_PEERS);
  });

  it("checks GraphQL arrays before the operation schema validates their elements", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => json({ data: { inboxPeers: Array.from({ length: MAX_INBOX_PEERS + 1 }, () => null) } })),
    );

    await expect(
      client().graphql(
        "InboxOverview",
        { kinds: ["MAIL"] },
        z.object({ inboxPeers: z.array(z.object({ peerId: z.string() })) }),
        {
          maxBytes: MAX_GRAPHQL_INBOX_RESPONSE_BYTES,
          arrayPath: ["inboxPeers"],
          maxArrayLength: MAX_INBOX_PEERS,
        },
      ),
    ).rejects.toMatchObject({
      status: 502,
      message: "response exceeded configured collection limit",
    } satisfies Partial<ApiError>);
  });
});
