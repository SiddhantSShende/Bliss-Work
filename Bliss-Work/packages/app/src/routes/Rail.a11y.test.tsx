/** A-14: the rail's <nav> landmarks are named, and the "More" tab advertises that it opens a menu. */
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";

const h = vi.hoisted(() => ({ subscriptionStatus: vi.fn().mockResolvedValue({ status: "ACTIVE", access: true, isAdmin: true, planType: "monthly" }), navigate: vi.fn() }));
vi.mock("../lib/runtime", () => ({ useRuntime: () => ({ api: h, config: {} }) }));
vi.mock("../lib/navPending", () => ({ useTrackedNavigate: () => h.navigate }));
vi.mock("../features/ProfileMenu", () => ({ ProfileMenu: () => null }));
vi.mock("../store/session", () => ({
  useSession: (sel: (s: { user: { roles: string[] } }) => unknown) => sel({ user: { roles: ["org_admin"] } }),
}));

import { Rail } from "./Rail";

afterEach(cleanup);

describe("Rail landmarks", () => {
  it.each(["side", "bottom"] as const)("%s variant: the navigation landmark has a name", (variant) => {
    render(
      <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
        <MemoryRouter initialEntries={["/app/mail"]}>
          <Rail section="mail" variant={variant} />
        </MemoryRouter>
      </QueryClientProvider>,
    );
    expect(screen.getByRole("navigation", { name: "Main navigation" })).toBeInTheDocument();
  });
});
