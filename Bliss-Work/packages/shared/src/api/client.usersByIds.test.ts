/** usersByIds: resolve specific people with GET /auth/users?ids= instead of downloading the directory. */
import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiClient } from "./client";

const client = () =>
  new ApiClient({ authBase: "http://auth.test", messagingBase: "http://msg.test", getToken: async () => "tok" } as never);

const id = (n: number) => `00000000-0000-4000-8000-${String(n).padStart(12, "0")}`;
const user = (n: number) => ({
  id: id(n), orgId: "00000000-0000-4000-8000-0000000000ff", orgName: "Acme", username: `u${n}`,
  displayName: `User ${n}`, email: `u${n}@acme.test`, roles: ["member"], avatarUrl: null,
  mfaEnrolled: false, orgRequireMfaForAdmins: false, orgMfaGracePeriodEndsAt: null, themePrefs: null,
});
const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });

afterEach(() => vi.unstubAllGlobals());

describe("usersByIds", () => {
  it("asks for exactly the given ids, de-duplicated and url-encoded, and parses the rows", async () => {
    const fetchStub = vi.fn(async (_url: string) => json([user(1), user(2)]));
    vi.stubGlobal("fetch", fetchStub);

    const rows = await client().usersByIds([id(1), id(2), id(1), ""]);

    expect(fetchStub).toHaveBeenCalledTimes(1);
    expect(fetchStub.mock.calls[0]![0]).toBe(`http://auth.test/auth/users?ids=${id(1)},${id(2)}`);
    expect(rows.map((r) => r.displayName).sort()).toEqual(["User 1", "User 2"]);
  });

  it("makes no request at all for an empty list", async () => {
    const fetchStub = vi.fn(async () => json([]));
    vi.stubGlobal("fetch", fetchStub);
    expect(await client().usersByIds([])).toEqual([]);
    expect(await client().usersByIds(["", ""])).toEqual([]);
    expect(fetchStub).not.toHaveBeenCalled();
  });

  it("splits more than 200 ids into server-sized requests and merges the answers", async () => {
    const seen: string[][] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string) => {
        const ids = new URL(url).searchParams.get("ids")!.split(",");
        seen.push(ids);
        return json(ids.map((i) => user(Number(i.slice(-12)))));
      }),
    );

    const rows = await client().usersByIds(Array.from({ length: 450 }, (_, i) => id(i + 1)));

    expect(seen.map((s) => s.length).sort((a, b) => b - a)).toEqual([200, 200, 50]);
    expect(new Set(rows.map((r) => r.id)).size).toBe(450);
  });

  it.each([
    [199, [199]],
    [200, [200]],
    [201, [200, 1]],
    [400, [200, 200]],
    [401, [200, 200, 1]],
  ])("%i ids -> request sizes %j (the server's 200-id cap is never exceeded)", async (n, sizes) => {
    const seen: number[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string) => {
        const ids = new URL(url).searchParams.get("ids")!.split(",");
        seen.push(ids.length);
        return json(ids.map((i) => user(Number(i.slice(-12)))));
      }),
    );
    const rows = await client().usersByIds(Array.from({ length: n }, (_, i) => id(i + 1)));
    expect(seen.sort((a, b) => b - a)).toEqual(sizes);
    expect(rows).toHaveLength(n);
  });

  it("never has more than 4 requests in flight, however long the list (auth-svc rate-limits per client)", async () => {
    let inFlight = 0;
    let peak = 0;
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string) => {
        inFlight++;
        peak = Math.max(peak, inFlight);
        await new Promise((r) => setTimeout(r, 5));
        inFlight--;
        const ids = new URL(url).searchParams.get("ids")!.split(",");
        return json(ids.map((i) => user(Number(i.slice(-12)))));
      }),
    );
    const rows = await client().usersByIds(Array.from({ length: 2000 }, (_, i) => id(i + 1))); // 10 chunks
    expect(rows).toHaveLength(2000);
    expect(peak).toBeGreaterThan(1); // it still parallelises
    expect(peak).toBeLessThanOrEqual(4);
  });

  it("treats ids the server omits (another tenant, or unknown) as simply absent", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => json([user(1)])));
    const rows = await client().usersByIds([id(1), id(999)]);
    expect(rows.map((r) => r.id)).toEqual([id(1)]);
  });
});
