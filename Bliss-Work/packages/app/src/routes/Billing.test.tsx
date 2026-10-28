import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";

const h = vi.hoisted(() => ({
  billingBalance: vi.fn(),
  billingLedger: vi.fn(),
  billingPackages: vi.fn(),
  billingPricing: vi.fn(),
  billingPurchaseQuote: vi.fn(),
  billingInitiatePurchase: vi.fn(),
  billingGetPurchase: vi.fn(),
  billingRetryPurchase: vi.fn(),
  billingConfirmPurchase: vi.fn(),
}));
const configMock = vi.hoisted(() => ({ billingBase: "http://billing.test" as string | undefined }));
vi.mock("../lib/runtime", () => ({
  useRuntime: () => ({ api: h, config: configMock }),
}));

const checkoutMock = vi.hoisted(() => ({ openRazorpayCheckout: vi.fn() }));
vi.mock("../lib/razorpayCheckout", () => ({
  openRazorpayCheckout: checkoutMock.openRazorpayCheckout,
}));

const sessionMock = vi.hoisted(() => ({ roles: ["org_admin"] }));
vi.mock("../store/session", () => ({
  useSession: (sel: (s: { user: { roles: string[] } }) => unknown) => sel({ user: sessionMock }),
}));

import { Billing } from "./Billing";

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  sessionMock.roles = ["org_admin"];
  configMock.billingBase = "http://billing.test";
  checkoutMock.openRazorpayCheckout.mockReset();
});

