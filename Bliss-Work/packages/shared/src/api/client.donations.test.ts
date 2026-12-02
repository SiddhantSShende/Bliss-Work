/**
 * Donations: BlissWork owns the whole lifecycle. billing-svc creates the donation and its own Razorpay USD order;
 * the donor pays in Razorpay Checkout; the donation settles only when the backend has verified the payment with
 * Razorpay. Nothing in this client carries a gateway credential, an amount for an existing donation, or a way to
 * mark a donation paid. These tests pin the HTTP contract with billing-svc
 * (docs/operations/BLISSWORK_DONATION_IMPLEMENTATION_TRACKER.md).
 */
import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiClient } from "./client";

// The shape of billing-svc's DonationResponse (app/schemas.py): regenerate this if the backend changes it.
const BACKEND_RESPONSE = {
  id: "3f1b8a52-0000-4000-8000-000000000001",
  status: "completed",
  amountUsd: "5.00",
  amountMinor: 500,
  currency: "USD",
  amountRefundedMinor: 0,
  transactionReference: "pay_REAL000001",
  createdAt: "2026-11-23T10:00:00+00:00",
  completedAt: "2026-11-23T10:01:00+00:00",
  updatedAt: "2026-11-23T10:01:00+00:00",
  provider: "razorpay_usd",
  failureReason: null,
  disputeStatus: null,
  receiptAvailable: true,
  hasOrder: true,
};
const ID = BACKEND_RESPONSE.id;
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
const CHECKOUT = {
  donationId: ID,
  orderId: "order_TEST000001",
  keyId: "rzp_test_publishable",
  amountMinor: 500,
  currency: "USD",
  name: "BlissWork",
  description: "Donation to BlissWork",
  prefill: { name: "alex", email: "alex@example.com" },
  status: "processing",
};
const RECEIPT = {
  receiptNumber: "BW-202611-3F1B8A52",
  donationId: ID,
  status: "completed",
  amountMinor: 500,
  amountRefundedMinor: 0,
  currency: "USD",
  paidAt: "2026-11-23T10:01:00+00:00",
  transactionReference: "pay_REAL000001",
  issuer: "BlissWork",
  donor: { name: "alex", email: null },
  organizationName: null,
};

function setup(body: unknown, status = 200) {
  const fetchMock = vi.fn(async (_url: string, _init?: RequestInit) =>
    new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } }));
  vi.stubGlobal("fetch", fetchMock);
  const client = new ApiClient({
    billingBase: "https://x.test/api/billing",
    authBase: "https://x.test/api/auth",
    getToken: async () => "jwt",
  } as never);
  return { client, fetchMock };
}
const call = (fetchMock: ReturnType<typeof setup>["fetchMock"]) => {
  const [url, init] = fetchMock.mock.calls[0]!;
  return { url: String(url), init: (init ?? {}) as RequestInit };
};

afterEach(() => vi.unstubAllGlobals());

describe("donation API: records", () => {
  it("parses the backend's donation response", async () => {
    const { client } = setup(BACKEND_RESPONSE);
    await expect(client.billingGetDonation(ID)).resolves.toMatchObject({
      status: "completed",
      amountMinor: 500,
      transactionReference: "pay_REAL000001",
      receiptAvailable: true,
      hasOrder: true,
    });
  });

  it.each(["pending", "processing", "completed", "failed", "cancelled", "partially_refunded", "refunded", "disputed"])(
    "accepts status %s",
    async (status) => {
      const { client } = setup({ ...BACKEND_RESPONSE, status });
      await expect(client.billingGetDonation(ID)).resolves.toMatchObject({ status });
    },
  );

  it("rejects a response with an unknown status instead of showing it as a success", async () => {
    const { client } = setup({ ...BACKEND_RESPONSE, status: "paid" });
    await expect(client.billingGetDonation(ID)).rejects.toMatchObject({ status: 502 });
  });

  it("degrades safely when an older backend omits the newer fields", async () => {
    const { failureReason: _f, disputeStatus: _d, receiptAvailable: _r, hasOrder: _h, ...old } = BACKEND_RESPONSE;
    const { client } = setup({ ...old, status: "pending" });
    await expect(client.billingGetDonation(ID)).resolves.toMatchObject({ receiptAvailable: false, hasOrder: false });
  });

  it("keeps earlier-provider rows readable as history (provider is free-form)", async () => {
    const { client } = setup({ ...BACKEND_RESPONSE, provider: "aeiv", status: "pending" });
    await expect(client.billingGetDonation(ID)).resolves.toMatchObject({ provider: "aeiv", status: "pending" });
  });

  it("lists the caller's donations, paged by id", async () => {
    const { client, fetchMock } = setup([BACKEND_RESPONSE]);
    await expect(client.billingListDonations(5, "abc")).resolves.toHaveLength(1);
    expect(call(fetchMock).url).toBe("https://x.test/api/billing/api/v1/billing/donations?limit=5&before=abc");
    const second = setup([]);
    await second.client.billingListDonations(10);
    expect(call(second.fetchMock).url).toBe("https://x.test/api/billing/api/v1/billing/donations?limit=10");
  });
});

describe("donation API: create", () => {
  it("sends ONLY the amount and the idempotency key -- never an identity, a status or a gateway field", async () => {
    const { client, fetchMock } = setup({ ...BACKEND_RESPONSE, status: "pending" }, 201);
    await client.billingInitiateDonation(5, "key-1");
    const { url, init } = call(fetchMock);
    expect(url).toBe("https://x.test/api/billing/api/v1/billing/donations");
    expect(init.method).toBe("POST");
    expect(JSON.parse(String(init.body))).toEqual({ amountUsd: 5 });
    expect(new Headers(init.headers).get("Idempotency-Key")).toBe("key-1");
  });
});

