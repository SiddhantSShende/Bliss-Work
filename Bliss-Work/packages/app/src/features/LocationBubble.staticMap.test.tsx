import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, render, screen } from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { createAppQueryClient } from "../lib/appQueryClient";

const h = vi.hoisted(() => ({ staticMap: vi.fn() }));
vi.mock("../lib/runtime", () => ({ useRuntime: () => ({ api: { staticMap: h.staticMap }, config: {} }) }));

import { LocationBubble } from "./LocationBubble";

const env = { lat: 48.85661, lng: 2.35222, label: "Paris" } as never;

function mount(client = createAppQueryClient()) {
  const view = render(
    <QueryClientProvider client={client}>
      <LocationBubble env={env} mine={false} />
    </QueryClientProvider>,
  );
  return { client, view };
}

describe("LocationBubble — the thumbnail is decoration, never a gate", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    URL.createObjectURL = vi.fn(() => "blob:map");
    URL.revokeObjectURL = vi.fn();
    h.staticMap.mockReset();
  });
  afterEach(() => vi.useRealTimers());

  it("shows the coordinates card at once while the map is still downloading", () => {
    h.staticMap.mockReturnValue(new Promise(() => {}));
    mount();
    expect(screen.getByText("Paris")).toBeInTheDocument();
    expect(screen.queryByRole("img")).not.toBeInTheDocument();
  });

  it("keeps the card when the map request times out, and never raises a connection notice", async () => {
    h.staticMap.mockRejectedValue(new DOMException("timed out", "TimeoutError"));
    mount();
    await act(() => vi.advanceTimersByTimeAsync(50));
    expect(screen.getByText("Paris")).toBeInTheDocument();
    expect(screen.queryByRole("img")).not.toBeInTheDocument();
    expect(screen.queryByRole("status")).not.toBeInTheDocument();
  });

  it("swaps the map in when it arrives", async () => {
    h.staticMap.mockResolvedValue(new Blob(["x"], { type: "image/png" }));
    mount();
    await act(() => vi.advanceTimersByTimeAsync(50));
    expect(screen.getByRole("img")).toHaveAttribute("src", "blob:map");
  });

  it("recovers on the next mount after a timeout (the failure was not cached as 'no map')", async () => {
    h.staticMap.mockRejectedValueOnce(new DOMException("timed out", "TimeoutError")).mockResolvedValue(new Blob(["x"], { type: "image/png" }));
    const first = mount();
    await act(() => vi.advanceTimersByTimeAsync(50));
    expect(screen.queryByRole("img")).not.toBeInTheDocument();
    first.view.unmount();

    mount(first.client); // same cache: the bubble scrolls back into the list
    await act(() => vi.advanceTimersByTimeAsync(50));
    expect(screen.getByRole("img")).toBeInTheDocument();
    expect(h.staticMap).toHaveBeenCalledTimes(2);
  });

  it("passes the query's abort signal down, so scrolling away cancels the download", async () => {
    h.staticMap.mockReturnValue(new Promise(() => {}));
    mount();
    await act(() => vi.advanceTimersByTimeAsync(10));
    const opts = h.staticMap.mock.calls[0]![3] as { signal: AbortSignal };
    expect(opts.signal).toBeInstanceOf(AbortSignal);
  });
});
