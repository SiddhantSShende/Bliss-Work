import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { BillingDonationCheckoutDTO, BillingDonationDTO } from "@taskboard/shared";
import i18n from "../i18n";
import { ensureLocaleLoaded } from "../i18n/catalogs";
import type { RazorpayOptions } from "../lib/razorpayCheckout";
import {
  isValidWorkEmail,
  parseDonationAmount,
  parseDonationAmountCents,
  SettingsSupport,
  validateCustomizationRequest,
  validateOnPremRequest,
} from "./SettingsSupport";

type Api = Parameters<typeof SettingsSupport>[0]["api"];

const iso = (msAgo: number) => new Date(Date.now() - msAgo).toISOString();
const donation = (over: Partial<BillingDonationDTO> = {}): BillingDonationDTO => ({
  id: "donation-1",
  status: "pending",
  amountUsd: "5.00",
  amountMinor: 500,
  currency: "USD",
  amountRefundedMinor: 0,
  transactionReference: null,
  createdAt: iso(60_000),
  completedAt: null,
  updatedAt: iso(60_000),
  provider: "razorpay_usd",
  failureReason: null,
  disputeStatus: null,
  receiptAvailable: false,
  hasOrder: false,
  ...over,
});
const paid = (over: Partial<BillingDonationDTO> = {}) =>
  donation({ status: "completed", transactionReference: "pay_REAL000001", completedAt: iso(1000), receiptAvailable: true, hasOrder: true, ...over });

const CHECKOUT: BillingDonationCheckoutDTO = {
  donationId: "donation-1",
  orderId: "order_TEST000001",
  keyId: "rzp_test_publishable",
  amountMinor: 500,
  currency: "USD",
  name: "BlissWork",
  description: "Donation to BlissWork",
  prefill: { name: "alex" },
  status: "processing",
};
const CONFIG = {
  enabled: true,
  reason: null,
  currency: "USD",
  minUsd: 1,
  maxUsd: 5000,
  presetsUsd: [1, 5, 10, 25],
  razorpayKeyId: "rzp_test_publishable",
  mode: "test",
  paypalEnabled: false,
};
const CHECKOUT_RESULT = {
  razorpay_order_id: "order_TEST000001",
  razorpay_payment_id: "pay_TEST000001",
  razorpay_signature: "0123456789abcdef0123456789abcdef",
};
const FAST_POLL = { intervalMs: 5, maxMs: 400 };

function deferred<T>() {
  let resolve!: (v: T) => void;
  let reject!: (e: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}
const httpError = (status: number, domainCode?: string) =>
  Object.assign(new Error(`http ${status}`), { status, domainCode });

/** A stand-in for Razorpay's checkout.js: records every opening so a test can play the part of the donor. */
type Opening = { options: RazorpayOptions; open: ReturnType<typeof vi.fn>; fire: (event: string, payload?: unknown) => void };
let openings: Opening[] = [];
class FakeRazorpay {
  private listeners = new Map<string, (p: unknown) => void>();
  readonly open = vi.fn();
  constructor(readonly options: RazorpayOptions) {
    openings.push({ options, open: this.open, fire: (e, p) => this.listeners.get(e)?.(p) });
  }
  on(event: string, cb: (p: unknown) => void) {
    this.listeners.set(event, cb);
  }
}
const lastOpening = () => openings[openings.length - 1]!;

function makeApi(overrides: Partial<Api> = {}): Api {
  return {
    billingDonationConfig: vi.fn().mockResolvedValue(CONFIG),
    billingInitiateDonation: vi.fn().mockResolvedValue(donation()),
    billingCheckoutDonation: vi.fn().mockResolvedValue(CHECKOUT),
    billingVerifyDonation: vi.fn().mockResolvedValue(paid()),
    billingRefreshDonation: vi.fn().mockResolvedValue(donation({ status: "processing" })),
    billingCancelDonation: vi.fn().mockResolvedValue(donation({ status: "cancelled" })),
    billingListDonations: vi.fn().mockResolvedValue([]),
    billingDonationReceipt: vi.fn().mockResolvedValue({
      receiptNumber: "BW-202611-AAAA1111",
      donationId: "donation-1",
      status: "completed",
      amountMinor: 500,
      amountRefundedMinor: 0,
      currency: "USD",
      paidAt: "2026-11-27T10:00:00+00:00",
      transactionReference: "pay_REAL000001",
      issuer: "BlissWork",
      donor: { name: "alex", email: null },
      organizationName: null,
    }),
    submitSupportRequest: vi.fn().mockResolvedValue({ message: "Your support request has been submitted." }),
    ...overrides,
  } as Api;
}

function renderSupport(api = makeApi(), billingConfigured = true, polling = FAST_POLL) {
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={queryClient}>
      <SettingsSupport api={api} billingConfigured={billingConfigured} polling={polling} />
    </QueryClientProvider>,
  );
  return { api, user: userEvent.setup() };
}

async function openPanel(user: ReturnType<typeof userEvent.setup>, name: RegExp) {
  await user.click(screen.getByRole("button", { name }));
}

