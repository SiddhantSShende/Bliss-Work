import { Suspense, type ReactElement } from "react";
import { act, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const { reloadForStaleChunk } = vi.hoisted(() => ({ reloadForStaleChunk: vi.fn(() => true) }));
vi.mock("./chunkReloadRecovery", async () => {
  const actual = await vi.importActual<typeof import("./chunkReloadRecovery")>("./chunkReloadRecovery");
  return { ...actual, reloadForStaleChunk };
});

import { ChunkLoadError, ROUTE_CHUNK_TIMEOUT_MS, lazyRoute, prefetchRoutes, resetFailedChunks } from "./lazyRoute";
import { ErrorBoundary } from "../features/ErrorBoundary";

const Page = () => <div>the page</div>;

/** Mounts `ui` in a boundary that records what it caught. */
function mount(ui: ReactElement) {
  const caught: Error[] = [];
  const view = render(
    <ErrorBoundary onError={(e) => caught.push(e)} fallback={({ error }) => <div>caught:{error.name}</div>}>
      <Suspense fallback={<div>pending</div>}>{ui}</Suspense>
    </ErrorBoundary>,
  );
  return { caught, view };
}

describe("lazyRoute", () => {
  beforeEach(() => {
    reloadForStaleChunk.mockClear();
    vi.spyOn(console, "error").mockImplementation(() => {});
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("renders the named export once the chunk resolves", async () => {
    const Route = lazyRoute(() => Promise.resolve({ Page }), "Page");
    mount(<Route />);
    expect(await screen.findByText("the page")).toBeInTheDocument();
    expect(reloadForStaleChunk).not.toHaveBeenCalled();
  });

  it("reports a stalled chunk as a timeout WITHOUT reloading the app", async () => {
    vi.useFakeTimers();
    const Route = lazyRoute(() => new Promise<{ Stalled: typeof Page }>(() => {}), "Stalled");
    const { caught } = mount(<Route />);
    expect(screen.getByText("pending")).toBeInTheDocument();

    await act(() => vi.advanceTimersByTimeAsync(ROUTE_CHUNK_TIMEOUT_MS + 1));

    expect(caught).toHaveLength(1);
    expect(caught[0]).toBeInstanceOf(ChunkLoadError);
    expect((caught[0] as ChunkLoadError).kind).toBe("timeout");
    expect(caught[0]!.message).toMatch(/Timed out loading Stalled/);
    expect(reloadForStaleChunk).not.toHaveBeenCalled();
  });

  it("takes the stale-deploy reload for a chunk that FAILED, and still throws", async () => {
    const Route = lazyRoute(() => Promise.reject(new Error("404")), "Gone");
    const { caught } = mount(<Route />);
    expect(await screen.findByText("caught:ChunkLoadError")).toBeInTheDocument();
    expect((caught[0] as ChunkLoadError).kind).toBe("failed");
    expect(reloadForStaleChunk).toHaveBeenCalledTimes(1);
  });

  it("keeps the failure until reset, then tries again instead of replaying the cached rejection", async () => {
    vi.useFakeTimers();
    let arrived = false;
    const load = vi.fn(() => (arrived ? Promise.resolve({ Late: Page }) : new Promise<{ Late: typeof Page }>(() => {})));
    const Route = lazyRoute(load, "Late");

    const first = mount(<Route />);
    await act(() => vi.advanceTimersByTimeAsync(ROUTE_CHUNK_TIMEOUT_MS + 1));
    expect(screen.getByText("caught:ChunkLoadError")).toBeInTheDocument();
    first.view.unmount();

    // Until something says the user has moved on, a remount shows the same failure
    // (and does not start another 15 s attempt).
    const again = mount(<Route />);
    expect(screen.getByText("caught:ChunkLoadError")).toBeInTheDocument();
    expect(load).toHaveBeenCalledTimes(1);
    again.view.unmount();

    arrived = true; // the stalled import has since completed
    resetFailedChunks();
    mount(<Route />);
    await act(() => vi.advanceTimersByTimeAsync(0));
    expect(screen.getByText("the page")).toBeInTheDocument();
    expect(load).toHaveBeenCalledTimes(2);
  });
});

describe("prefetchRoutes", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    reloadForStaleChunk.mockClear();
  });
  afterEach(() => vi.useRealTimers());

  it("warms registered chunks one at a time, after the start delay", async () => {
    const order: string[] = [];
    lazyRoute(async () => (order.push("A"), { PrefA: Page }), "PrefA");
    lazyRoute(async () => (order.push("B"), { PrefB: Page }), "PrefB");

    prefetchRoutes(["PrefA", "PrefB", "NotRegistered"]);
    expect(order).toEqual([]);
    await vi.advanceTimersByTimeAsync(10_000);
    expect(order).toEqual(["A", "B"]);
  });

  it("swallows a failed warm-up without reloading, and keeps going", async () => {
    const order: string[] = [];
    lazyRoute(() => Promise.reject(new Error("offline")), "PrefBad");
    lazyRoute(async () => (order.push("ok"), { PrefGood: Page }), "PrefGood");

    prefetchRoutes(["PrefBad", "PrefGood"]);
    await vi.advanceTimersByTimeAsync(10_000);
    expect(order).toEqual(["ok"]);
    expect(reloadForStaleChunk).not.toHaveBeenCalled();
  });

  it("gives up on a warm-up that never lands, so the rest of the queue still runs", async () => {
    const order: string[] = [];
    lazyRoute(() => new Promise<{ PrefHung: typeof Page }>(() => {}), "PrefHung");
    lazyRoute(async () => (order.push("after"), { PrefNext: Page }), "PrefNext");

    prefetchRoutes(["PrefHung", "PrefNext"]);
    await vi.advanceTimersByTimeAsync(20_000);
    expect(order).toEqual(["after"]);
    expect(reloadForStaleChunk).not.toHaveBeenCalled();
  });

  it("does nothing once cancelled", async () => {
    const load = vi.fn(async () => ({ PrefCancel: Page }));
    lazyRoute(load, "PrefCancel");
    const cancel = prefetchRoutes(["PrefCancel"]);
    cancel();
    await vi.advanceTimersByTimeAsync(10_000);
    expect(load).not.toHaveBeenCalled();
  });
});
