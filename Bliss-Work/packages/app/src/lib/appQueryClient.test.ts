import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { MutationObserver, QueryObserver, focusManager } from "@tanstack/react-query";
import { ApiError } from "@taskboard/shared";
import { createAppQueryClient } from "./appQueryClient";
import { clearCacheOnIdentityChange } from "./clearCacheOnIdentityChange";
import { qk } from "./queryKeys";
import { resetRetryBudget } from "./retryPolicy";

const offline = () => new TypeError("Failed to fetch");

/** Subscribe like a mounted component would and return a handle for the test. */
function mount(client: ReturnType<typeof createAppQueryClient>, queryKey: readonly unknown[], queryFn: () => Promise<unknown>, opts: object = {}) {
  const observer = new QueryObserver(client, { queryKey, queryFn, ...opts });
  const unsubscribe = observer.subscribe(() => {});
  return { observer, unsubscribe };
}

describe("app query client", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    resetRetryBudget();
  });
  afterEach(() => vi.useRealTimers());

  it("settles an unreachable-server query in about 3 s, not 15.5 s, with exactly 4 attempts", async () => {
    const client = createAppQueryClient();
    const queryFn = vi.fn().mockRejectedValue(offline());
    const { observer } = mount(client, ["tasks", "assigned"], queryFn);

    await vi.advanceTimersByTimeAsync(3_600);
    expect(observer.getCurrentResult().status).toBe("error");
    expect(queryFn).toHaveBeenCalledTimes(4);
    await vi.advanceTimersByTimeAsync(20_000);
    expect(queryFn).toHaveBeenCalledTimes(4); // and then nothing: no timer left burning
  });

  it.each([400, 401, 403, 404])("makes a single attempt on HTTP %i", async (status) => {
    const client = createAppQueryClient();
    const queryFn = vi.fn().mockRejectedValue(new ApiError(status, "no"));
    const { observer } = mount(client, ["tasks", "sent"], queryFn);
    await vi.advanceTimersByTimeAsync(10_000);
    expect(queryFn).toHaveBeenCalledTimes(1);
    expect(observer.getCurrentResult().status).toBe("error");
  });

  it("recovers when the transient failure clears inside the budget", async () => {
    const client = createAppQueryClient();
    const queryFn = vi.fn().mockRejectedValueOnce(offline()).mockRejectedValueOnce(new ApiError(503, "busy")).mockResolvedValue("ok");
    const { observer } = mount(client, ["tasks", "inbox"], queryFn);
    await vi.advanceTimersByTimeAsync(3_000);
    expect(observer.getCurrentResult().data).toBe("ok");
    expect(queryFn).toHaveBeenCalledTimes(3);
  });

  it("keeps the patient budget for background keys (unread badges)", async () => {
    const client = createAppQueryClient();
    const queryFn = vi.fn().mockRejectedValue(offline());
    mount(client, qk.unreadCounts, queryFn);
    await vi.advanceTimersByTimeAsync(16_000);
    expect(queryFn).toHaveBeenCalledTimes(5);
  });

  it("stops retrying when the user navigates away (last observer unmounts)", async () => {
    const client = createAppQueryClient();
    const queryFn = vi.fn().mockRejectedValue(offline());
    const { unsubscribe } = mount(client, ["tasks", "assigned"], queryFn);
    await vi.advanceTimersByTimeAsync(100); // first attempt failed, a retry is sleeping
    expect(queryFn).toHaveBeenCalledTimes(1);

    unsubscribe();
    await vi.advanceTimersByTimeAsync(20_000);
    expect(queryFn).toHaveBeenCalledTimes(1);
  });

  it.each([
    ["a dropped connection", () => new TypeError("Failed to fetch")],
    ["a 503", () => new ApiError(503, "busy")],
    ["a 429 with Retry-After", () => new ApiError(429, "slow", { retryAfterMs: 1_000 })],
    ["a client timeout", () => new ApiError(408, "timed out")],
  ])("never re-sends a write after %s", async (_name, makeError) => {
    const client = createAppQueryClient();
    const send = vi.fn().mockRejectedValue(makeError());
    const mutation = new MutationObserver(client, { mutationFn: send });
    await mutation.mutate(undefined).catch(() => {});
    await vi.advanceTimersByTimeAsync(60_000);
    expect(send).toHaveBeenCalledTimes(1);
  });

  it("dedupes: two components on one key make one request", async () => {
    const client = createAppQueryClient();
    const queryFn = vi.fn().mockResolvedValue("x");
    mount(client, ["directory"], queryFn);
    mount(client, ["directory"], queryFn);
    await vi.advanceTimersByTimeAsync(10);
    expect(queryFn).toHaveBeenCalledTimes(1);
  });

  it("refetches an ERRORED query when the window regains focus, and leaves healthy ones alone", async () => {
    const client = createAppQueryClient();
    client.mount(); // QueryClientProvider does this: it is what wires the focus listener
    const broken = vi.fn().mockRejectedValueOnce(new ApiError(404, "gone")).mockResolvedValue("fixed");
    const healthy = vi.fn().mockResolvedValue("fine");
    const a = mount(client, ["broken"], broken);
    mount(client, ["healthy"], healthy, { staleTime: 0 }); // stale on purpose: only the error gate may skip it
    await vi.advanceTimersByTimeAsync(50);
    expect(a.observer.getCurrentResult().status).toBe("error");

    focusManager.setFocused(false);
    focusManager.setFocused(true);
    await vi.advanceTimersByTimeAsync(50);

    expect(broken).toHaveBeenCalledTimes(2);
    expect(a.observer.getCurrentResult().data).toBe("fixed");
    expect(healthy).toHaveBeenCalledTimes(1);
  });

  it("an org switch cannot be overwritten by a response that was already in flight", async () => {
    const client = createAppQueryClient();
    let who: string | null = "userA:orgA";
    const listeners = new Set<(s: { user: { id: string; orgId: string } | null }) => void>();
    const store = {
      getState: () => ({ user: who ? { id: who.split(":")[0]!, orgId: who.split(":")[1]! } : null }),
      subscribe: (l: (s: { user: { id: string; orgId: string } | null }) => void) => (listeners.add(l), () => listeners.delete(l)),
    };
    clearCacheOnIdentityChange(client, store as never);

    let resolveOld!: (v: string) => void;
    mount(client, ["tasks", "assigned"], () => new Promise<string>((r) => (resolveOld = r)));
    await vi.advanceTimersByTimeAsync(10);

    who = "userA:orgB"; // switch org while orgA's request is outstanding
    listeners.forEach((l) => l(store.getState()));
    resolveOld("ORG-A SECRET");
    await vi.advanceTimersByTimeAsync(10);

    expect(client.getQueryData(["tasks", "assigned"])).not.toBe("ORG-A SECRET");
  });
});