/** Opens the donation panel and waits for the config to enable the Donate button. */
async function openDonate(api = makeApi(), polling = FAST_POLL) {
  const rendered = renderSupport(api, true, polling);
  await openPanel(rendered.user, /Donate to BlissWork/);
  await waitFor(() => expect(screen.getByRole("button", { name: /^Donate \$/ })).toBeEnabled());
  return rendered;
}
const donateButton = (name: RegExp | string = /^Donate(?! to)/) => screen.getByRole("button", { name });
const mockOf = (fn: unknown) => fn as ReturnType<typeof vi.fn>;

beforeEach(() => {
  openings = [];
  (window as unknown as { Razorpay?: unknown }).Razorpay = FakeRazorpay;
});
afterEach(() => {
  delete (window as unknown as { Razorpay?: unknown }).Razorpay;
  document.querySelectorAll('script[src*="checkout.razorpay.com"]').forEach((s) => s.remove());
  vi.restoreAllMocks();
});

describe("donation amount validation", () => {
  it.each([
    ["1", 100],
    ["5", 500],
    ["25", 2500],
    ["1.25", 125],
    ["1.5", 150],
    ["1.07", 107],
    ["1.15", 115],
    ["1000000", 100_000_000],
  ])("parses USD %s into exactly %i cents", (text, cents) => {
    expect(parseDonationAmountCents(text)).toBe(cents);
    expect(parseDonationAmount(text)).toBe(cents / 100);
  });

  it.each(["", " ", "0", "-1", "0.99", "1.001", "1.", ".5", "1e3", "1,5", "1000001", "NaN", "$5", "5 USD", "99999999999999999999"])(
    "rejects unsupported USD %j",
    (text) => {
      expect(parseDonationAmountCents(text)).toBeNull();
      expect(parseDonationAmount(text)).toBeNull();
    },
  );

  it("applies the server's configured minimum and maximum when they are known", () => {
    expect(parseDonationAmountCents("5000", 5000)).toBe(500_000);
    expect(parseDonationAmountCents("5000.01", 5000)).toBeNull();
    expect(parseDonationAmountCents("1", 5000)).toBe(100);
    expect(parseDonationAmountCents("1", 5000, 2)).toBeNull();
    expect(parseDonationAmountCents("2", 5000, 2)).toBe(200);
  });
});

describe("service request validation", () => {
  it("validates on-prem required fields, work email, and expected user count", async () => {
    expect(isValidWorkEmail("work@example.com")).toBe(true);
    expect(isValidWorkEmail("not-an-email")).toBe(false);
    expect(validateOnPremRequest({
      organizationName: " ",
      workEmail: "bad",
      contactName: "",
      companySize: "",
      industry: "",
      expectedUsers: "-2",
      deploymentEnvironment: "",
      technicalRequirements: " ",
      securityRequirements: "",
      additionalDetails: "",
    })).toBe("organizationNameRequired");
    expect(validateOnPremRequest({
      organizationName: "Org",
      workEmail: "person@work.example",
      contactName: "Person",
      companySize: "",
      industry: "",
      expectedUsers: "2.5",
      deploymentEnvironment: "",
      technicalRequirements: "Linux servers",
      securityRequirements: "",
      additionalDetails: "",
    })).toBe("expectedUsersInvalid");
  });

  it("requires request type, subject, and detailed customization requirements", async () => {
    expect(validateCustomizationRequest({
      organizationName: "Org",
      workEmail: "person@work.example",
      contactName: "Person",
      requestType: "",
      subject: "",
      requirements: "",
      timeline: "",
      budgetUsd: "",
      additionalInformation: "",
    })).toBe("requestTypeRequired");
  });
});

