/**
 * channelSeenCounts / channelMessageSeenBy: authenticated GETs of the sender-only Seen By reads. The caller's
 * identity is the bearer token; nothing here lets a client name another user or supply a count.
 */
import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiClient, ApiError } from "./client";

const CH = "11111111-1111-4111-8111-111111111111";
const M1 = "22222222-2222-4222-8222-222222222222";
const M2 = "33333333-3333-4333-8333-333333333333";
const U1 = "44444444-4444-4444-8444-444444444444";
const client = () => new ApiClient({ messagingBase: "http://msg.test", getToken: async () => "tok" } as never);
const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
const stub = (res: Response) => {
  const f = vi.fn(async () => res);
  vi.stubGlobal("fetch", f);
  return f;
};
const call = (f: ReturnType<typeof stub>) => f.mock.calls[0] as unknown as [string, RequestInit];

afterEach(() => vi.unstubAllGlobals());

describe("channelSeenCounts", () => {
  it("GETs the summary for the given message ids with the bearer token and parses the counts", async () => {
    const f = stub(json([{ messageId: M1, seenCount: 3, eligibleCount: 12 }]));
    await expect(client().channelSeenCounts(CH, [M1, M2])).resolves.toEqual([{ messageId: M1, seenCount: 3, eligibleCount: 12 }]);
    const [url, init] = call(f);
    expect(url).toBe(`http://msg.test/api/v1/channels/${CH}/receipts/summary?messageIds=${M1}%2C${M2}`);
    expect(init.method ?? "GET").toBe("GET");
    expect(new Headers(init.headers).get("authorization")).toBe("Bearer tok");
  });

  it("keeps only the newest ids when asked about more than the server accepts", async () => {
    const ids = Array.from({ length: 150 }, (_, i) => `00000000-0000-4000-8000-${String(i).padStart(12, "0")}`);
    const f = stub(json([]));
    await client().channelSeenCounts(CH, ids);
    const sent = new URL(call(f)[0]).searchParams.get("messageIds")!.split(",");
    expect(sent).toHaveLength(100);
    expect(sent[99]).toBe(ids[149]);
  });

  it("refuses a malformed answer rather than inventing a count", async () => {
    stub(json([{ messageId: M1, seenCount: -1, eligibleCount: 2 }]));
    await expect(client().channelSeenCounts(CH, [M1])).rejects.toBeDefined();
  });
});

describe("channelMessageSeenBy", () => {
  const page = { messageId: M1, status: "seen", seenCount: 1, eligibleCount: 4, members: [{ userId: U1, name: "Priya", readAt: "2026-10-12T09:00:00.000Z" }], hasMore: false };

  it("asks for one list, with paging only when given", async () => {
    const f = stub(json(page));
    await expect(client().channelMessageSeenBy(CH, M1, { status: "seen" })).resolves.toEqual(page);
    expect(call(f)[0]).toBe(`http://msg.test/api/v1/channels/${CH}/messages/${M1}/seen-by?status=seen`);

    const g = stub(json({ ...page, status: "unseen", members: [] }));
    await client().channelMessageSeenBy(CH, M1, { status: "unseen", limit: 25, offset: 50 });
    expect(call(g)[0]).toBe(`http://msg.test/api/v1/channels/${CH}/messages/${M1}/seen-by?status=unseen&limit=25&offset=50`);
  });

  it("surfaces a refusal (someone else's message, or not a member) with its status", async () => {
    stub(json({ error: { code: "forbidden", message: "forbidden" } }, 403));
    const err = await client().channelMessageSeenBy(CH, M1, { status: "seen" }).catch((e) => e);
    expect(err).toBeInstanceOf(ApiError);
    expect((err as ApiError).status).toBe(403);
  });
});
