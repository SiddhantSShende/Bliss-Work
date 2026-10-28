/**
 * starredMessages: an authenticated GET of the caller's own Star History. Nothing identifies the user
 * except the bearer token; the cursor is passed back exactly as the server issued it.
 */
import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiClient, ApiError } from "./client";

const client = () => new ApiClient({ messagingBase: "http://msg.test", getToken: async () => "tok" } as never);
const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
const stub = (res: Response) => {
  const f = vi.fn(async () => res);
  vi.stubGlobal("fetch", f);
  return f;
};
const call = (f: ReturnType<typeof stub>) => f.mock.calls[0] as unknown as [string, RequestInit];
const U = (n: number) => `00000000-0000-4000-8000-${String(n).padStart(12, "0")}`;

afterEach(() => vi.unstubAllGlobals());

const channelItem = { messageId: U(1), kind: "channel", starredAt: "2026-10-12T09:00:00.000Z", channelId: U(9), scopeName: "design", seq: 4, senderId: U(2), senderUsername: "bob", senderDisplayName: "Bob Rao", body: "hello", createdAt: "2026-10-10T08:00:00.000Z" };
const dmItem = { messageId: U(3), kind: "dm", starredAt: "2026-10-12T08:00:00.000Z", conversationId: U(8), peerId: U(2), scopeName: "Bob Rao", seq: 2, senderId: U(2), senderUsername: "bob", senderDisplayName: "Bob Rao", body: "🖼️ photo.jpg · 2.0 MB", createdAt: "2026-10-09T08:00:00.000Z" };

describe("starredMessages", () => {
  it("GETs /api/v1/stars with the bearer token and parses both kinds of entry", async () => {
    const f = stub(json({ items: [channelItem, dmItem], nextCursor: "abc" }));
    const page = await client().starredMessages();
    expect(page.nextCursor).toBe("abc");
    expect(page.items.map((i) => i.kind)).toEqual(["channel", "dm"]);
    expect(page.items[1]).toMatchObject({ conversationId: U(8), peerId: U(2), scopeName: "Bob Rao" });
    const [url, init] = call(f);
    expect(url).toBe("http://msg.test/api/v1/stars");
    expect(new Headers(init.headers).get("authorization")).toBe("Bearer tok");
  });

  it("passes the limit and the cursor through untouched", async () => {
    const f = stub(json({ items: [] }));
    await client().starredMessages({ limit: 25, cursor: "a+b/c=" });
    expect(call(f)[0]).toBe("http://msg.test/api/v1/stars?limit=25&cursor=a%2Bb%2Fc%3D");
  });

  it("an empty history is an empty list with no cursor", async () => {
    stub(json({ items: [] }));
    await expect(client().starredMessages()).resolves.toEqual({ items: [] });
  });

  it("refuses an entry the server could not have produced (a kind it does not know)", async () => {
    stub(json({ items: [{ ...channelItem, kind: "other" }] }));
    await expect(client().starredMessages()).rejects.toBeDefined();
  });

  it("surfaces a bad cursor as a 400", async () => {
    stub(json({ error: { code: "bad_request", message: "invalid cursor" } }, 400));
    const err = await client().starredMessages({ cursor: "x" }).catch((e) => e);
    expect(err).toBeInstanceOf(ApiError);
    expect((err as ApiError).status).toBe(400);
  });
});
