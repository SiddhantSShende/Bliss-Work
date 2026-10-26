import { afterEach, describe, expect, it, vi } from "vitest";
import { z } from "zod";
import { ApiClient, ApiError } from "./client";
import {
  MAX_AUTH_DIRECTORY_ROWS,
  MAX_GRAPHQL_INBOX_RESPONSE_BYTES,
  MAX_INBOX_PEER_RESPONSE_BYTES,
  MAX_INBOX_PEERS,
  MAX_USER_ROLES,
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

  it("rejects an oversized malformed JSON body before parsing it", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => new Response("[".padEnd(MAX_INBOX_PEER_RESPONSE_BYTES + 1, "x"))));

    await expect(client().inboxPeers()).rejects.toMatchObject({
      status: 502,
      message: "response exceeded configured size limit",
    } satisfies Partial<ApiError>);
  });

  it("accepts a body exactly at the byte limit", async () => {
    const response = `[]${" ".repeat(MAX_INBOX_PEER_RESPONSE_BYTES - 2)}`;
    vi.stubGlobal("fetch", vi.fn(async () => new Response(response)));

    await expect(client().inboxPeers()).resolves.toEqual([]);
  });

  it("cancels a response rejected from its oversized Content-Length", async () => {
    const cancel = vi.fn();
    const body = new ReadableStream<Uint8Array>({ cancel });
    vi.stubGlobal("fetch", vi.fn(async () => new Response(body, {
      headers: { "content-length": String(MAX_INBOX_PEER_RESPONSE_BYTES + 1) },
    })));

    await expect(client().inboxPeers()).rejects.toMatchObject({
      status: 502,
      message: "response exceeded configured size limit",
    } satisfies Partial<ApiError>);
    expect(cancel).toHaveBeenCalledOnce();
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

describe("directory response limits", () => {
  it("rejects an oversized malformed directory before validating its rows", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => json(Array.from({ length: MAX_AUTH_DIRECTORY_ROWS + 1 }, () => null))));

    await expect(client().directory()).rejects.toMatchObject({
      status: 502,
      message: "response exceeded configured collection limit",
    } satisfies Partial<ApiError>);
  });

  it("accepts the full auth-service directory row limit", async () => {
    const users = Array.from({ length: MAX_AUTH_DIRECTORY_ROWS }, (_, index) => ({
      id: `00000000-0000-4000-8000-${index.toString(16).padStart(12, "0")}`,
      orgId: "00000000-0000-4000-8000-000000000001",
      username: `user-${index}`,
      displayName: `User ${index}`,
      email: `user-${index}@example.test`,
      roles: ["member"],
    }));
    vi.stubGlobal("fetch", vi.fn(async () => json(users)));

    await expect(client().directory()).resolves.toHaveLength(MAX_AUTH_DIRECTORY_ROWS);
  });

  it("rejects oversized role arrays in directory rows before validating their elements", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => json([{ roles: Array.from({ length: MAX_USER_ROLES + 1 }, () => null) }])));

    await expect(client().directory()).rejects.toMatchObject({
      status: 502,
      message: "response exceeded configured collection limit",
    } satisfies Partial<ApiError>);
  });
});

describe("user response limits", () => {
  it("rejects an oversized roles array before validating its elements", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => json({ id: "id", orgId: "org", username: "user", displayName: "User", email: "u@example.test", roles: Array.from({ length: MAX_USER_ROLES + 1 }, () => null) })),
    );

    await expect(client().me()).rejects.toMatchObject({
      status: 502,
      message: "response exceeded configured collection limit",
    } satisfies Partial<ApiError>);
  });

  it("accepts the two roles allowed by the auth-service contract", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async () =>
        json({
          id: "00000000-0000-4000-8000-000000000001",
          orgId: "00000000-0000-4000-8000-000000000002",
          username: "user",
          displayName: "User",
          email: "u@example.test",
          roles: ["member", "org_admin"],
        }),
      ),
    );

    await expect(client().me()).resolves.toMatchObject({ roles: ["member", "org_admin"] });
  });
});
