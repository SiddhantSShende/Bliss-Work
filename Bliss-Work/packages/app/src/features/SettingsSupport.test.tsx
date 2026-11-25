import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { BillingDonationDTO } from "@taskboard/shared";
import i18n from "../i18n";
import { ensureLocaleLoaded } from "../i18n/catalogs";
import {
  isValidWorkEmail,
  parseDonationAmount,
  SettingsSupport,
  validateCustomizationRequest,
  validateOnPremRequest,
} from "./SettingsSupport";

const AEIV = "https://aeivinternational.com";
const HANDOVER_URL = `${AEIV}/billing/blisswork/donate?session=v1.payload.signature`;
const openHandover = vi.fn();

const freshPending = () => new Date(Date.now() - 60_000).toISOString();
const pendingDonation: BillingDonationDTO = {
  id: "donation-1",
  status: "pending",
  amountUsd: "5.00",
  amountMinor: 500,
  currency: "USD",
  amountRefundedMinor: 0,
  aeivReference: null,
  transactionReference: null,
  createdAt: new Date().toISOString(),
  completedAt: null,
  updatedAt: new Date().toISOString(),
  provider: "aeiv",
};

const completedDonation: BillingDonationDTO = {
  ...pendingDonation,
  status: "completed",
  aeivReference: "ord_AEIV1",
  transactionReference: "pay_REAL1",
  completedAt: "2026-11-23T10:01:00+00:00",
};

function makeApi(
  overrides: Partial<Parameters<typeof SettingsSupport>[0]["api"]> = {},
): Parameters<typeof SettingsSupport>[0]["api"] {
  return {
    billingInitiateDonation: vi.fn().mockResolvedValue(pendingDonation),
    billingGetDonation: vi.fn().mockResolvedValue(pendingDonation),
    billingListDonations: vi.fn().mockResolvedValue([]),
    billingDonationLimits: vi.fn().mockResolvedValue({ currency: "USD", minUsd: 1, maxUsd: 5000 }),
    donationAvailability: vi.fn().mockResolvedValue({ available: true }),
    donationHandover: vi.fn().mockResolvedValue({ url: HANDOVER_URL, origin: AEIV, expiresIn: 600 }),
    submitSupportRequest: vi.fn().mockResolvedValue({ message: "Your support request has been submitted." }),
    ...overrides,
  };
}

function renderSupport(api = makeApi(), billingConfigured = true) {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  render(
    <QueryClientProvider client={queryClient}>
      <SettingsSupport api={api} billingConfigured={billingConfigured} config={{ openBillingHandover: openHandover }} />
    </QueryClientProvider>,
  );
  return { api, user: userEvent.setup() };
}

async function openPanel(user: ReturnType<typeof userEvent.setup>, name: RegExp) {
  await user.click(screen.getByRole("button", { name }));
}

