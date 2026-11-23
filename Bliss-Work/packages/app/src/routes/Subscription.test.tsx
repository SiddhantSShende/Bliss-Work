import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import { ApiError, type SubscriptionStatusDTO } from "@taskboard/shared";

const h = vi.hoisted(() => ({
  subscriptionStatus: vi.fn(),
  subscriptionHandover: vi.fn(),
  subscriptionRefresh: vi.fn(),
}));
vi.mock("../lib/runtime", () => ({ useRuntime: () => ({ api: h, config: {} }) }));

const sessionMock = vi.hoisted(() => ({ roles: ["org_admin"] }));
vi.mock("../store/session", () => ({
  useSession: (sel: (s: { user: { roles: string[] } }) => unknown) => sel({ user: sessionMock }),
}));

const handover = vi.hoisted(() => ({ startHandover: vi.fn() }));
vi.mock("../lib/billingHandover", () => ({ startHandover: handover.startHandover, HandoverRefused: class extends Error {} }));

import { Subscription } from "./Subscription";

const base: SubscriptionStatusDTO = {
  status: "TRIAL_ACTIVE", access: true, isAdmin: true, planType: "trial", memberLimit: 9, activeMembers: 4,
  reservedInvitations: 1, availableSeats: 4, overLimit: false, trialEndsAt: "2026-11-19T09:00:00Z", periodStart: null,
  periodEnd: null, nextBillingDate: null, cancelAtPeriodEnd: false, suspendAt: null, deleteAt: null, billedBy: "AEIV Global",
};
const paid = (o: Partial<SubscriptionStatusDTO> = {}): SubscriptionStatusDTO => ({
  ...base, status: "ACTIVE", planType: "monthly", memberLimit: 12, activeMembers: 7, availableSeats: 4,
  trialEndsAt: "2026-11-08T09:00:00Z", periodStart: "2026-11-01T00:00:00Z", periodEnd: "2026-12-01T00:00:00Z",
  nextBillingDate: "2026-12-01T00:00:00Z", ...o,
});

// RNR GRC Dev team's real shape: a complimentary annual plan, 10 seats, 8 members, nothing owed.
const comp = (o: Partial<SubscriptionStatusDTO> = {}): SubscriptionStatusDTO => ({
  ...base, status: "ACTIVE", subscriptionType: "COMPLIMENTARY", planType: "annual", memberLimit: 10, activeMembers: 8,
  availableSeats: 2, trialEndsAt: "2026-11-27T09:57:00Z", periodStart: "2026-11-23T09:00:00Z", periodEnd: "2027-11-23T09:00:00Z",
  nextBillingDate: null, paymentStatus: "NOT_REQUIRED", paymentAmountMinor: 0, autoRenew: false, ...o,
});

beforeEach(() => {
  handover.startHandover.mockResolvedValue(undefined);
});
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  vi.useRealTimers();
  sessionMock.roles = ["org_admin"];
});

