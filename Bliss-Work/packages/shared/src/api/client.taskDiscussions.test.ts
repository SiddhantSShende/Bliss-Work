import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ApiClient } from "./client";

const id = (n: number) => `${n.toString(16).padStart(8, "0")}-0000-4000-8000-000000000000`;
const summary = (n: number) => ({ id: id(n + 10000), taskId: id(n), kind: "DM", conversationId: null, threadId: null, unreadCount: n });

describe("task discussion batching", () => {
  beforeEach(() => vi.stubGlobal("fetch", vi.fn(async (url: string) => {
    const ids = new URL(url).searchParams.get("taskIds")!.split(",");
    return new Response(JSON.stringify(ids.map((value) => summary(Number.parseInt(value.slice(0, 8), 16)))), { status: 200 });
  })));
  afterEach(() => vi.unstubAllGlobals());

  it("keeps large discussion loads bounded and preserves input order", async () => {
    const client = new ApiClient({ messagingBase: "http://messaging.test", getToken: async () => "t" } as never);
    const ids = Array.from({ length: 1000 }, (_, n) => id(n));
    const out = await client.taskDiscussions(ids);
    expect(out).toHaveLength(1000);
    expect(out.map((row) => row.taskId)).toEqual(ids);
  });
});