describe("donation amount validation", () => {
  it.each(["1", "5", "10", "25", "1.25", "1000000"])("accepts USD %s", (amount) => {
    expect(parseDonationAmount(amount)).toBe(Number(amount));
  });

  it.each(["", "0", "-1", "0.99", "1.001", "1e3", "1000001", "NaN"])("rejects unsupported USD %s", (amount) => {
    expect(parseDonationAmount(amount)).toBeNull();
  });

  it("applies the server's configured maximum when it is known", () => {
    expect(parseDonationAmount("5000", 5000)).toBe(5000);
    expect(parseDonationAmount("5000.01", 5000)).toBeNull();
    expect(parseDonationAmount("1", 5000)).toBe(1);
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


describe("donation and request submissions", () => {
  beforeEach(() => {
    openHandover.mockReset();
  });

  it("creates a pending donation, then hands the donor to AEIV's hosted checkout -- and shows NO success", async () => {
    const api = makeApi();
    const { user } = renderSupport(api);
    await openPanel(user, /Donate to BlissWork/);
    await user.click(screen.getByRole("radio", { name: "$5" }));
    await user.click(screen.getByRole("button", { name: "Donate $5.00" }));

    await waitFor(() => expect(api.billingInitiateDonation).toHaveBeenCalledWith(5, expect.any(String)));
    // Only the amount and the idempotency key are sent: no donor details, nothing about a gateway.
    expect((api.billingInitiateDonation as ReturnType<typeof vi.fn>).mock.calls[0]).toHaveLength(2);
    // The browser names the donation; it never supplies an amount for the signed token.
    await waitFor(() => expect(api.donationHandover).toHaveBeenCalledWith("donation-1"));
    expect(openHandover).toHaveBeenCalledWith(HANDOVER_URL);
    expect(await screen.findByText(/Waiting for payment confirmation/)).toBeInTheDocument();
    expect(screen.queryByText(/donation is confirmed/)).not.toBeInTheDocument();
    expect(screen.queryByText("Thank you.")).not.toBeInTheDocument();
  });

  it("never loads Razorpay or opens a payment window of its own", async () => {
    const { user } = renderSupport();
    await openPanel(user, /Donate to BlissWork/);
    await user.click(screen.getByRole("button", { name: "Donate $1.00" }));
    await waitFor(() => expect(openHandover).toHaveBeenCalled());
    expect((globalThis as { Razorpay?: unknown }).Razorpay).toBeUndefined();
    expect(document.querySelector('script[src*="razorpay"]')).toBeNull();
    expect(document.querySelector('iframe[src*="razorpay"]')).toBeNull();
  });

  it("refuses a hand-over URL that is not on AEIV's origin, even though our own server returned it", async () => {
    const api = makeApi({
      donationHandover: vi.fn().mockResolvedValue({ url: "https://evil.example/donate?session=x", origin: AEIV, expiresIn: 600 }),
    });
    const { user } = renderSupport(api);
    await openPanel(user, /Donate to BlissWork/);
    await user.click(screen.getByRole("button", { name: "Donate $1.00" }));
    expect(await screen.findByText(/couldn't open the payment page/)).toBeInTheDocument();
    expect(openHandover).not.toHaveBeenCalled();
  });

  it("explains that donations are USD-only and does not imply UPI, INR or net banking", async () => {
    const { user } = renderSupport();
    await openPanel(user, /Donate to BlissWork/);
    expect(screen.getByText(/US dollars \(USD\)/)).toBeInTheDocument();
    expect(screen.getByText(/UPI and net banking are not offered/)).toBeInTheDocument();
    expect(screen.queryByText(/INR|rupee|₹/i)).not.toBeInTheDocument();
  });

  it("offers exactly the suggested USD amounts and Custom to every settings user", async () => {
    const { user } = renderSupport();
    await openPanel(user, /Donate to BlissWork/);
    expect(screen.getAllByRole("radio").map((radio) => (radio as HTMLInputElement).value)).toEqual([
      "1", "5", "10", "25", "custom",
    ]);
  });

  it("has no donor name, email or message fields: nothing about the donor is collected here", async () => {
    const { user } = renderSupport();
    await openPanel(user, /Donate to BlissWork/);
    expect(screen.queryByLabelText(/Name \(optional\)|Email \(optional\)|Message \(optional\)/)).not.toBeInTheDocument();
  });

  it("coming back from AEIV lands on 'waiting for confirmation' from the server's record -- never on success", async () => {
    const open = { ...pendingDonation, createdAt: freshPending() };
    const api = makeApi({
      billingListDonations: vi.fn().mockResolvedValue([open]),
      billingGetDonation: vi.fn().mockResolvedValue(open),
    });
    const { user } = renderSupport(api);
    await openPanel(user, /Donate to BlissWork/);
    expect(await screen.findByText(/Waiting for payment confirmation/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Continue to payment" })).toBeInTheDocument();
    expect(screen.queryByText(/donation is confirmed/)).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Donate $1.00" })).toBeDisabled();
  });

  it("an old unfinished donation does not lock the donor out (the server's window has passed)", async () => {
    const stale = { ...pendingDonation, createdAt: "2026-01-01T00:00:00+00:00" };
    const { user } = renderSupport(makeApi({ billingListDonations: vi.fn().mockResolvedValue([stale]) }));
    await openPanel(user, /Donate to BlissWork/);
    await screen.findByRole("region", { name: "Your donations" });
    expect(screen.queryByText(/Waiting for payment confirmation/)).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Donate $1.00" })).toBeEnabled();
  });

  it("'Continue to payment' mints a fresh hand-over for the SAME donation", async () => {
    const open = { ...pendingDonation, createdAt: freshPending() };
    const api = makeApi({ billingListDonations: vi.fn().mockResolvedValue([open]), billingGetDonation: vi.fn().mockResolvedValue(open) });
    const { user } = renderSupport(api);
    await openPanel(user, /Donate to BlissWork/);
    await user.click(await screen.findByRole("button", { name: "Continue to payment" }));
    await waitFor(() => expect(api.donationHandover).toHaveBeenCalledWith("donation-1"));
    await user.click(screen.getByRole("button", { name: "Continue to payment" }));
    await waitFor(() => expect(api.donationHandover).toHaveBeenCalledTimes(2));
    expect(api.billingInitiateDonation).not.toHaveBeenCalled();
    expect(openHandover).toHaveBeenCalledTimes(2);
  });

  it("shows the thank-you and receipt only once the server reports the donation completed", async () => {
    const open = { ...pendingDonation, createdAt: freshPending() };
    const get = vi.fn().mockResolvedValueOnce(open).mockResolvedValue(completedDonation);
    const api = makeApi({ billingListDonations: vi.fn().mockResolvedValue([open]), billingGetDonation: get });
    const { user } = renderSupport(api);
    await openPanel(user, /Donate to BlissWork/);
    expect(await screen.findByText(/Waiting for payment confirmation/)).toBeInTheDocument();
    expect(screen.queryByText(/donation is confirmed/)).not.toBeInTheDocument();
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 4100)); // the 4 s status poll
    });
    expect(await screen.findByText(/donation is confirmed/)).toBeInTheDocument();
    const receipt = screen.getByText("Reference").closest("dl") as HTMLElement;
    expect(within(receipt).getByText("$5.00")).toBeInTheDocument();
    expect(within(receipt).getByText("Completed")).toBeInTheDocument();
    expect(within(receipt).getByText("pay_REAL1")).toBeInTheDocument();
  }, 15_000);

  it.each([
    ["partially_refunded", "Partially refunded", 200],
    ["refunded", "Refunded", 500],
    ["disputed", "Disputed", 0],
  ] as const)("shows a %s donation's authoritative state, not a thank-you", async (status, label, refunded) => {
    const final = { ...completedDonation, status, amountRefundedMinor: refunded };
    const open = { ...pendingDonation, createdAt: freshPending() };
    const api = makeApi({
      billingListDonations: vi.fn().mockResolvedValue([open]),
      billingGetDonation: vi.fn().mockResolvedValue(final),
    });
    const { user } = renderSupport(api);
    await openPanel(user, /Donate to BlissWork/);
    const receipt = (await screen.findByText("Reference")).closest("dl") as HTMLElement;
    expect(within(receipt).getByText(label)).toBeInTheDocument();
    if (refunded > 0) expect(within(receipt).getAllByText(`$${(refunded / 100).toFixed(2)}`).length).toBeGreaterThan(0);
    expect(screen.queryByText(/donation is confirmed/)).not.toBeInTheDocument();
  });

  it("reuses the idempotency key when the same donation is retried, and renews it when it changes", async () => {
    const initiate = vi.fn()
      .mockRejectedValueOnce(new Error("network down"))
      .mockRejectedValueOnce(new Error("network down"))
      .mockResolvedValue(pendingDonation);
    const { user } = renderSupport(makeApi({ billingInitiateDonation: initiate }));
    await openPanel(user, /Donate to BlissWork/);
    await user.click(screen.getByRole("button", { name: "Donate $1.00" }));
    await screen.findByText(/network down/);
    await user.click(screen.getByRole("button", { name: "Donate $1.00" }));
    await waitFor(() => expect(initiate).toHaveBeenCalledTimes(2));
    expect(initiate.mock.calls[1]?.[1]).toBe(initiate.mock.calls[0]?.[1]);

    await user.click(screen.getByRole("radio", { name: "$10" }));
    await user.click(screen.getByRole("button", { name: "Donate $10.00" }));
    await waitFor(() => expect(initiate).toHaveBeenCalledTimes(3));
    expect(initiate.mock.calls[2]?.[1]).not.toBe(initiate.mock.calls[0]?.[1]);
  });

  it("enforces the server's maximum with a clear message and never contacts the server for an over-limit amount", async () => {
    const api = makeApi();
    const { user } = renderSupport(api);
    await openPanel(user, /Donate to BlissWork/);
    await user.click(screen.getByRole("radio", { name: "Custom" }));
    await waitFor(() => expect(api.billingDonationLimits).toHaveBeenCalled());
    await user.type(screen.getByLabelText("Custom donation amount in USD"), "5000.01");
    expect(await screen.findByText(/from \$1\.00 to \$5,000/)).toBeInTheDocument();
    expect(screen.queryByText(/temporarily unavailable|not responding/i)).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Donate" })).toBeDisabled();
    expect(api.billingInitiateDonation).not.toHaveBeenCalled();
  });

  it("says donations are unavailable, and creates nothing, when this server cannot reach AEIV", async () => {
    const api = makeApi({ donationAvailability: vi.fn().mockResolvedValue({ available: false }) });
    const { user } = renderSupport(api);
    await openPanel(user, /Donate to BlissWork/);
    expect(await screen.findByText("Online donations are temporarily unavailable.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Donate $1.00" })).toBeDisabled();
    expect(api.billingInitiateDonation).not.toHaveBeenCalled();
  });

  it("makes no donation requests at all when billing is not configured", async () => {
    const api = makeApi();
    const { user } = renderSupport(api, false);
    await openPanel(user, /Donate to BlissWork/);
    expect(api.billingListDonations).not.toHaveBeenCalled();
    expect(api.donationAvailability).not.toHaveBeenCalled();
    expect(api.billingDonationLimits).not.toHaveBeenCalled();
  });

  it("lists the donor's past donations with status and reference", async () => {
    const api = makeApi({
      billingListDonations: vi.fn().mockResolvedValue([
        completedDonation,
        { ...pendingDonation, id: "donation-0", amountMinor: 2500, status: "refunded", aeivReference: "ord_OLD", provider: "razorpay" },
      ]),
    });
    const { user } = renderSupport(api);
    await openPanel(user, /Donate to BlissWork/);
    const history = await screen.findByRole("region", { name: "Your donations" });
    expect(within(history).getByText("$5.00")).toBeInTheDocument();
    expect(within(history).getByText("pay_REAL1")).toBeInTheDocument();
    expect(within(history).getByText("$25.00")).toBeInTheDocument();
    expect(within(history).getByText("Refunded")).toBeInTheDocument();
    expect(within(history).getByText("ord_OLD")).toBeInTheDocument();
  });

  it("shows an empty history", async () => {
    const { user } = renderSupport(makeApi());
    await openPanel(user, /Donate to BlissWork/);
    expect(await screen.findByText("You haven't made any donations yet.")).toBeInTheDocument();
  });

  it("shows an error, not an empty list, when the history cannot be loaded", async () => {
    const { user } = renderSupport(makeApi({ billingListDonations: vi.fn().mockRejectedValue(new Error("boom")) }));
    await openPanel(user, /Donate to BlissWork/);
    expect(await screen.findByText("Could not load your donation history.")).toBeInTheDocument();
    expect(screen.queryByText("You haven't made any donations yet.")).not.toBeInTheDocument();
  });

  it("continues the donation already open on the server instead of showing an error (409)", async () => {
    const open = { ...pendingDonation, createdAt: freshPending() };
    // Started on another device: the history this page loaded first does not show it; the server's 409 does.
    let refused = false;
    const api = makeApi({
      billingInitiateDonation: vi.fn().mockImplementation(async () => {
        refused = true;
        throw Object.assign(new Error("a donation is already in progress"), { status: 409 });
      }),
      billingListDonations: vi.fn().mockImplementation(async () => (refused ? [open] : [])),
      billingGetDonation: vi.fn().mockResolvedValue(open),
    });
    const { user } = renderSupport(api);
    await openPanel(user, /Donate to BlissWork/);
    await screen.findByText("You haven't made any donations yet.");
    await user.click(screen.getByRole("button", { name: "Donate $1.00" }));
    expect(await screen.findByText(/already have a donation in progress/)).toBeInTheDocument();
    expect(await screen.findByRole("button", { name: "Continue to payment" })).toBeInTheDocument();
    expect(screen.queryByText(/Could not start your donation/)).not.toBeInTheDocument();
    expect(openHandover).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "Donate $1.00" })).toBeDisabled();
  });

  it("tells the donor when they have started too many donations (429)", async () => {
    const api = makeApi({
      billingInitiateDonation: vi.fn().mockRejectedValue(Object.assign(new Error("too many donations"), { status: 429 })),
    });
    const { user } = renderSupport(api);
    await openPanel(user, /Donate to BlissWork/);
    await user.click(screen.getByRole("button", { name: "Donate $1.00" }));
    expect(await screen.findByText(/started several donations recently/)).toBeInTheDocument();
    expect(openHandover).not.toHaveBeenCalled();
  });

  it("reports an unavailable hand-over (503) as 'unavailable', and a no-longer-payable donation (409) as such", async () => {
    for (const [status, text] of [[503, /temporarily unavailable/], [409, /can no longer be paid/]] as const) {
      const api = makeApi({ donationHandover: vi.fn().mockRejectedValue(Object.assign(new Error("x"), { status })) });
      const { unmount } = render(
        <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
          <SettingsSupport api={api} billingConfigured config={{ openBillingHandover: openHandover }} />
        </QueryClientProvider>,
      );
      const user = userEvent.setup();
      await openPanel(user, /Donate to BlissWork/);
      await user.click(screen.getByRole("button", { name: "Donate $1.00" }));
      expect(await screen.findByText(text)).toBeInTheDocument();
      expect(openHandover).not.toHaveBeenCalled();
      unmount();
    }
  });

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
