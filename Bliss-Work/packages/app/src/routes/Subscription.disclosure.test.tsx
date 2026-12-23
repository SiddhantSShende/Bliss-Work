/**
 * MSA-16/17/18 (Store policy 10.8.4 and 10.8.2): the billing screen says who sells, where checkout happens, that paid
 * plans renew until cancelled, how to cancel, what happens when a plan ends, and links Terms/Privacy. Purchase actions
 * are unchanged: AEIV's checkout opens in the browser.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import { LEGAL_URLS, type SubscriptionStatusDTO } from "@taskboard/shared";

const h = vi.hoisted(() => ({ subscriptionStatus: vi.fn(), subscriptionHandover: vi.fn(), subscriptionRefresh: vi.fn() }));
const rt = vi.hoisted(() => ({ config: {} as Record<string, never> }));
vi.mock("../lib/runtime", () => ({ useRuntime: () => ({ api: h, config: rt.config }) }));
vi.mock("../store/session", () => ({
  useSession: (sel: (s: { user: { roles: string[] } }) => unknown) => sel({ user: { roles: ["org_admin"] } }),
}));
const handover = vi.hoisted(() => ({ startHandover: vi.fn() }));
vi.mock("../lib/billingHandover", () => ({ startHandover: handover.startHandover, HandoverRefused: class extends Error {} }));

import { Subscription } from "./Subscription";

const trial: SubscriptionStatusDTO = {
  status: "TRIAL_ACTIVE", access: true, isAdmin: true, planType: "trial", memberLimit: 9, activeMembers: 4,
  reservedInvitations: 1, availableSeats: 4, overLimit: false, trialEndsAt: "2026-11-19T09:00:00Z", periodStart: null,
  periodEnd: null, nextBillingDate: null, cancelAtPeriodEnd: false, suspendAt: null, deleteAt: null, billedBy: "AEIV Global",
};
const paid = (o: Partial<SubscriptionStatusDTO> = {}): SubscriptionStatusDTO => ({
  ...trial, status: "ACTIVE", planType: "monthly", memberLimit: 12, activeMembers: 7, availableSeats: 4, canAddSeats: true,
  maxAdditionalSeats: 100, periodStart: "2026-11-01T00:00:00Z", periodEnd: "2026-12-01T00:00:00Z",
  nextBillingDate: "2026-12-01T00:00:00Z", ...o,
});

beforeEach(() => {
  rt.config = {};
  handover.startHandover.mockResolvedValue(undefined);
});
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

function renderPage() {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={["/app/settings/billing"]}>
        <Subscription />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

const disclosure = () => screen.getByRole("region", { name: "How billing works" });
// the page header's icon-only back button has no text; only labelled actions matter here
const buttons = () => screen.queryAllByRole("button").map((b) => b.textContent).filter(Boolean);

describe("billing disclosure", () => {
  it("names the seller, the browser checkout, auto-renewal, cancellation and what happens after expiry", async () => {
    h.subscriptionStatus.mockResolvedValue(paid());
    renderPage();
    const d = within(await waitFor(disclosure));
    expect(d.getByText(/sold and billed by AEIV Global/)).toBeInTheDocument();
    expect(d.getByText(/does not receive or store your card or payment details/)).toBeInTheDocument();
    expect(d.getByText(/open the seller's website in your web browser/)).toBeInTheDocument();
    expect(d.getByText(/price, billing period, taxes, renewal terms and cancellation terms are shown there before you pay/)).toBeInTheDocument();
    expect(d.getByText(/renew automatically at the end of each billing period until they are cancelled/)).toBeInTheDocument();
    expect(d.getByText(/choose Manage or Billing history/)).toBeInTheDocument();
    expect(d.getByText(/takes effect at the end of the period you have already paid for/)).toBeInTheDocument();
    expect(d.getByText(/short grace period and is then suspended/)).toBeInTheDocument();
    expect(d.getByText(/permanently deleted/)).toBeInTheDocument();
  });

  it("uses the server's billedBy as the seller name, never a hard-coded one", async () => {
    h.subscriptionStatus.mockResolvedValue(paid({ billedBy: "Example Seller Ltd" }));
    renderPage();
    expect(await within(await waitFor(disclosure)).findByText(/sold and billed by Example Seller Ltd/)).toBeInTheDocument();
  });

  it("states no price (BlissWork owns none)", async () => {
    h.subscriptionStatus.mockResolvedValue(trial);
    renderPage();
    const text = (await waitFor(disclosure)).textContent ?? "";
    expect(text).not.toMatch(/[$€£₹]\s?\d|\bUSD\b|\bINR\b|\bper seat\b/i);
  });

  it("links the Terms of Service and Privacy Policy from the central legal URLs", async () => {
    h.subscriptionStatus.mockResolvedValue(trial);
    renderPage();
    const d = within(await waitFor(disclosure));
    expect(d.getByRole("link", { name: /Privacy Policy/ })).toHaveAttribute("href", LEGAL_URLS.privacyPolicy);
    expect(d.getByRole("link", { name: /Terms of Service/ })).toHaveAttribute("href", LEGAL_URLS.termsOfService);
  });

  it("puts a checkout hint next to the trial-expiry / lockout banner that points at billing", async () => {
    h.subscriptionStatus.mockResolvedValue(paid({ status: "SUSPENDED", access: false, suspendAt: "2026-12-03T00:00:00Z", deleteAt: "2026-12-08T00:00:00Z" }));
    renderPage();
    const banner = (await screen.findByText(/workspace is suspended/i)).closest("[role=status]") as HTMLElement;
    expect(within(banner).getByText(/Checkout opens in your browser on AEIV Global's website/)).toBeInTheDocument();
    cleanup();
    h.subscriptionStatus.mockResolvedValue(trial);
    renderPage();
    const trialBanner = (await screen.findByText(/Your free trial ends on/)).closest("[role=status]") as HTMLElement;
    expect(within(trialBanner).getByText(/price and renewal terms are shown there before you pay/)).toBeInTheDocument();
  });
});