function renderBilling() {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <MemoryRouter>
        <Billing />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

describe("Billing (org settings)", () => {
  it("shows an admins-only message to a member and never calls the billing API", () => {
    sessionMock.roles = ["member"];
    renderBilling();
    expect(screen.getByText(/admins only/i)).toBeInTheDocument();
    expect(h.billingBalance).not.toHaveBeenCalled();
  });

  it("shows a loading state, then balance/pricing/packages/ledger for an admin", async () => {
    h.billingBalance.mockResolvedValue({ orgId: "org-1", balance: 42 });
    h.billingLedger.mockResolvedValue([
      { id: "l1", delta: 3, balanceAfter: 42, reason: "monthly_grant", referenceType: null, referenceId: null, createdAt: "2026-10-01T00:00:00Z" },
    ]);
    h.billingPackages.mockResolvedValue([{ id: "p1", name: "Starter", credits: 100, priceCents: 10000, currency: "usd", active: true }]);
    h.billingPricing.mockResolvedValue([
      { key: "admin_monthly_credits", value: 3, updatedAt: "2026-01-01T00:00:00Z", updatedBy: null },
      { key: "member_monthly_credits", value: 1, updatedAt: "2026-01-01T00:00:00Z", updatedBy: null },
      { key: "admin_reference_price_cents", value: 800, updatedAt: "2026-01-01T00:00:00Z", updatedBy: null },
      { key: "member_reference_price_cents", value: 500, updatedAt: "2026-01-01T00:00:00Z", updatedBy: null },
      { key: "admin_current_price_cents", value: 300, updatedAt: "2026-01-01T00:00:00Z", updatedBy: null },
      { key: "member_current_price_cents", value: 100, updatedAt: "2026-01-01T00:00:00Z", updatedBy: null },
    ]);

    renderBilling();
    expect(screen.getByText(/loading billing information/i)).toBeInTheDocument();

    await waitFor(() => expect(screen.getByText("42 credits")).toBeInTheDocument());
    expect(screen.getByText("Starter")).toBeInTheDocument();
    expect(screen.getByText("3 credits/mo")).toBeInTheDocument();
    expect(screen.getByText("1 credit/mo")).toBeInTheDocument();
    // No pricing EDIT controls anywhere on the org admin page — that's the
    // separate operator-only surface.
    expect(screen.queryByRole("button", { name: /save/i })).not.toBeInTheDocument();
  });

  it("shows the low-balance banner when the org balance is zero", async () => {
    h.billingBalance.mockResolvedValue({ orgId: "org-1", balance: 0 });
    h.billingLedger.mockResolvedValue([]);
    h.billingPackages.mockResolvedValue([]);
    h.billingPricing.mockResolvedValue([]);

    renderBilling();
    await waitFor(() => expect(screen.getByText(/low balance/i)).toBeInTheDocument());
  });

  it("shows an error state when the API call fails", async () => {
    h.billingBalance.mockRejectedValue(new Error("network error"));
    h.billingLedger.mockResolvedValue([]);
    h.billingPackages.mockResolvedValue([]);
    h.billingPricing.mockResolvedValue([]);

    renderBilling();
    await waitFor(() => expect(screen.getByText(/couldn't load billing information/i)).toBeInTheDocument());
  });

  it("explains the freemium model and never calls the API when billingBase is not configured", () => {
    configMock.billingBase = undefined;
    renderBilling();
    expect(
      screen.getByText("BlissWork currently operates on a freemium model. Billing and paid plans are not available in this version."),
    ).toBeInTheDocument();
    expect(h.billingBalance).not.toHaveBeenCalled();
  });

  it("fetches and displays a server-computed quote without recomputing it client-side", async () => {
    h.billingBalance.mockResolvedValue({ orgId: "org-1", balance: 42 });
    h.billingLedger.mockResolvedValue([]);
    h.billingPackages.mockResolvedValue([]);
    h.billingPricing.mockResolvedValue([]);
    h.billingPurchaseQuote.mockResolvedValue({
      credits: 10,
      baseUsd: "10",
      baseInr: "918.00",
      gstInr: "165.24",
      totalPayableInr: "1083.24",
      displayCurrency: null,
      displayCurrencyAmount: null,
      fxRate: "90",
      fxSource: "test",
      minCredits: 10,
    });

    renderBilling();
    await waitFor(() => expect(screen.getByText("42 credits")).toBeInTheDocument());

    const user = userEvent.setup();
    await user.click(screen.getByRole("button", { name: /get quote/i }));

    await waitFor(() => expect(screen.getByText("₹1083.24")).toBeInTheDocument());
    expect(h.billingPurchaseQuote).toHaveBeenCalledWith({ credits: 10 });
    expect(screen.getByRole("button", { name: /buy now/i })).toBeInTheDocument();
  });

  it("initiates a purchase with an idempotency key and shows the pending status", async () => {
    h.billingBalance.mockResolvedValue({ orgId: "org-1", balance: 42 });
    h.billingLedger.mockResolvedValue([]);
    h.billingPackages.mockResolvedValue([]);
    h.billingPricing.mockResolvedValue([]);
    h.billingPurchaseQuote.mockResolvedValue({
      credits: 10,
      baseUsd: "10",
      baseInr: "918.00",
      gstInr: "165.24",
      totalPayableInr: "1083.24",
      displayCurrency: null,
      displayCurrencyAmount: null,
      fxRate: "90",
      fxSource: "test",
      minCredits: 10,
    });
    h.billingInitiatePurchase.mockResolvedValue({
      id: "purchase-1",
      status: "pending",
      credits: 10,
      baseInrCents: 91800,
      gstInrCents: 16524,
      totalPayableInrCents: 108324,
      displayCurrency: null,
      displayCurrencyAmount: null,
      gatewayOrderId: "po_abc",
      razorpayKeyId: null,
      gatewayEnabled: false,
      idempotencyKey: "k1",
    });
    h.billingGetPurchase.mockResolvedValue({
      id: "purchase-1",
      status: "pending",
      credits: 10,
      baseInrCents: 91800,
      gstInrCents: 16524,
      totalPayableInrCents: 108324,
      displayCurrency: null,
      displayCurrencyAmount: null,
      gatewayOrderId: "po_abc",
      razorpayKeyId: null,
      gatewayEnabled: false,
      idempotencyKey: "k1",
    });

    renderBilling();
    await waitFor(() => expect(screen.getByText("42 credits")).toBeInTheDocument());

    const user = userEvent.setup();
    await user.click(screen.getByRole("button", { name: /get quote/i }));
    await waitFor(() => expect(screen.getByRole("button", { name: /buy now/i })).toBeInTheDocument());
    await user.click(screen.getByRole("button", { name: /buy now/i }));

    await waitFor(() => expect(h.billingInitiatePurchase).toHaveBeenCalledTimes(1));
    const call = h.billingInitiatePurchase.mock.calls[0];
    expect(call).toBeDefined();
    if (!call) throw new Error("expected billingInitiatePurchase to have been called");
    const [body, idempotencyKey] = call;
    expect(body).toEqual({ credits: 10 });
    expect(typeof idempotencyKey).toBe("string");
    expect(idempotencyKey.length).toBeGreaterThan(0);

    await waitFor(() => expect(screen.getByText(/payment pending/i)).toBeInTheDocument());
    // razorpayKeyId was null on this mocked purchase -- Checkout must never
    // be launched without it.
    expect(checkoutMock.openRazorpayCheckout).not.toHaveBeenCalled();
  });

  function mockQuoteAndQueries() {
    h.billingBalance.mockResolvedValue({ orgId: "org-1", balance: 42 });
    h.billingLedger.mockResolvedValue([]);
    h.billingPackages.mockResolvedValue([]);
    h.billingPricing.mockResolvedValue([]);
    h.billingPurchaseQuote.mockResolvedValue({
      credits: 10,
      baseUsd: "10",
      baseInr: "918.00",
      gstInr: "165.24",
      totalPayableInr: "1083.24",
      displayCurrency: null,
      displayCurrencyAmount: null,
      fxRate: "90",
      fxSource: "test",
      minCredits: 10,
    });
  }

  function purchasePayload(overrides: Partial<Record<string, unknown>> = {}) {
    return {
      id: "purchase-1",
      status: "pending",
      credits: 10,
      baseInrCents: 91800,
      gstInrCents: 16524,
      totalPayableInrCents: 108324,
      displayCurrency: null,
      displayCurrencyAmount: null,
      gatewayOrderId: "order_abc",
      razorpayKeyId: "rzp_test_key",
      gatewayEnabled: true,
      idempotencyKey: "k1",
      ...overrides,
    };
  }

  it("opens Razorpay Checkout with the order id and key, and never shows completion from the browser callback alone", async () => {
    mockQuoteAndQueries();
    const pending = purchasePayload();
    h.billingInitiatePurchase.mockResolvedValue(pending);
    h.billingGetPurchase.mockResolvedValue(pending); // still pending even after the "success" callback
    h.billingConfirmPurchase.mockResolvedValue(purchasePayload({ status: "pending" }));
    checkoutMock.openRazorpayCheckout.mockImplementation(async (opts) => {
      opts.handler({
        razorpay_order_id: "order_abc",
        razorpay_payment_id: "pay_1",
        razorpay_signature: "sig_1",
      });
    });

    renderBilling();
    await waitFor(() => expect(screen.getByText("42 credits")).toBeInTheDocument());

    const user = userEvent.setup();
    await user.click(screen.getByRole("button", { name: /get quote/i }));
    await waitFor(() => expect(screen.getByRole("button", { name: /buy now/i })).toBeInTheDocument());
    await user.click(screen.getByRole("button", { name: /buy now/i }));

    await waitFor(() => expect(checkoutMock.openRazorpayCheckout).toHaveBeenCalledTimes(1));
    const opts = checkoutMock.openRazorpayCheckout.mock.calls[0]?.[0];
    expect(opts).toMatchObject({ key: "rzp_test_key", order_id: "order_abc" });

    await waitFor(() => expect(h.billingConfirmPurchase).toHaveBeenCalledWith("purchase-1", {
      razorpayOrderId: "order_abc",
      razorpayPaymentId: "pay_1",
      razorpaySignature: "sig_1",
    }));

    // Backend still says pending (confirm alone never grants) -- UI must
    // reflect that, not a browser-side "success".
    await waitFor(() => expect(screen.getByText(/payment pending/i)).toBeInTheDocument());
  });

  it("shows a retry option on Checkout dismissal, never marking anything failed client-side, and retry opens a new order", async () => {
    mockQuoteAndQueries();
    const pending = purchasePayload();
    h.billingInitiatePurchase.mockResolvedValue(pending);
    h.billingGetPurchase.mockResolvedValue(pending);
    let dismiss: (() => void) | undefined;
    checkoutMock.openRazorpayCheckout.mockImplementation(async (opts) => {
      dismiss = opts.modal?.ondismiss;
    });

    renderBilling();
    await waitFor(() => expect(screen.getByText("42 credits")).toBeInTheDocument());

    const user = userEvent.setup();
    await user.click(screen.getByRole("button", { name: /get quote/i }));
    await waitFor(() => expect(screen.getByRole("button", { name: /buy now/i })).toBeInTheDocument());
    await user.click(screen.getByRole("button", { name: /buy now/i }));
    await waitFor(() => expect(checkoutMock.openRazorpayCheckout).toHaveBeenCalledTimes(1));

    dismiss?.();
    // Dismissal is not a failure -- status must still read pending.
    await waitFor(() => expect(screen.getByText(/payment pending/i)).toBeInTheDocument());

    const retried = purchasePayload({ gatewayOrderId: "order_retry1" });
    h.billingRetryPurchase.mockResolvedValue(retried);
    const retryButton = await screen.findByRole("button", { name: /retry/i });
    await user.click(retryButton);

    await waitFor(() => expect(h.billingRetryPurchase).toHaveBeenCalledWith("purchase-1"));
    await waitFor(() => expect(checkoutMock.openRazorpayCheckout).toHaveBeenCalledTimes(2));
    expect(checkoutMock.openRazorpayCheckout.mock.calls[1]?.[0]).toMatchObject({ order_id: "order_retry1" });
  });

  it("shows an error when the Checkout script itself fails to load", async () => {
    mockQuoteAndQueries();
    const pending = purchasePayload();
    h.billingInitiatePurchase.mockResolvedValue(pending);
    h.billingGetPurchase.mockResolvedValue(pending);
    checkoutMock.openRazorpayCheckout.mockRejectedValue(new Error("script failed to load"));

    renderBilling();
    await waitFor(() => expect(screen.getByText("42 credits")).toBeInTheDocument());

    const user = userEvent.setup();
    await user.click(screen.getByRole("button", { name: /get quote/i }));
    await waitFor(() => expect(screen.getByRole("button", { name: /buy now/i })).toBeInTheDocument());
    await user.click(screen.getByRole("button", { name: /buy now/i }));

    await waitFor(() => expect(screen.getByText(/couldn't load the checkout/i)).toBeInTheDocument());
  });
});
