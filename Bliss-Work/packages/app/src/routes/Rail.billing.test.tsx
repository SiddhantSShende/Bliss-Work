import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import type { SubscriptionStatusDTO } from "@taskboard/shared";

const h = vi.hoisted(() => ({ subscriptionStatus: vi.fn(), navigate: vi.fn() }));
vi.mock("../lib/runtime", () => ({ useRuntime: () => ({ api: h, config: {} }) }));
vi.mock("../lib/navPending", () => ({ useTrackedNavigate: () => h.navigate }));
vi.mock("../features/ProfileMenu", () => ({ ProfileMenu: () => null }));
const sessionMock = vi.hoisted(() => ({ roles: ["org_admin"] }));
vi.mock("../store/session", () => ({
  useSession: (sel: (s: { user: { roles: string[] } }) => unknown) => sel({ user: sessionMock }),
}));

import { Rail } from "./Rail";

const st = (o: Partial<SubscriptionStatusDTO>): SubscriptionStatusDTO => ({
  status: "ACTIVE", access: true, isAdmin: true, planType: "monthly", ...o,
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  sessionMock.roles = ["org_admin"];
});

function renderRail(variant: "side" | "drawer" | "bottom" = "side", path = "/app/mail") {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={[path]}>
        <Rail section="mail" variant={variant} />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

describe("the billing indicator in the left rail", () => {
  it("sits directly below Settings, is a labelled button, and opens the subscription page", async () => {
    h.subscriptionStatus.mockResolvedValue(st({}));
    renderRail();
    const btn = await screen.findByRole("button", { name: /Subscription: Active/ });
    const names = screen.getAllByRole("button").map((b) => b.getAttribute("aria-label") ?? b.textContent);
    const i = names.findIndex((n) => /^Settings$/i.test(String(n)));
    expect(i).toBeGreaterThan(-1);
    expect(names[i + 1]).toMatch(/Subscription: Active/);
    await userEvent.click(btn);
    expect(h.navigate).toHaveBeenCalledWith("/app/settings/billing");
  });

  it("draws no dot when healthy", async () => {
    h.subscriptionStatus.mockResolvedValue(st({}));
    renderRail();
    await screen.findByRole("button", { name: /Subscription: Active/ });
    expect(screen.queryByTestId("billing-dot")).toBeNull();
  });

  it.each([
    ["RENEWAL_DUE", "reminder", /action needed soon \(Renewal due soon\)/],
    ["PAST_DUE", "overdue", /attention needed \(Payment overdue\)/],
    ["PAYMENT_PENDING", "overdue", /attention needed \(Awaiting payment\)/],
    ["SUSPENDED", "suspended", /workspace suspended/],
  ] as const)("%s shows the %s state with an accessible label", async (status, level, label) => {
    h.subscriptionStatus.mockResolvedValue(st({ status, access: status !== "SUSPENDED" }));
    renderRail();
    await screen.findByRole("button", { name: label });
    const dot = screen.getByTestId("billing-dot");
    expect(dot).toHaveAttribute("data-level", level);
    expect(dot).toHaveAttribute("aria-hidden", "true"); // decorative: the label speaks
  });

  it("members never see billing UI and the status isn't even requested for them", async () => {
    sessionMock.roles = ["member"];
    h.subscriptionStatus.mockResolvedValue(st({}));
    renderRail();
    await screen.findByRole("button", { name: /Settings/ });
    expect(screen.queryByRole("button", { name: /Subscription/ })).toBeNull();
    expect(h.subscriptionStatus).not.toHaveBeenCalled();
  });

  it("shows nothing until the status has loaded (no flicker, no guess)", async () => {
    h.subscriptionStatus.mockReturnValue(new Promise(() => {}));
    renderRail();
    await screen.findByRole("button", { name: /Settings/ });
    expect(screen.queryByRole("button", { name: /Subscription/ })).toBeNull();
  });

  it("highlights the subscription button (not Settings) while on that page", async () => {
    h.subscriptionStatus.mockResolvedValue(st({}));
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(
      <QueryClientProvider client={qc}>
        <MemoryRouter initialEntries={["/app/settings/billing"]}>
          <Rail section="settings" variant="side" />
        </MemoryRouter>
      </QueryClientProvider>,
    );
    expect(await screen.findByRole("button", { name: /Subscription: Active/ })).toHaveAttribute("aria-current", "page");
    expect(screen.getByRole("button", { name: "Settings" })).not.toHaveAttribute("aria-current");
  });

  it("appears in the mobile drawer too (same behaviour on every shell)", async () => {
    h.subscriptionStatus.mockResolvedValue(st({ status: "RENEWAL_DUE" }));
    renderRail("drawer");
    expect(await screen.findByRole("button", { name: /Subscription: action needed soon/ })).toBeInTheDocument();
  });
});
