import { act, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../lib/chunkReloadRecovery", async () => {
  const actual = await vi.importActual<typeof import("../lib/chunkReloadRecovery")>("../lib/chunkReloadRecovery");
  return { ...actual, reloadForStaleChunk: vi.fn(() => true) };
});

import { ROUTE_CHUNK_TIMEOUT_MS, lazyRoute } from "../lib/lazyRoute";
import { ErrorBoundary } from "./ErrorBoundary";
import { RouteOutlet } from "./RouteOutlet";
import { useTrackedNavigate } from "../lib/navPending";

const Home = () => <div>home page</div>;
const Mail = () => <div>mail page</div>;
const Boom = () => {
  throw new Error("render bug");
};

function Shell() {
  const nav = useTrackedNavigate();
  return (
    <div>
      <nav>
        <button onClick={() => nav("/app/home")}>go home</button>
        <button onClick={() => nav("/app/mail")}>go mail</button>
        <button onClick={() => nav("/app/boom")}>go boom</button>
      </nav>
      <main>
        <RouteOutlet />
      </main>
    </div>
  );
}

function app(mailLoad: () => Promise<{ Mail: typeof Mail }>) {
  const LazyMail = lazyRoute(mailLoad, "Mail");
  return (
    <MemoryRouter initialEntries={["/app/home"]}>
      <ErrorBoundary fallback={({ error }) => <div>outer caught: {error.message}</div>}>
        <Routes>
          <Route path="/app" element={<Shell />}>
            <Route path="home" element={<Home />} />
            <Route path="mail" element={<LazyMail />} />
            <Route path="boom" element={<Boom />} />
          </Route>
        </Routes>
      </ErrorBoundary>
    </MemoryRouter>
  );
}

describe("RouteOutlet", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.spyOn(console, "error").mockImplementation(() => {});
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("shows no feedback for a fast switch, then a progress bar if the chunk is slow", async () => {
    render(app(() => new Promise(() => {})));
    fireEvent.click(screen.getByText("go mail"));
    await act(() => vi.advanceTimersByTimeAsync(200));
    expect(screen.queryByRole("progressbar")).not.toBeInTheDocument();
    // The previous page stays up meanwhile — that is what makes a fast switch instant.
    expect(screen.getByText("home page")).toBeInTheDocument();

    await act(() => vi.advanceTimersByTimeAsync(300));
    expect(screen.getByRole("progressbar")).toBeInTheDocument();

    // The rail still works while the chunk is stuck, and the bar goes with the stale switch.
    fireEvent.click(screen.getByText("go home"));
    await act(() => vi.advanceTimersByTimeAsync(0));
    expect(screen.getByText("home page")).toBeVisible();
    expect(screen.queryByRole("progressbar")).not.toBeInTheDocument();
  });

  it("turns a stalled chunk into an in-pane error with Retry — shell intact, no reload", async () => {
    let arrived = false;
    const load = vi.fn(() => (arrived ? Promise.resolve({ Mail }) : new Promise<{ Mail: typeof Mail }>(() => {})));
    render(app(load));

    fireEvent.click(screen.getByText("go mail"));
    // ONE timeout, not two: the error is thrown in the same commit that changes the
    // route, and must not be cleared by that key change and re-armed for another 15 s.
    await act(() => vi.advanceTimersByTimeAsync(ROUTE_CHUNK_TIMEOUT_MS + 1));

    expect(screen.getByText(/Timed out loading/)).toBeInTheDocument();
    expect(screen.getByText("go home")).toBeInTheDocument(); // rail survived
    expect(screen.queryByText(/outer caught/)).not.toBeInTheDocument();

    arrived = true; // the import has since landed
    fireEvent.click(screen.getByText("Retry"));
    await act(() => vi.advanceTimersByTimeAsync(0));
    expect(screen.getByText("mail page")).toBeInTheDocument();
    expect(load).toHaveBeenCalledTimes(2);
  });

  it("tries a failed module again after the user leaves and comes back", async () => {
    let arrived = false;
    const load = vi.fn(() => (arrived ? Promise.resolve({ Mail }) : new Promise<{ Mail: typeof Mail }>(() => {})));
    render(app(load));

    fireEvent.click(screen.getByText("go mail"));
    await act(() => vi.advanceTimersByTimeAsync(ROUTE_CHUNK_TIMEOUT_MS + 1));
    expect(screen.getByText(/Timed out loading/)).toBeInTheDocument();

    fireEvent.click(screen.getByText("go home"));
    await act(() => vi.advanceTimersByTimeAsync(0));
    expect(screen.getByText("home page")).toBeInTheDocument();

    arrived = true;
    fireEvent.click(screen.getByText("go mail"));
    await act(() => vi.advanceTimersByTimeAsync(0));
    expect(screen.getByText("mail page")).toBeInTheDocument();
    expect(load).toHaveBeenCalledTimes(2);
  });

  it("leaves non-chunk errors to the boundary above, as before", async () => {
    render(app(() => Promise.resolve({ Mail })));
    fireEvent.click(screen.getByText("go boom"));
    await act(() => vi.advanceTimersByTimeAsync(0));
    expect(screen.getByText("outer caught: render bug")).toBeInTheDocument();
  });
});
