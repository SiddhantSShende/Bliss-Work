import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { BillingDonationDTO } from "@taskboard/shared";
import {
  isValidWorkEmail,
  parseDonationAmount,
  SettingsSupport,
  validateCustomizationRequest,
  validateOnPremRequest,
} from "./SettingsSupport";

const checkout = vi.hoisted(() => ({ open: vi.fn() }));
vi.mock("../lib/razorpayCheckout", () => ({ openRazorpayCheckout: checkout.open }));

const pendingDonation: BillingDonationDTO = {
  id: "donation-1",
  amountUsd: "5.00",
  amountInrPaise: 45_000,
  status: "pending",
  gatewayOrderId: "order-1",
  razorpayKeyId: "rzp_test_key",
  gatewayEnabled: true,
};

const completedDonation: BillingDonationDTO = { ...pendingDonation, status: "completed" };

function makeApi(
  overrides: Partial<Parameters<typeof SettingsSupport>[0]["api"]> = {},
): Parameters<typeof SettingsSupport>[0]["api"] {
  return {
    billingInitiateDonation: vi.fn().mockResolvedValue(pendingDonation),
    billingGetDonation: vi.fn().mockResolvedValue(pendingDonation),
    billingConfirmDonation: vi.fn().mockResolvedValue(completedDonation),
    createMailDraft: vi.fn().mockResolvedValue({ mailId: "draft-1" }),
    sendMail: vi.fn().mockResolvedValue({
      mailId: "draft-1",
      sentAt: "2026-10-26T09:00:00Z",
      deliveredInApp: 0,
      queuedExternal: 1,
    }),
    ...overrides,
  };
}

function renderSupport(api = makeApi(), billingConfigured = true) {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  render(
    <QueryClientProvider client={queryClient}>
      <SettingsSupport api={api} billingConfigured={billingConfigured} />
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
    })).toContain("Organization name");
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
    })).toContain("positive whole number");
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
    })).toContain("Choose a request type");
  });
});