describe("donation availability (GET /donations/config decides)", () => {
  it("offers exactly the server's presets plus Custom, and no donor-detail fields", async () => {
    await openDonate();
    for (const name of ["$1", "$5", "$10", "$25", "Custom"]) {
      expect(screen.getByRole("radio", { name })).toBeInTheDocument();
    }
    expect(screen.getAllByRole("radio")).toHaveLength(5);
    expect(screen.queryByLabelText(/e-?mail|name|message/i)).not.toBeInTheDocument();
  });

  it("keeps Donate disabled, and creates nothing, until the config arrives", async () => {
    const config = deferred<typeof CONFIG>();
    const api = makeApi({ billingDonationConfig: vi.fn().mockReturnValue(config.promise) });
    const { user } = renderSupport(api);
    await openPanel(user, /Donate to BlissWork/);
    expect(donateButton()).toBeDisabled();
    fireEvent.submit(donateButton().closest("form")!);
    expect(api.billingInitiateDonation).not.toHaveBeenCalled();
    await act(async () => config.resolve(CONFIG));
    await waitFor(() => expect(donateButton()).toBeEnabled());
  });

  it.each([
    ["not_configured", /Online donations are not set up yet/],
    ["disabled", /switched off at the moment/],
    ["live_not_authorised", /not open yet/],
    ["something_new", /temporarily unavailable/],
  ])("shows an honest message and disables Donate when the config says %s", async (reason, text) => {
    const api = makeApi({ billingDonationConfig: vi.fn().mockResolvedValue({ ...CONFIG, enabled: false, reason }) });
    const { user } = renderSupport(api);
    await openPanel(user, /Donate to BlissWork/);
    expect(await screen.findByText(text)).toBeInTheDocument();
    expect(donateButton()).toBeDisabled();
    for (const radio of screen.getAllByRole("radio")) expect(radio).toBeDisabled();
    fireEvent.submit(donateButton().closest("form")!);
    expect(api.billingInitiateDonation).not.toHaveBeenCalled();
  });

  it("shows the generic unavailable text, and does not enable Donate, when the config cannot be read", async () => {
    const api = makeApi({ billingDonationConfig: vi.fn().mockRejectedValue(httpError(500)) });
    const { user } = renderSupport(api);
    await openPanel(user, /Donate to BlissWork/);
    expect(await screen.findByText("Online donations are temporarily unavailable.")).toBeInTheDocument();
    expect(donateButton()).toBeDisabled();
  });

  it("shows NO unavailable message when donations are enabled", async () => {
    await openDonate();
    expect(screen.queryByText(/unavailable|not set up|switched off|not open yet/i)).not.toBeInTheDocument();
  });

  it("makes no donation requests at all when billing is not configured", async () => {
    const api = makeApi();
    const { user } = renderSupport(api, false);
    await openPanel(user, /Donate to BlissWork/);
    expect(await screen.findByText(/temporarily unavailable/)).toBeInTheDocument();
    expect(donateButton()).toBeDisabled();
    expect(api.billingDonationConfig).not.toHaveBeenCalled();
    expect(api.billingListDonations).not.toHaveBeenCalled();
  });

  it("does not mention PayPal or AEIV unless the server says PayPal is enabled", async () => {
    await openDonate();
    expect(screen.queryByText(/paypal/i)).not.toBeInTheDocument();
    expect(screen.queryByText(/aeiv/i)).not.toBeInTheDocument();
    expect(screen.getByText(/Razorpay Checkout/)).toBeInTheDocument();
  });

  it("mentions PayPal only when config.paypalEnabled is true", async () => {
    await openDonate(makeApi({ billingDonationConfig: vi.fn().mockResolvedValue({ ...CONFIG, paypalEnabled: true }) }));
    expect(screen.getByText(/PayPal is also available/)).toBeInTheDocument();
  });
});

describe("custom amount", () => {
  it("sends the exact typed amount, once, for a valid custom value", async () => {
    const { api, user } = await openDonate();
    await user.click(screen.getByRole("radio", { name: "Custom" }));
    await user.type(screen.getByLabelText("Custom donation amount in USD"), "12.34");
    await user.click(screen.getByRole("button", { name: "Donate $12.34" }));
    await waitFor(() => expect(api.billingInitiateDonation).toHaveBeenCalledWith(12.34, expect.any(String)));
  });

  it.each(["0.99", "1.001", "5000.01", "abc"])("refuses %s: shows the rule, disables Donate, contacts nobody", async (text) => {
    const { api, user } = await openDonate();
    await user.click(screen.getByRole("radio", { name: "Custom" }));
    const input = screen.getByLabelText("Custom donation amount in USD");
    await user.clear(input);
    fireEvent.change(input, { target: { value: text } });
    if (text !== "abc") {
      expect(await screen.findByText(/Enter a valid USD amount from \$1\.00 to \$5,000/)).toBeInTheDocument();
    }
    expect(donateButton()).toBeDisabled();
    fireEvent.submit(donateButton().closest("form")!);
    expect(api.billingInitiateDonation).not.toHaveBeenCalled();
  });
});

