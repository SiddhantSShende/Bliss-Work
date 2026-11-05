import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { QueryObserver } from "@tanstack/react-query";
import { ApiError } from "@taskboard/shared";
import { createAppQueryClient } from "./appQueryClient";
import { beginNav, endNav, setActiveModule, summarize } from "./navPerf";
import { installQueryPerf } from "./queryPerf";
import { qk } from "./queryKeys";
import { resetRetryBudget } from "./retryPolicy";

const names = () => summarize().map((s) => s.name);
const row = (name: string) => summarize().find((s) => s.name === name);

describe("queryPerf", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.spyOn(console, "warn").mockImplementation(() => {});
    resetRetryBudget();
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  function mount(client: ReturnType<typeof createAppQueryClient>, key: readonly unknown[], fn: () => Promise<unknown>) {
    return new QueryObserver(client, { queryKey: key, queryFn: fn }).subscribe(() => {});
  }

  it("records navigation phases and a per-query sample with its retry count", async () => {
    const client = createAppQueryClient();
    installQueryPerf(client);

    beginNav("perfa");
    setActiveModule("perfa");
    endNav("perfa"); // page committed
    const fn = vi.fn().mockRejectedValueOnce(new TypeError("Failed to fetch")).mockResolvedValue("ok");
    mount(client, ["perfa", "list"], fn);
    await vi.advanceTimersByTimeAsync(2_000);

    expect(names()).toEqual(expect.arrayContaining(["nav:perfa", "nav:perfa:firstRequest", "nav:perfa:firstData", "nav:perfa:settled", "query:perfa:perfa"]));
    expect(row("query:perfa:perfa")).toMatchObject({ count: 1, failed: 0, retries: 1 });
  });

  it("does not let background polls hold a navigation 'unsettled'", async () => {
    const client = createAppQueryClient();
    installQueryPerf(client);
    beginNav("perfb");
    setActiveModule("perfb");
    endNav("perfb");
    mount(client, qk.unreadCounts, () => new Promise(() => {})); // never settles, but nobody waits on it
    mount(client, ["perfb", "x"], () => Promise.resolve("ok"));
    await vi.advanceTimersByTimeAsync(50);
    expect(names()).toContain("nav:perfb:settled");
  });

  it("records a failed query as failed", async () => {
    const client = createAppQueryClient();
    installQueryPerf(client);
    beginNav("perfc");
    setActiveModule("perfc");
    endNav("perfc");
    mount(client, ["perfc", "x"], () => Promise.reject(new ApiError(404, "gone")));
    await vi.advanceTimersByTimeAsync(50);
    expect(row("query:perfc:perfc")).toMatchObject({ failed: 1 });
  });

  it("never records key parameters, ids, URLs or payloads", async () => {
    const client = createAppQueryClient();
    installQueryPerf(client);
    setActiveModule("perfd");
    mount(client, ["messages", "11111111-2222-3333-4444-555555555555", "q=secret search"], () =>
      Promise.resolve({ token: "TOKEN-123", email: "a@b.co" }),
    );
    mount(client, [{ not: "a string head" }], () => Promise.resolve(1));
    await vi.advanceTimersByTimeAsync(50);
    const dump = JSON.stringify([summarize(), (window as unknown as { __bwNavPerf: { entries: () => unknown[] } }).__bwNavPerf.entries()]);
    for (const secret of ["11111111", "secret", "TOKEN", "a@b.co", "not"]) expect(dump).not.toContain(secret);
    expect(names()).toContain("query:perfd:messages");
    expect(names()).toContain("query:perfd:other");
  });
});
