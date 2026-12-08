/**
 * useUserLabels: a caller that names the people it needs must never trigger the whole-directory
 * download — with or without a GraphQL gateway — and an empty list must trigger nothing at all.
 */
import { describe, expect, it, vi } from "vitest";
import { renderHook, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";

const h = vi.hoisted(() => ({
  api: {} as Record<string, ReturnType<typeof vi.fn>>,
  config: {} as { graphBase?: string },
}));
vi.mock("./runtime", () => ({ useRuntime: () => ({ api: h.api, config: h.config }) }));
vi.mock("../store/session", () => ({
  useSession: (sel: (s: { status: string }) => unknown) => sel({ status: "authed" }),
}));

import { useUserLabels } from "./userLabel";

const person = (id: string, displayName: string) => ({ id, username: id, displayName, email: `${id}@x.test`, avatarUrl: null });

function setup(graphBase: string | undefined) {
  h.config = { graphBase };
  h.api = {
    directory: vi.fn(async () => [person("a", "Dir A")]),
    usersByIds: vi.fn(async (ids: string[]) => ids.map((i) => person(i, `REST ${i}`))),
    graphql: vi.fn(async (_op: string, vars: { ids: string[] }) => ({ users: vars.ids.map((i) => person(i, `GQL ${i}`)) })),
  };
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={client}>{children}</QueryClientProvider>;
  return { wrapper };
}

describe("useUserLabels transport", () => {
  it("with no gateway and explicit ids: one /auth/users?ids= lookup, never the directory", async () => {
    const { wrapper } = setup(undefined);
    const { result } = renderHook(() => useUserLabels(["b", "a", "b"]), { wrapper });
    await waitFor(() => expect(result.current.nameOf("a")).toBe("REST a"));
    expect(h.api.usersByIds).toHaveBeenCalledTimes(1);
    expect(h.api.usersByIds).toHaveBeenCalledWith(["a", "b"]); // sorted + de-duplicated: stable cache key
    expect(h.api.directory).not.toHaveBeenCalled();
    expect(h.api.graphql).not.toHaveBeenCalled();
  });

  it("with a gateway and explicit ids: the gateway, never REST-by-id or the directory", async () => {
    const { wrapper } = setup("https://gw.test");
    const { result } = renderHook(() => useUserLabels(["a"]), { wrapper });
    await waitFor(() => expect(result.current.nameOf("a")).toBe("GQL a"));
    expect(h.api.graphql).toHaveBeenCalledTimes(1);
    expect(h.api.usersByIds).not.toHaveBeenCalled();
    expect(h.api.directory).not.toHaveBeenCalled();
  });

  it.each([undefined, "https://gw.test"])("an EMPTY id list makes no request at all (gateway=%s)", async (gw) => {
    const { wrapper } = setup(gw);
    const { result } = renderHook(() => useUserLabels([]), { wrapper });
    await new Promise((r) => setTimeout(r, 30));
    expect(h.api.directory).not.toHaveBeenCalled();
    expect(h.api.usersByIds).not.toHaveBeenCalled();
    expect(h.api.graphql).not.toHaveBeenCalled();
    expect(result.current.nameOf("a", "fallback")).toBe("fallback"); // still renders something
  });

  it("a caller that cannot know its set (no argument) keeps the directory path", async () => {
    const { wrapper } = setup(undefined);
    const { result } = renderHook(() => useUserLabels(), { wrapper });
    await waitFor(() => expect(result.current.nameOf("a")).toBe("Dir A"));
    expect(h.api.directory).toHaveBeenCalledTimes(1);
    expect(h.api.usersByIds).not.toHaveBeenCalled();
  });

  it("unresolvable ids fall back to the caller's value rather than a stale name", async () => {
    const { wrapper } = setup(undefined);
    h.api.usersByIds = vi.fn(async () => []); // another tenant's or unknown id: simply absent
    const { result } = renderHook(() => useUserLabels(["ghost"]), { wrapper });
    await waitFor(() => expect(h.api.usersByIds).toHaveBeenCalled());
    expect(result.current.nameOf("ghost", "Fallback Name")).toBe("Fallback Name");
  });
});
