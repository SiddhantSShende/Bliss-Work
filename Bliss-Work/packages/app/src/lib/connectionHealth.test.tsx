import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { QueryClientProvider, QueryObserver } from "@tanstack/react-query";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { ApiError } from "@taskboard/shared";
import { createAppQueryClient } from "./appQueryClient";
import { connectionState, installConnectionHealth, resetConnectionHealth } from "./connectionHealth";
import { resetRetryBudget } from "./retryPolicy";
import { ConnectionNotice } from "../features/ConnectionNotice";

const UNREACHABLE = "Can't reach the server";
const SLOW = "The server is slow to respond.";

/** What ApiClient throws when ITS OWN 30 s abort fires. */
const clientTimeout = () => new ApiError(408, "request timed out after 30000ms", { clientTimeout: true });
/** A 408 that the SERVER sent: an answer, not silence. */
const serverSent408 = () => new ApiError(408, "Request Timeout");
const reset = () => new TypeError("Failed to fetch"); // net::ERR_CONNECTION_RESET surfaces as this
const dns = () => new TypeError("Failed to fetch"); // net::ERR_NAME_NOT_RESOLVED surfaces as this

function setup() {
  const client = createAppQueryClient();
  installConnectionHealth(client);
  render(
    <QueryClientProvider client={client}>
      <ConnectionNotice />
    </QueryClientProvider>,
  );
  const watch = (key: string[], fn: () => Promise<unknown>) => new QueryObserver(client, { queryKey: key, queryFn: fn }).subscribe(() => {});
  return { client, watch };
}
const settle = (ms = 6_000) => act(() => vi.advanceTimersByTimeAsync(ms));

describe("connection notice", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    resetRetryBudget();
    resetConnectionHealth();
  });
  afterEach(() => vi.useRealTimers());

  describe("failures that are not about the connection stay quiet", () => {
    it("404 / 403 and the like", async () => {
      const { watch } = setup();
      watch(["a"], vi.fn().mockRejectedValue(new ApiError(404, "nope")));
      watch(["b"], vi.fn().mockRejectedValue(new ApiError(403, "no")));
      await settle();
      expect(screen.queryByRole("status")).not.toBeInTheDocument();
      expect(connectionState()).toBe("ok");
    });

    it("a blip that the retry covers", async () => {
      const { watch } = setup();
      watch(["a"], vi.fn().mockRejectedValueOnce(reset()).mockResolvedValue("ok"));
      await settle();
      expect(screen.queryByRole("status")).not.toBeInTheDocument();
    });

    it("a 408 the SERVER sent — however many — is an answer, not a silent connection", async () => {
      const { watch } = setup();
      for (const k of ["a", "b", "c"]) watch([k], vi.fn().mockRejectedValue(serverSent408()));
      await settle();
      expect(connectionState()).toBe("ok");
      expect(screen.queryByRole("status")).not.toBeInTheDocument();
    });
  });

  describe("a request that timed out client-side", () => {
    it("alone does NOT claim the server is unreachable (or anything else): one slow endpoint proves nothing", async () => {
      const { watch } = setup();
      watch(["slowReport"], vi.fn().mockRejectedValue(clientTimeout()));
      watch(["fine"], vi.fn().mockResolvedValue("ok"));
      await settle();
      expect(connectionState()).toBe("ok");
      expect(screen.queryByRole("status")).not.toBeInTheDocument();
    });

    it("two or more together say the server is SLOW — never 'can't reach'", async () => {
      const { watch } = setup();
      watch(["a"], vi.fn().mockRejectedValue(clientTimeout()));
      watch(["b"], vi.fn().mockRejectedValue(clientTimeout()));
      await settle(100);
      expect(connectionState()).toBe("slow");
      expect(screen.getByRole("status")).toHaveTextContent(SLOW);
      expect(screen.queryByText(UNREACHABLE)).not.toBeInTheDocument();
    });

    it("is not retried interactively (the user has already waited 30 s)", async () => {
      const { watch } = setup();
      const fn = vi.fn().mockRejectedValue(clientTimeout());
      watch(["a"], fn);
      await settle(20_000);
      expect(fn).toHaveBeenCalledTimes(1);
    });
  });

  describe("no response at all", () => {
    it.each([
      ["connection reset", reset],
      ["DNS failure", dns],
    ])("%s: says the server can't be reached, once it persists (not for a blip)", async (_name, makeError) => {
      const { watch } = setup();
      watch(["tasks", "assigned"], vi.fn().mockRejectedValue(makeError()));
      await settle(600);
      expect(screen.queryByRole("status")).not.toBeInTheDocument(); // < 1.2 s
      await settle(5_000);
      expect(screen.getByRole("status")).toHaveTextContent(UNREACHABLE);
      expect(connectionState()).toBe("unreachable");
    });

    it("outranks 'slow' when both are happening", async () => {
      const { watch } = setup();
      watch(["a"], vi.fn().mockRejectedValue(clientTimeout()));
      watch(["b"], vi.fn().mockRejectedValue(clientTimeout()));
      watch(["c"], vi.fn().mockRejectedValue(reset()));
      await settle();
      expect(connectionState()).toBe("unreachable");
      expect(screen.getByRole("status")).toHaveTextContent(UNREACHABLE);
    });
  });

  describe("recovery", () => {
    it("Retry now re-attempts connection failures at once and the notice clears", async () => {
      const { watch } = setup();
      let up = false;
      const fn = vi.fn(() => (up ? Promise.resolve("ok") : Promise.reject(reset())));
      watch(["tasks", "assigned"], fn);
      await settle();
      expect(screen.getByRole("status")).toHaveTextContent(UNREACHABLE);

      const attempts = fn.mock.calls.length;
      up = true;
      await act(async () => {
        fireEvent.click(screen.getByText("Retry now"));
        await vi.advanceTimersByTimeAsync(10);
      });
      expect(fn.mock.calls.length).toBe(attempts + 1);
      await settle(10);
      expect(screen.queryByRole("status")).not.toBeInTheDocument();
    });

    it("Retry now also re-attempts timed-out queries, and the 'slow' notice clears", async () => {
      const { watch } = setup();
      let healthy = false;
      const mk = () => vi.fn(() => (healthy ? Promise.resolve("ok") : Promise.reject(clientTimeout())));
      const a = mk(), b = mk();
      watch(["a"], a);
      watch(["b"], b);
      await settle(100);
      expect(screen.getByRole("status")).toHaveTextContent(SLOW);

      healthy = true;
      await act(async () => {
        fireEvent.click(screen.getByText("Retry now"));
        await vi.advanceTimersByTimeAsync(10);
      });
      expect(a).toHaveBeenCalledTimes(2);
      expect(b).toHaveBeenCalledTimes(2);
      expect(screen.queryByRole("status")).not.toBeInTheDocument();
    });

    it("a query that later succeeds leaves the set on its own", async () => {
      const { watch, client } = setup();
      let up = false;
      watch(["a"], () => (up ? Promise.resolve("ok") : Promise.reject(reset())));
      await settle();
      expect(connectionState()).toBe("unreachable");
      up = true;
      await act(() => client.refetchQueries({ queryKey: ["a"] }));
      expect(connectionState()).toBe("ok");
    });
  });
});
