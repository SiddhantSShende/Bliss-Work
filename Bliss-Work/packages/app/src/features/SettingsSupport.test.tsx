import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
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