function renderPage(url = "/app/settings/billing") {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={[url]}>
        <Subscription />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

describe("Subscription page", () => {
  it("is for owners and admins only and doesn't even ask for the data otherwise", async () => {
    sessionMock.roles = ["member"];
    renderPage();
    expect(await screen.findByText("Admins only")).toBeInTheDocument();
    expect(h.subscriptionStatus).not.toHaveBeenCalled();
  });

  it("a trial shows its end date, the seats, 'Billed by AEIV Global' and only Upgrade", async () => {
    h.subscriptionStatus.mockResolvedValue(base);
    renderPage();
    expect(await screen.findByRole("button", { name: "Upgrade" })).toBeInTheDocument();
    expect(screen.getByText("Billed by AEIV Global")).toBeInTheDocument();
    expect(screen.getAllByText("Free trial").length).toBeGreaterThan(0);
    expect(screen.getByText("Purchased members").nextSibling).toHaveTextContent("9");
    expect(screen.getByText("Active members").nextSibling).toHaveTextContent("4");
    expect(screen.getByText("Available seats").nextSibling).toHaveTextContent("4");
    for (const name of ["Manage", "Renew", "Billing history"]) expect(screen.queryByRole("button", { name })).toBeNull();
    expect(screen.getByText(/Your free trial ends on/)).toBeInTheDocument();
  });

  it("an active plan shows period dates and Manage + Billing history, not Upgrade or Renew", async () => {
    h.subscriptionStatus.mockResolvedValue(paid());
    renderPage();
    expect(await screen.findByRole("button", { name: "Manage" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Billing history" })).toBeInTheDocument();
    for (const name of ["Upgrade", "Renew"]) expect(screen.queryByRole("button", { name })).toBeNull();
    expect(screen.getByText("Monthly")).toBeInTheDocument();
    expect(screen.getByText("Expires").nextSibling).toHaveTextContent("2026");
    expect(screen.getByText("Next renewal")).toBeInTheDocument();
    expect(screen.getByText("Purchased members").nextSibling).toHaveTextContent("12");
  });

  it("Upgrade and Renew open a checkout hand-over; Manage and Billing history open the manage hand-over", async () => {
    const user = userEvent.setup();
    h.subscriptionStatus.mockResolvedValue(paid({ status: "SUSPENDED", access: false, suspendAt: "2026-12-03T00:00:00Z", deleteAt: "2026-12-08T00:00:00Z" }));
    renderPage();
    await user.click(await screen.findByRole("button", { name: "Renew" }));
    await user.click(screen.getByRole("button", { name: "Manage" }));
    await user.click(screen.getByRole("button", { name: "Billing history" }));
    expect(handover.startHandover.mock.calls.map((c) => c[1])).toEqual(["checkout", "manage", "manage"]);
    expect(screen.getByText(/workspace is suspended/i)).toBeInTheDocument();
    expect(screen.getByText(/deleted on/)).toHaveTextContent("2026");
  });

  it("a scheduled cancellation offers Renew and says when it ends", async () => {
    h.subscriptionStatus.mockResolvedValue(paid({ cancelAtPeriodEnd: true }));
    renderPage();
    expect(await screen.findByRole("button", { name: "Renew" })).toBeInTheDocument();
    expect(screen.getByText(/set to end on/)).toBeInTheDocument();
  });

  it("over-limit explains that nobody was removed", async () => {
    h.subscriptionStatus.mockResolvedValue(paid({ overLimit: true, activeMembers: 14, availableSeats: 0 }));
    renderPage();
    expect(await screen.findByText(/Nobody has been removed/)).toBeInTheDocument();
  });

  it("a failed hand-over tells the admin instead of failing silently", async () => {
    const user = userEvent.setup();
    handover.startHandover.mockRejectedValue(new Error("boom"));
    h.subscriptionStatus.mockResolvedValue(base);
    renderPage();
    await user.click(await screen.findByRole("button", { name: "Upgrade" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Couldn't open the billing site");
  });

  it("a complimentary subscription shows its terms and offers nothing to buy, manage or renew", async () => {
    h.subscriptionStatus.mockResolvedValue(comp());
    renderPage();
    expect(await screen.findByText("Subscription type")).toBeInTheDocument();
    expect(screen.getByText("Subscription type").nextSibling).toHaveTextContent("Complimentary");
    expect(screen.getByText("Status").nextSibling).toHaveTextContent("Active");
    expect(screen.getByText("Plan").nextSibling).toHaveTextContent("Annual");
    expect(screen.getByText("Purchased members").nextSibling).toHaveTextContent("10");
    expect(screen.getByText("Active members").nextSibling).toHaveTextContent("8");
    expect(screen.getByText("Available seats").nextSibling).toHaveTextContent("2");
    expect(screen.getByText("Payment").nextSibling).toHaveTextContent("Not required");
    expect(screen.getByText("Amount").nextSibling).toHaveTextContent("0");
    expect(screen.getByText("Renewal").nextSibling).toHaveTextContent("Disabled");
    expect(screen.getByText("Expires").nextSibling).toHaveTextContent("2027");
    // the lapsed free trial must not be shown as if it still governed the org
    expect(screen.queryByText("Trial ends")).toBeNull();
    for (const name of ["Upgrade", "Manage", "Renew", "Billing history"]) expect(screen.queryByRole("button", { name })).toBeNull();
    expect(screen.getByText(/complimentary subscription\. No payment is required/)).toBeInTheDocument();
  });

  it("once a complimentary subscription has ended the admin can start a checkout, but not 'manage'", async () => {
    h.subscriptionStatus.mockResolvedValue(comp({ status: "CANCELLED", suspendAt: "2027-11-25T09:00:00Z", deleteAt: "2027-11-30T09:00:00Z" }));
    renderPage();
    expect(await screen.findByRole("button", { name: "Upgrade" })).toBeInTheDocument();
    for (const name of ["Manage", "Billing history"]) expect(screen.queryByRole("button", { name })).toBeNull();
    expect(screen.getByText(/subscription has ended/i)).toBeInTheDocument();
  });

  it.each([
    ["BILLING_NOT_CONFIGURED", /Billing isn't set up for this workspace yet/],
    ["COMPLIMENTARY_ACTIVE", /complimentary subscription\. There is nothing to buy/],
  ])("a %s refusal from the server is explained, not reported as 'try again'", async (domainCode, message) => {
    const user = userEvent.setup();
    handover.startHandover.mockRejectedValue(new ApiError(503, "x", { domainCode }));
    h.subscriptionStatus.mockResolvedValue(base);
    renderPage();
    await user.click(await screen.findByRole("button", { name: "Upgrade" }));
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent(message);
    expect(alert).not.toHaveTextContent("Please try again");
  });

  it("has no plan picker, price or payment form of its own", async () => {
    h.subscriptionStatus.mockResolvedValue(base);
    const { container } = renderPage();
    await screen.findByRole("button", { name: "Upgrade" });
    expect(container.querySelectorAll("input, select, textarea, form").length).toBe(0);
    expect(container.textContent).not.toMatch(/[$€£₹]|\bUSD\b|\bINR\b|per (month|seat)/i);
  });

  it("surfaces a load error", async () => {
    h.subscriptionStatus.mockRejectedValue(new Error("down"));
    renderPage();
    expect(await screen.findByText("Couldn't load the subscription.")).toBeInTheDocument();
  });
});

describe("returning from AEIV (?billing=return)", () => {
  it("shows 'Confirming your payment…' then confirms once a verified event has landed", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    h.subscriptionStatus.mockResolvedValueOnce(base).mockResolvedValue(paid());
    renderPage("/app/settings/billing?billing=return");
    expect(await screen.findByText("Confirming your payment…")).toBeInTheDocument();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(4000);
    });
    expect(await screen.findByText(/Payment confirmed/)).toBeInTheDocument();
    expect(h.subscriptionRefresh).not.toHaveBeenCalled(); // the event arrived; no fallback needed
  });

  it("after ~30 s with no event it asks the server to pull AEIV's snapshot exactly once", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    h.subscriptionStatus.mockResolvedValue(base);
    h.subscriptionRefresh.mockResolvedValue({ applied: false, result: "no_subscription" });
    renderPage("/app/settings/billing?billing=return");
    await screen.findByText("Confirming your payment…");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(29_000);
    });
    expect(h.subscriptionRefresh).not.toHaveBeenCalled();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5_000);
    });
    await waitFor(() => expect(h.subscriptionRefresh).toHaveBeenCalledTimes(1));
    expect(await screen.findByText(/haven't received confirmation yet/)).toBeInTheDocument();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(60_000);
    });
    expect(h.subscriptionRefresh).toHaveBeenCalledTimes(1);
  });

  it("the snapshot pull can confirm a payment whose webhook never arrived", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    h.subscriptionStatus.mockResolvedValue(base);
    h.subscriptionRefresh.mockImplementation(async () => {
      h.subscriptionStatus.mockResolvedValue(paid());
      return { applied: true, result: "processed" };
    });
    renderPage("/app/settings/billing?billing=return");
    await screen.findByText("Confirming your payment…");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(34_000);
    });
    expect(await screen.findByText(/Payment confirmed/)).toBeInTheDocument();
  });

  it("without the return flag it never polls or shows a banner", async () => {
    h.subscriptionStatus.mockResolvedValue(base);
    renderPage();
    await screen.findByRole("button", { name: "Upgrade" });
    expect(screen.queryByText("Confirming your payment…")).toBeNull();
    expect(h.subscriptionRefresh).not.toHaveBeenCalled();
  });
});