describe("donation and request submissions", () => {
  beforeEach(() => {
    checkout.open.mockReset().mockResolvedValue(undefined);
  });

  it("submits a USD donation through the existing billing checkout and confirms it", async () => {
    const api = makeApi();
    const { user } = renderSupport(api);
    await openPanel(user, /Donate to BlissWork/);
    await user.click(screen.getByRole("radio", { name: "$5" }));
    await user.click(screen.getByRole("button", { name: "Donate $5.00" }));

    await waitFor(() => expect(api.billingInitiateDonation).toHaveBeenCalledWith(5, expect.any(String)));
    expect(checkout.open).toHaveBeenCalledWith(expect.objectContaining({
      key: "rzp_test_key",
      order_id: "order-1",
      amount: 45_000,
      currency: "INR",
    }));

    const checkoutCall = checkout.open.mock.calls[0];
    if (!checkoutCall) throw new Error("Razorpay checkout was not opened.");
    const options = checkoutCall[0] as {
      handler: (response: { razorpay_order_id: string; razorpay_payment_id: string; razorpay_signature: string }) => void;
    };
    await act(async () => {
      options.handler({
        razorpay_order_id: "order-1",
        razorpay_payment_id: "payment-1",
        razorpay_signature: "signature",
      });
    });
    await waitFor(() => expect(api.billingConfirmDonation).toHaveBeenCalledWith("donation-1", {
      razorpayOrderId: "order-1",
      razorpayPaymentId: "payment-1",
      razorpaySignature: "signature",
    }));
    expect(await screen.findByText(/donation is confirmed/)).toBeInTheDocument();
  });

  it("offers exactly the suggested USD amounts and Custom to every settings user", async () => {
    const { user } = renderSupport(makeApi());
    await openPanel(user, /Donate to BlissWork/);
    for (const amount of ["$1", "$5", "$10", "$25", "Custom"]) {
      expect(screen.getByRole("radio", { name: amount })).toBeInTheDocument();
    }
  });

  it("shows a payment failure without starting another payment", async () => {
    const api = makeApi({
      billingInitiateDonation: vi.fn().mockRejectedValue(new Error("gateway unavailable")),
    });
    const { user } = renderSupport(api);
    await openPanel(user, /Donate to BlissWork/);
    await user.click(screen.getByRole("button", { name: "Donate $1.00" }));
    expect(await screen.findByText(/gateway unavailable/)).toBeInTheDocument();
    expect(checkout.open).not.toHaveBeenCalled();
  });

  it("sends an on-prem request through the existing email queue", async () => {
    const api = makeApi();
    const { user } = renderSupport(api);
    await openPanel(user, /Request On-Prem Deployment/);
    await user.type(screen.getByLabelText(/Organization name/), "Example Company");
    await user.type(screen.getByLabelText(/Work email/), "it@example.com");
    await user.type(screen.getByLabelText(/Contact person's name/), "Alex Morgan");
    await user.type(screen.getByLabelText(/Infrastructure and technical requirements/), "Private Kubernetes cluster");
    await user.click(screen.getByRole("button", { name: "Submit request" }));

    await waitFor(() => expect(api.sendMail).toHaveBeenCalledOnce());
    expect(api.sendMail).toHaveBeenCalledWith(
      "draft-1",
      expect.objectContaining({
        to: ["siddhant.shende@consultrnr.com"],
        subject: "BlissWork on-prem deployment request",
        bodyText: expect.stringContaining("Private Kubernetes cluster"),
      }),
      "draft-1",
    );
    expect(await screen.findByText(/queued for email delivery/)).toBeInTheDocument();
  });

  it("does not report success when the mail API did not queue external delivery", async () => {
    const api = makeApi({
      sendMail: vi.fn().mockResolvedValue({
        mailId: "draft-1",
        sentAt: "2026-10-26T09:00:00Z",
        deliveredInApp: 1,
        queuedExternal: 0,
      }),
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

    expect(await screen.findByText(/support email was not queued/)).toBeInTheDocument();
    expect(screen.queryByText(/queued for email delivery/)).not.toBeInTheDocument();
  });

  it("prevents duplicate request submissions while the email request is in flight", async () => {
    let resolveSend!: (value: {
      mailId: string;
      sentAt: string;
      deliveredInApp: number;
      queuedExternal: number;
    }) => void;
    const sendMail = vi.fn().mockImplementation(() => new Promise((resolve) => {
      resolveSend = resolve;
    }));
    const api = makeApi({ sendMail });
    const { user } = renderSupport(api);
    await openPanel(user, /Request On-Prem Deployment/);
    await user.type(screen.getByLabelText(/Organization name/), "Example Company");
    await user.type(screen.getByLabelText(/Work email/), "it@example.com");
    await user.type(screen.getByLabelText(/Contact person's name/), "Alex Morgan");
    await user.type(screen.getByLabelText(/Infrastructure and technical requirements/), "Private infrastructure");
    await user.click(screen.getByRole("button", { name: "Submit request" }));
    await waitFor(() => expect(sendMail).toHaveBeenCalledOnce());
    const form = screen.getByRole("button", { name: "Submitting…" }).closest("form");
    if (!form) throw new Error("On-prem request form was not found.");
    fireEvent.submit(form);
    expect(sendMail).toHaveBeenCalledOnce();

    await act(async () => {
      resolveSend({
        mailId: "draft-1",
        sentAt: "2026-10-26T09:00:00Z",
        deliveredInApp: 0,
        queuedExternal: 1,
      });
    });
    expect(await screen.findByText(/queued for email delivery/)).toBeInTheDocument();
  });

  it("retains a failed customization request and retries with the same idempotency key", async () => {
    const sendMail = vi.fn()
      .mockRejectedValueOnce(new Error("Email service unavailable"))
      .mockResolvedValueOnce({
        mailId: "draft-1",
        sentAt: "2026-10-26T09:00:00Z",
        deliveredInApp: 0,
        queuedExternal: 1,
      });
    const api = makeApi({ sendMail });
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
    await waitFor(() => expect(sendMail).toHaveBeenCalledTimes(2));
    const firstKey = sendMail.mock.calls[0]?.[2];
    const retryKey = sendMail.mock.calls[1]?.[2];
    expect(firstKey).toBeDefined();
    expect(retryKey).toBe(firstKey);
    expect(await screen.findByText(/queued for email delivery/)).toBeInTheDocument();
  });
});