describe("paying through Razorpay Checkout", () => {
  it("creates the donation, then the order, then opens Checkout with ONLY the server's order data", async () => {
    const api = makeApi({ billingInitiateDonation: vi.fn().mockResolvedValue(donation({ id: "donation-1" })) });
    const { user } = await openDonate(api);
    await user.click(screen.getByRole("radio", { name: "$5" }));
    await user.click(screen.getByRole("button", { name: "Donate $5.00" }));

    await waitFor(() => expect(openings).toHaveLength(1));
    expect(api.billingInitiateDonation).toHaveBeenCalledWith(5, expect.any(String));
    expect(mockOf(api.billingInitiateDonation).mock.calls[0]).toHaveLength(2); // amount + key only
    expect(api.billingCheckoutDonation).toHaveBeenCalledWith("donation-1");
    const { options, open } = lastOpening();
    expect(open).toHaveBeenCalledTimes(1);
    expect(options).toMatchObject({
      key: "rzp_test_publishable",
      order_id: "order_TEST000001",
      amount: 500,
      currency: "USD",
      name: "BlissWork",
      description: "Donation to BlissWork",
      prefill: { name: "alex" },
    });
    // Nothing but what Checkout needs: no secret, no donation/org id, no status.
    expect(Object.keys(options).sort()).toEqual(
      ["amount", "currency", "description", "handler", "key", "modal", "name", "order_id", "prefill", "theme"],
    );
    expect(JSON.stringify(options)).not.toMatch(/secret/i);
    expect(screen.queryByText(/Thank you/)).not.toBeInTheDocument();
  });

  it("shows success ONLY after the server's verify answer says completed (never on the browser callback)", async () => {
    const verify = deferred<BillingDonationDTO>();
    const api = makeApi({ billingVerifyDonation: vi.fn().mockReturnValue(verify.promise) });
    const { user } = await openDonate(api);
    await user.click(donateButton());
    await waitFor(() => expect(openings).toHaveLength(1));

    act(() => lastOpening().options.handler(CHECKOUT_RESULT));
    expect(api.billingVerifyDonation).toHaveBeenCalledWith("donation-1", {
      razorpayOrderId: "order_TEST000001",
      razorpayPaymentId: "pay_TEST000001",
      razorpaySignature: CHECKOUT_RESULT.razorpay_signature,
    });
    expect(await screen.findAllByText("Confirming your payment…")).not.toHaveLength(0);
    expect(screen.queryByText(/Thank you/)).not.toBeInTheDocument();
    expect(donateButton("Confirming your payment…")).toBeDisabled();

    const listCalls = mockOf(api.billingListDonations).mock.calls.length;
    await act(async () => verify.resolve(paid()));
    expect(await screen.findByText(/Your \$5\.00 donation is confirmed/)).toBeInTheDocument();
    // The history is refreshed once the backend has settled it, and the reference is shown.
    await waitFor(() => expect(mockOf(api.billingListDonations).mock.calls.length).toBeGreaterThan(listCalls));
    expect(screen.getByText("pay_REAL000001")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Download receipt" })).toBeInTheDocument();
  });

  it("shows a pending state and polls /refresh (bounded) when the server has not confirmed yet", async () => {
    const refresh = vi
      .fn()
      .mockResolvedValueOnce(donation({ status: "processing" }))
      .mockResolvedValueOnce(donation({ status: "processing" }))
      .mockResolvedValue(paid());
    const api = makeApi({
      billingVerifyDonation: vi.fn().mockResolvedValue(donation({ status: "processing" })),
      billingRefreshDonation: refresh,
    });
    const { user } = await openDonate(api);
    await user.click(donateButton());
    await waitFor(() => expect(openings).toHaveLength(1));
    act(() => lastOpening().options.handler(CHECKOUT_RESULT));

    expect(await screen.findByText(/Waiting for the payment provider to confirm/)).toBeInTheDocument();
    expect(screen.queryByText(/Thank you/)).not.toBeInTheDocument();
    expect(await screen.findByText(/Your \$5\.00 donation is confirmed/)).toBeInTheDocument();
    expect(refresh).toHaveBeenCalledTimes(3);
    expect(refresh).toHaveBeenCalledWith("donation-1");
  });

  it("stops polling at the bound, never claims success, and lets the donor check again", async () => {
    const refresh = vi.fn().mockResolvedValue(donation({ status: "processing" }));
    const api = makeApi({
      billingVerifyDonation: vi.fn().mockResolvedValue(donation({ status: "processing" })),
      billingRefreshDonation: refresh,
    });
    const { user } = await openDonate(api, { intervalMs: 5, maxMs: 60 });
    await user.click(donateButton());
    await waitFor(() => expect(openings).toHaveLength(1));
    act(() => lastOpening().options.handler(CHECKOUT_RESULT));

    expect(await screen.findByText(/still waiting for the payment provider/)).toBeInTheDocument();
    expect(screen.queryByText(/Thank you/)).not.toBeInTheDocument();
    const calls = refresh.mock.calls.length;
    await new Promise((r) => setTimeout(r, 120));
    expect(refresh.mock.calls.length).toBe(calls); // really stopped
    await user.click(screen.getByRole("button", { name: "Check again" }));
    await waitFor(() => expect(refresh.mock.calls.length).toBeGreaterThan(calls));
  });

  it("treats a rejected signature (400) as NOT paid and keeps asking the backend", async () => {
    const api = makeApi({ billingVerifyDonation: vi.fn().mockRejectedValue(httpError(400, "INVALID_PAYMENT_SIGNATURE")) });
    const { user } = await openDonate(api);
    await user.click(donateButton());
    await waitFor(() => expect(openings).toHaveLength(1));
    act(() => lastOpening().options.handler(CHECKOUT_RESULT));
    expect(await screen.findByText(/couldn't verify that payment yet/)).toBeInTheDocument();
    await waitFor(() => expect(api.billingRefreshDonation).toHaveBeenCalled());
    expect(screen.queryByText(/Thank you/)).not.toBeInTheDocument();
  });

  it("keeps waiting (no success, no error) when verify itself cannot be reached", async () => {
    const api = makeApi({ billingVerifyDonation: vi.fn().mockRejectedValue(httpError(503, "DONATION_PROVIDER_UNAVAILABLE")) });
    const { user } = await openDonate(api);
    await user.click(donateButton());
    await waitFor(() => expect(openings).toHaveLength(1));
    act(() => lastOpening().options.handler(CHECKOUT_RESULT));
    expect(await screen.findByText(/Waiting for the payment provider to confirm/)).toBeInTheDocument();
    expect(screen.queryByText(/Thank you/)).not.toBeInTheDocument();
  });

  it("reports a failed payment, asks the backend, and lets the donor retry the SAME donation", async () => {
    const api = makeApi({ billingRefreshDonation: vi.fn().mockResolvedValue(donation({ status: "failed", hasOrder: true })) });
    const { user } = await openDonate(api);
    await user.click(donateButton());
    await waitFor(() => expect(openings).toHaveLength(1));

    act(() => lastOpening().fire("payment.failed", { error: { description: "card declined" } }));
    expect(await screen.findByText(/The payment was not completed\. You can try again\./)).toBeInTheDocument();
    await waitFor(() => expect(api.billingRefreshDonation).toHaveBeenCalledWith("donation-1"));

    await act(async () => lastOpening().options.modal!.ondismiss!());
    await waitFor(() => expect(donateButton()).toBeEnabled());
    expect(api.billingCancelDonation).not.toHaveBeenCalled(); // a failure is not a cancellation
    expect(screen.queryByText(/Thank you/)).not.toBeInTheDocument();

    mockOf(api.billingInitiateDonation).mockResolvedValue(donation({ status: "failed", hasOrder: true }));
    await user.click(donateButton());
    await waitFor(() => expect(openings).toHaveLength(2));
    // Same idempotency key => the backend returns the same donation; the same order is reused.
    const [first, second] = mockOf(api.billingInitiateDonation).mock.calls;
    expect(second![1]).toBe(first![1]);
    expect(api.billingCheckoutDonation).toHaveBeenCalledTimes(2);
  });

  it("asks the backend to cancel when the donor dismisses Checkout, and says so", async () => {
    const api = makeApi();
    const { user } = await openDonate(api);
    await user.click(donateButton());
    await waitFor(() => expect(openings).toHaveLength(1));
    await act(async () => lastOpening().options.modal!.ondismiss!());
    expect(await screen.findByText(/Payment cancelled\. No payment was taken\./)).toBeInTheDocument();
    expect(api.billingCancelDonation).toHaveBeenCalledWith("donation-1");
    expect(screen.queryByText(/Thank you/)).not.toBeInTheDocument();
    await waitFor(() => expect(donateButton()).toBeEnabled());
  });

  it("shows the backend's verdict, not 'cancelled', if the donor in fact paid before closing", async () => {
    const api = makeApi({ billingCancelDonation: vi.fn().mockResolvedValue(paid()) });
    const { user } = await openDonate(api);
    await user.click(donateButton());
    await waitFor(() => expect(openings).toHaveLength(1));
    await act(async () => lastOpening().options.modal!.ondismiss!());
    expect(await screen.findByText(/Your \$5\.00 donation is confirmed/)).toBeInTheDocument();
    expect(screen.queryByText(/Payment cancelled/)).not.toBeInTheDocument();
  });

  it("does not fire a stale dismiss after a payment was reported", async () => {
    const api = makeApi();
    const { user } = await openDonate(api);
    await user.click(donateButton());
    await waitFor(() => expect(openings).toHaveLength(1));
    const { options } = lastOpening();
    act(() => options.handler(CHECKOUT_RESULT));
    await act(async () => options.modal!.ondismiss!());
    expect(api.billingCancelDonation).not.toHaveBeenCalled();
    expect(await screen.findByText(/Your \$5\.00 donation is confirmed/)).toBeInTheDocument();
  });

  it("prevents double submission while the donation is being created", async () => {
    const created = deferred<BillingDonationDTO>();
    const api = makeApi({ billingInitiateDonation: vi.fn().mockReturnValue(created.promise) });
    const { user } = await openDonate(api);
    const form = donateButton().closest("form")!;
    fireEvent.submit(form);
    fireEvent.submit(form);
    fireEvent.submit(form);
    expect(api.billingInitiateDonation).toHaveBeenCalledTimes(1);
    expect(await screen.findByText("Opening secure checkout…")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Opening secure checkout…" })).toBeDisabled();
    await act(async () => created.resolve(donation()));
    await waitFor(() => expect(openings).toHaveLength(1));
    expect(api.billingCheckoutDonation).toHaveBeenCalledTimes(1);
    fireEvent.submit(form); // Checkout is open: still locked
    expect(api.billingInitiateDonation).toHaveBeenCalledTimes(1);
  });

  it("does not open Checkout for a donation the backend says is already decided", async () => {
    const api = makeApi({ billingInitiateDonation: vi.fn().mockResolvedValue(paid()) });
    const { user } = await openDonate(api);
    await user.click(donateButton());
    expect(await screen.findByText(/Your \$5\.00 donation is confirmed/)).toBeInTheDocument();
    expect(api.billingCheckoutDonation).not.toHaveBeenCalled();
    expect(openings).toHaveLength(0);
  });

  it("reuses the idempotency key for the same amount and renews it for a different one", async () => {
    const api = makeApi({ billingCheckoutDonation: vi.fn().mockRejectedValue(httpError(502)) });
    const { user } = await openDonate(api);
    await user.click(donateButton());
    await waitFor(() => expect(api.billingInitiateDonation).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(donateButton()).toBeEnabled());
    await user.click(donateButton());
    await waitFor(() => expect(api.billingInitiateDonation).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(donateButton()).toBeEnabled());
    await user.click(screen.getByRole("radio", { name: "$10" }));
    await user.click(screen.getByRole("button", { name: "Donate $10.00" }));
    await waitFor(() => expect(api.billingInitiateDonation).toHaveBeenCalledTimes(3));
    const [a, b, c] = mockOf(api.billingInitiateDonation).mock.calls;
    expect(b![1]).toBe(a![1]);
    expect(c![0]).toBe(10);
    expect(c![1]).not.toBe(a![1]);
  });
});

describe("why starting a donation can fail", () => {
  async function failWith(failure: unknown, over: Partial<Api> = {}) {
    const api = makeApi({ billingCheckoutDonation: vi.fn().mockRejectedValue(failure), ...over });
    const { user } = await openDonate(api);
    await user.click(donateButton());
    return api;
  }

  it("503 DONATIONS_NOT_CONFIGURED: unavailable, config re-read, nothing opened", async () => {
    const api = await failWith(httpError(503, "DONATIONS_NOT_CONFIGURED"));
    expect(await screen.findByText("Online donations are temporarily unavailable.")).toBeInTheDocument();
    await waitFor(() => expect(mockOf(api.billingDonationConfig).mock.calls.length).toBeGreaterThan(1));
    expect(openings).toHaveLength(0);
  });

  it("503 DONATION_PROVIDER_UNAVAILABLE: says the provider is not responding", async () => {
    await failWith(httpError(503, "DONATION_PROVIDER_UNAVAILABLE"));
    expect(await screen.findByText(/payment provider is not responding/)).toBeInTheDocument();
    expect(openings).toHaveLength(0);
  });

  it("409 DONATION_IN_PROGRESS: says another donation is open, not that this one cannot be paid", async () => {
    await failWith(httpError(409, "DONATION_IN_PROGRESS"));
    expect(await screen.findByText(/already have a donation in progress/)).toBeInTheDocument();
    expect(screen.queryByText(/can no longer be paid/)).not.toBeInTheDocument();
  });

  it("409 DONATION_NOT_PAYABLE: tells the donor and starts a NEW donation next time", async () => {
    const api = await failWith(httpError(409, "DONATION_NOT_PAYABLE"));
    expect(await screen.findByText(/can no longer be paid/)).toBeInTheDocument();
    await waitFor(() => expect(donateButton()).toBeEnabled());
    await userEvent.click(donateButton());
    await waitFor(() => expect(api.billingInitiateDonation).toHaveBeenCalledTimes(2));
    const [a, b] = mockOf(api.billingInitiateDonation).mock.calls;
    expect(b![1]).not.toBe(a![1]);
  });

  it("a rate-limited create (429) says so", async () => {
    const api = makeApi({ billingInitiateDonation: vi.fn().mockRejectedValue(httpError(429)) });
    const { user } = await openDonate(api);
    await user.click(donateButton());
    expect(await screen.findByText(/started several donations recently/)).toBeInTheDocument();
  });

  it("shows the server's own words for an unexpected 422 on an in-range amount", async () => {
    const api = makeApi({
      billingDonationConfig: vi.fn().mockResolvedValue({ ...CONFIG, maxUsd: 100000 }),
      billingInitiateDonation: vi.fn().mockRejectedValue(httpError(422)),
    });
    const { user } = await openDonate(api);
    await user.click(screen.getByRole("radio", { name: "Custom" }));
    await user.type(screen.getByLabelText("Custom donation amount in USD"), "50000");
    await user.click(screen.getByRole("button", { name: "Donate $50,000.00" }));
    expect(await screen.findByText(/Could not start your donation/)).toBeInTheDocument();
  });

  it("shows a clear message and allows a retry when checkout.js cannot be loaded", async () => {
    delete (window as unknown as { Razorpay?: unknown }).Razorpay;
    const api = makeApi();
    const { user } = await openDonate(api);
    await user.click(donateButton());
    await waitFor(() => expect(document.querySelector('script[src="https://checkout.razorpay.com/v1/checkout.js"]')).not.toBeNull());
    act(() => {
      document.querySelector('script[src="https://checkout.razorpay.com/v1/checkout.js"]')!.dispatchEvent(new Event("error"));
    });
    expect(await screen.findByText(/secure payment window couldn't be loaded/)).toBeInTheDocument();
    expect(openings).toHaveLength(0);
    await waitFor(() => expect(donateButton()).toBeEnabled());
    // the failed tag is removed, so a retry injects a fresh one and can succeed
    expect(document.querySelector('script[src="https://checkout.razorpay.com/v1/checkout.js"]')).toBeNull();
  });

  it("loads checkout.js only when a donor starts a payment, never on render", async () => {
    delete (window as unknown as { Razorpay?: unknown }).Razorpay;
    await openDonate();
    expect(document.querySelector('script[src*="checkout.razorpay.com"]')).toBeNull();
  });
});

describe("donation history and receipts", () => {
  it("shows a readable label for all eight statuses, with the transaction reference", async () => {
    const statuses = ["pending", "processing", "completed", "failed", "cancelled", "partially_refunded", "refunded", "disputed"] as const;
    const rows = statuses.map((status, i) =>
      donation({ id: `d-${i}`, status, transactionReference: status === "completed" ? "pay_REAL000001" : null }),
    );
    const api = makeApi({ billingListDonations: vi.fn().mockResolvedValue(rows) });
    await openDonate(api);
    const list = await screen.findByRole("list");
    const labels = ["Pending", "Processing", "Successful", "Failed", "Cancelled", "Partially refunded", "Refunded", "Disputed"];
    for (const label of labels) expect(within(list).getByText(label)).toBeInTheDocument();
    expect(within(list).getByText("pay_REAL000001")).toBeInTheDocument();
  });

  it("offers a receipt only for paid donations, and downloads it from the backend's record", async () => {
    const createObjectURL = vi.fn(() => "blob:receipt");
    const revokeObjectURL = vi.fn();
    Object.assign(URL, { createObjectURL, revokeObjectURL });
    const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => undefined);
    const rows = [
      paid({ id: "d-paid" }),
      donation({ id: "d-pending", status: "pending" }),
      donation({ id: "d-failed", status: "failed" }),
    ];
    const api = makeApi({ billingListDonations: vi.fn().mockResolvedValue(rows) });
    const { user } = await openDonate(api);
    const buttons = await screen.findAllByRole("button", { name: "Download receipt" });
    expect(buttons).toHaveLength(1);
    await user.click(buttons[0]!);
    await waitFor(() => expect(api.billingDonationReceipt).toHaveBeenCalledWith("d-paid"));
    await waitFor(() => expect(click).toHaveBeenCalledTimes(1));
    expect(createObjectURL).toHaveBeenCalledTimes(1);
  });

  it("says so when a receipt cannot be downloaded", async () => {
    const api = makeApi({
      billingListDonations: vi.fn().mockResolvedValue([paid()]),
      billingDonationReceipt: vi.fn().mockRejectedValue(httpError(409, "RECEIPT_NOT_AVAILABLE")),
    });
    const { user } = await openDonate(api);
    await user.click(await screen.findByRole("button", { name: "Download receipt" }));
    expect(await screen.findAllByText(/receipt couldn't be downloaded/)).not.toHaveLength(0);
  });

  it("lets the donor re-check a processing donation, then refreshes the list", async () => {
    const list = vi.fn().mockResolvedValueOnce([donation({ status: "processing", hasOrder: true })]).mockResolvedValue([paid()]);
    const api = makeApi({ billingListDonations: list, billingRefreshDonation: vi.fn().mockResolvedValue(paid()) });
    const { user } = await openDonate(api);
    await user.click(await screen.findByRole("button", { name: "Check status" }));
    await waitFor(() => expect(api.billingRefreshDonation).toHaveBeenCalledWith("donation-1"));
    expect(await screen.findByText("Successful")).toBeInTheDocument();
  });

  it("shows an empty history, and an error rather than an empty list when it cannot load", async () => {
    await openDonate();
    expect(await screen.findByText("You haven't made any donations yet.")).toBeInTheDocument();
  });

  it("shows an error, not an empty list, when the history cannot be loaded", async () => {
    await openDonate(makeApi({ billingListDonations: vi.fn().mockRejectedValue(httpError(500)) }));
    expect(await screen.findByText("Could not load your donation history.")).toBeInTheDocument();
    expect(screen.queryByText("You haven't made any donations yet.")).not.toBeInTheDocument();
  });
});

describe("support request submissions", () => {
  it("sends an on-prem request through the dedicated support endpoint", async () => {
    const api = makeApi();
    const { user } = renderSupport(api);
    await openPanel(user, /Request On-Prem Deployment/);
    await user.type(screen.getByLabelText(/Organization name/), "Example Company");
    await user.type(screen.getByLabelText(/Work email/), "it@example.com");
    await user.type(screen.getByLabelText(/Contact person's name/), "Alex Morgan");
    await user.type(screen.getByLabelText(/Infrastructure and technical requirements/), "Private Kubernetes cluster");
    await user.click(screen.getByRole("button", { name: "Submit request" }));

    await waitFor(() => expect(api.submitSupportRequest).toHaveBeenCalledOnce());
    expect(api.submitSupportRequest).toHaveBeenCalledWith(
      expect.stringContaining("Private Kubernetes cluster"),
    );
    expect(await screen.findByText(/queued for email delivery/)).toBeInTheDocument();
  });

  it("reports success on any backend acceptance, independent of delivery-path bookkeeping", async () => {
    // The backend's acceptance into the transactional pipeline is success —
    // the Support submission no longer inspects deliveredInApp/queuedExternal
    // (that bookkeeping belongs to general Mail compose, not this endpoint).
    const api = makeApi({
      submitSupportRequest: vi.fn().mockResolvedValue({ message: "Your support request has been submitted." }),
    });
    const { user } = renderSupport(api);
    await openPanel(user, /Customizable Support/);
    await user.type(screen.getByLabelText(/Organization name/), "Example Company");
    await user.type(screen.getByLabelText(/Work email/), "dev@example.com");
    await user.type(screen.getByLabelText(/Contact person's name/), "Alex Morgan");
    await user.selectOptions(screen.getByLabelText(/Request type/), "Other");
    await user.type(screen.getByLabelText(/^Subject/), "Support request");
    await user.type(screen.getByLabelText(/Detailed requirements/), "Please review this request.");
    await user.click(screen.getByRole("button", { name: "Submit request" }));

    expect(await screen.findByText(/queued for email delivery/)).toBeInTheDocument();
  });

  it("shows a clear error and allows retry on an HTTP failure from the support endpoint", async () => {
    const api = makeApi({
      submitSupportRequest: vi.fn().mockRejectedValue(new Error("429: too many requests")),
    });
    const { user } = renderSupport(api);
    await openPanel(user, /Customizable Support/);
    await user.type(screen.getByLabelText(/Organization name/), "Example Company");
    await user.type(screen.getByLabelText(/Work email/), "dev@example.com");
    await user.type(screen.getByLabelText(/Contact person's name/), "Alex Morgan");
    await user.selectOptions(screen.getByLabelText(/Request type/), "Other");
    await user.type(screen.getByLabelText(/^Subject/), "Support request");
    await user.type(screen.getByLabelText(/Detailed requirements/), "Please review this request.");
    await user.click(screen.getByRole("button", { name: "Submit request" }));

    expect(await screen.findByText(/too many requests/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Retry submission" })).toBeInTheDocument();
  });

  it("fails safely when the support endpoint returns a malformed response", async () => {
    const api = makeApi({
      submitSupportRequest: vi.fn().mockRejectedValue(new Error("response validation failed")),
    });
    const { user } = renderSupport(api);
    await openPanel(user, /Customizable Support/);
    await user.type(screen.getByLabelText(/Organization name/), "Example Company");
    await user.type(screen.getByLabelText(/Work email/), "dev@example.com");
    await user.type(screen.getByLabelText(/Contact person's name/), "Alex Morgan");
    await user.selectOptions(screen.getByLabelText(/Request type/), "Other");
    await user.type(screen.getByLabelText(/^Subject/), "Support request");
    await user.type(screen.getByLabelText(/Detailed requirements/), "Please review this request.");
    await user.click(screen.getByRole("button", { name: "Submit request" }));

    expect(await screen.findByText(/response validation failed/)).toBeInTheDocument();
    expect(screen.queryByText(/queued for email delivery/)).not.toBeInTheDocument();
  });

  it("prevents duplicate request submissions while the support request is in flight", async () => {
    let resolveSend!: (value: { message: string }) => void;
    const submitSupportRequest = vi.fn().mockImplementation(() => new Promise((resolve) => {
      resolveSend = resolve;
    }));
    const api = makeApi({ submitSupportRequest });
    const { user } = renderSupport(api);
    await openPanel(user, /Request On-Prem Deployment/);
    await user.type(screen.getByLabelText(/Organization name/), "Example Company");
    await user.type(screen.getByLabelText(/Work email/), "it@example.com");
    await user.type(screen.getByLabelText(/Contact person's name/), "Alex Morgan");
    await user.type(screen.getByLabelText(/Infrastructure and technical requirements/), "Private infrastructure");
    await user.click(screen.getByRole("button", { name: "Submit request" }));
    await waitFor(() => expect(submitSupportRequest).toHaveBeenCalledOnce());
    const form = screen.getByRole("button", { name: "Submitting…" }).closest("form");
    if (!form) throw new Error("On-prem request form was not found.");
    fireEvent.submit(form);
    expect(submitSupportRequest).toHaveBeenCalledOnce();

    await act(async () => {
      resolveSend({ message: "Your support request has been submitted." });
    });
    expect(await screen.findByText(/queued for email delivery/)).toBeInTheDocument();
  });

  it("retains a failed customization request and allows a retry that resubmits", async () => {
    const submitSupportRequest = vi.fn()
      .mockRejectedValueOnce(new Error("Email service unavailable"))
      .mockResolvedValueOnce({ message: "Your support request has been submitted." });
    const api = makeApi({ submitSupportRequest });
    const { user } = renderSupport(api);
    await openPanel(user, /Customizable Support/);
    await user.type(screen.getByLabelText(/Organization name/), "Example Company");
    await user.type(screen.getByLabelText(/Work email/), "dev@example.com");
    await user.type(screen.getByLabelText(/Contact person's name/), "Alex Morgan");
    await user.selectOptions(screen.getByLabelText(/Request type/), "Integration");
    await user.type(screen.getByLabelText(/^Subject/), "Connect our CRM");
    await user.type(screen.getByLabelText(/Detailed requirements/), "Sync CRM records on updates.");
    await user.click(screen.getByRole("button", { name: "Submit request" }));

    expect(await screen.findByText(/Email service unavailable/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Retry submission" }));
    await waitFor(() => expect(submitSupportRequest).toHaveBeenCalledTimes(2));
    expect(await screen.findByText(/queued for email delivery/)).toBeInTheDocument();
  });
});

describe("support cards follow the active language", () => {
  afterEach(async () => {
    await i18n.changeLanguage("en");
  });

  it("re-translates an already-open donation panel and form the instant the language changes", async () => {
    const { user } = renderSupport();
    await openPanel(user, /Donate to BlissWork/);
    expect(screen.getByText("Choose a donation amount (USD)")).toBeInTheDocument();
    expect(screen.getByText("Custom")).toBeInTheDocument();

    await ensureLocaleLoaded(i18n, "fr");
    await act(async () => {
      await i18n.changeLanguage("fr");
    });

    expect(screen.getByRole("heading", { name: "Faire un don à BlissWork" })).toBeInTheDocument();
    expect(screen.getByText("Choisissez un montant de don (USD)")).toBeInTheDocument();
    expect(screen.getByText("Personnalisé")).toBeInTheDocument();
    expect(screen.queryByText("Choose a donation amount (USD)")).not.toBeInTheDocument();
  });

  it("re-translates validation messages for an open on-prem form without losing entered values", async () => {
    const { user } = renderSupport();
    await openPanel(user, /Request On-Prem Deployment/);
    await user.click(screen.getByRole("button", { name: "Submit request" }));
    expect(await screen.findByText("Organization name is required.")).toBeInTheDocument();

    await ensureLocaleLoaded(i18n, "de");
    await act(async () => {
      await i18n.changeLanguage("de");
    });

    expect(screen.getByText("Der Name der Organisation ist erforderlich.")).toBeInTheDocument();
    expect(screen.queryByText("Organization name is required.")).not.toBeInTheDocument();
  });
});