describe("donation API: config", () => {
  it("reads GET /donations/config", async () => {
    const { client, fetchMock } = setup(CONFIG);
    await expect(client.billingDonationConfig()).resolves.toMatchObject({
      enabled: true,
      currency: "USD",
      presetsUsd: [1, 5, 10, 25],
      paypalEnabled: false,
    });
    expect(call(fetchMock).url).toBe("https://x.test/api/billing/api/v1/billing/donations/config");
  });

  it("carries the reason when disabled, and degrades a partial answer to disabled-safe defaults", async () => {
    const { client } = setup({ enabled: false, reason: "not_configured" });
    await expect(client.billingDonationConfig()).resolves.toMatchObject({
      enabled: false,
      reason: "not_configured",
      paypalEnabled: false,
      presetsUsd: [1, 5, 10, 25],
    });
  });

  it("refuses an answer without `enabled` (never guesses that donating is possible)", async () => {
    const { client } = setup({ minUsd: 1 });
    await expect(client.billingDonationConfig()).rejects.toMatchObject({ status: 502 });
  });
});

describe("donation API: checkout, verify, refresh, cancel, receipt", () => {
  it("creates/reuses the order: POST /donations/{id}/checkout with no body", async () => {
    const { client, fetchMock } = setup(CHECKOUT);
    await expect(client.billingCheckoutDonation(ID)).resolves.toMatchObject({
      orderId: "order_TEST000001",
      keyId: "rzp_test_publishable",
      amountMinor: 500,
      currency: "USD",
    });
    const { url, init } = call(fetchMock);
    expect(url).toBe(`https://x.test/api/billing/api/v1/billing/donations/${ID}/checkout`);
    expect(init.method).toBe("POST");
    expect(init.body).toBeUndefined();
  });

  it("verify sends exactly Checkout's three values, under the backend's names, and nothing else", async () => {
    const { client, fetchMock } = setup(BACKEND_RESPONSE);
    await client.billingVerifyDonation(ID, {
      razorpayOrderId: "order_TEST000001",
      razorpayPaymentId: "pay_TEST000001",
      razorpaySignature: "sig",
    });
    const { url, init } = call(fetchMock);
    expect(url).toBe(`https://x.test/api/billing/api/v1/billing/donations/${ID}/verify`);
    expect(JSON.parse(String(init.body))).toEqual({
      razorpayOrderId: "order_TEST000001",
      razorpayPaymentId: "pay_TEST000001",
      razorpaySignature: "sig",
    });
  });

  it.each([
    ["billingRefreshDonation", "refresh"],
    ["billingCancelDonation", "cancel"],
  ] as const)("%s is POST /donations/{id}/%s and returns the authoritative donation", async (method, action) => {
    const { client, fetchMock } = setup({ ...BACKEND_RESPONSE, status: "processing" });
    await expect(client[method](ID)).resolves.toMatchObject({ status: "processing" });
    const { url, init } = call(fetchMock);
    expect(url).toBe(`https://x.test/api/billing/api/v1/billing/donations/${ID}/${action}`);
    expect(init.method).toBe("POST");
  });

  it("reads the receipt", async () => {
    const { client, fetchMock } = setup(RECEIPT);
    await expect(client.billingDonationReceipt(ID)).resolves.toMatchObject({
      receiptNumber: "BW-202611-3F1B8A52",
      transactionReference: "pay_REAL000001",
    });
    expect(call(fetchMock).url).toBe(`https://x.test/api/billing/api/v1/billing/donations/${ID}/receipt`);
  });

  it("percent-encodes the donation id into the path", async () => {
    const { client, fetchMock } = setup(BACKEND_RESPONSE);
    await client.billingCancelDonation("../x?y");
    expect(call(fetchMock).url).toBe("https://x.test/api/billing/api/v1/billing/donations/..%2Fx%3Fy/cancel");
  });

  it("surfaces billing-svc's machine code so the UI can tell 'not configured' from 'provider down'", async () => {
    const body = { error: { code: "DONATIONS_NOT_CONFIGURED", message: "donations are temporarily unavailable", requestId: "r1" } };
    const { client } = setup(body, 503);
    const err = await client.billingCheckoutDonation(ID).catch((e: unknown) => e);
    expect(err).toMatchObject({ status: 503, domainCode: "DONATIONS_NOT_CONFIGURED" });
  });
});

describe("donation API: no browser path can settle a donation", () => {
  it("has no confirm-by-browser call and no AEIV hand-over", () => {
    const client = setup({}).client as unknown as Record<string, unknown>;
    expect(client.billingConfirmDonation).toBeUndefined();
    expect(client.donationHandover).toBeUndefined();
    expect(client.donationAvailability).toBeUndefined();
    expect(client.billingDonationLimits).toBeUndefined();
  });

  it("rejects calls cleanly when billing is not configured", async () => {
    const client = new ApiClient({ authBase: "https://x.test/api/auth", getToken: async () => "jwt" } as never);
    await expect(client.billingDonationConfig()).rejects.toThrow(/not configured/);
    await expect(client.billingCheckoutDonation(ID)).rejects.toThrow(/not configured/);
    await expect(client.billingVerifyDonation(ID, { razorpayOrderId: "o", razorpayPaymentId: "p", razorpaySignature: "s" })).rejects.toThrow(/not configured/);
  });
});
