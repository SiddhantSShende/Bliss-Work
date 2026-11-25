/**
 * Donations: billing-svc records them; the donor pays on AEIV's hosted checkout after a signed hand-over from
 * auth-svc. Nothing in this client carries a payment, a gateway credential, or a way to mark a donation paid.
 */
import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiClient } from "./client";

// The shape of billing-svc's own DonationResponse model (app/schemas.py): if the backend adds, renames or drops
// a field this fixture is what to regenerate.
const BACKEND_RESPONSE = {
  id: "3f1b8a52-0000-4000-8000-000000000001",
  status: "completed",
  amountUsd: "5.00",
  amountMinor: 500,
  currency: "USD",
  amountRefundedMinor: 0,
  aeivReference: "ord_AEIV1",
  transactionReference: "pay_REAL1",
  createdAt: "2026-11-23T10:00:00+00:00",
  completedAt: "2026-11-23T10:01:00+00:00",
  updatedAt: "2026-11-23T10:01:00+00:00",
  provider: "aeiv",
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

afterEach(() => vi.unstubAllGlobals());

describe("donation API", () => {
  it("parses the backend's donation response", async () => {
    const { client } = setup(BACKEND_RESPONSE);
    const donation = await client.billingGetDonation(BACKEND_RESPONSE.id);
    expect(donation).toMatchObject({ status: "completed", amountMinor: 500, currency: "USD", transactionReference: "pay_REAL1", provider: "aeiv" });
  });

  it("accepts every status the backend can report", async () => {
    for (const status of ["pending", "completed", "failed", "refunded", "partially_refunded", "disputed"]) {
      const { client } = setup({ ...BACKEND_RESPONSE, status });
      await expect(client.billingGetDonation(BACKEND_RESPONSE.id)).resolves.toMatchObject({ status });
    }
  });

  it("rejects a response with an unknown status instead of showing it as a success", async () => {
    const { client } = setup({ ...BACKEND_RESPONSE, status: "settled" });
    await expect(client.billingGetDonation(BACKEND_RESPONSE.id)).rejects.toThrow();
  });

  it("treats a row from the earlier direct flow as history, not as payable", async () => {
    const { client } = setup({ ...BACKEND_RESPONSE, status: "pending", provider: "razorpay" });
    await expect(client.billingGetDonation(BACKEND_RESPONSE.id)).resolves.toMatchObject({ provider: "razorpay", status: "pending" });
  });

  it("sends ONLY the amount and the idempotency key -- never an identity, a status or a gateway field", async () => {
    const { client, fetchMock } = setup({ ...BACKEND_RESPONSE, status: "pending" });
    await client.billingInitiateDonation(5, "key-1");
    const [url, init] = fetchMock.mock.calls[0]!;
    expect(url).toBe("https://x.test/api/billing/api/v1/billing/donations");
    expect(init?.method).toBe("POST");
    const headers = init?.headers as Record<string, string>;
    expect(headers["idempotency-key"]).toBe("key-1");
    expect(headers.authorization).toBe("Bearer jwt");
    expect(JSON.parse(init?.body as string)).toEqual({ amountUsd: 5 });
  });

  it("reads the USD limits", async () => {
    const { client, fetchMock } = setup({ currency: "USD", minUsd: 1, maxUsd: 5000 });
    await expect(client.billingDonationLimits()).resolves.toEqual({ currency: "USD", minUsd: 1, maxUsd: 5000 });
    expect(fetchMock.mock.calls[0]![0]).toBe("https://x.test/api/billing/api/v1/billing/donations/limits");
  });

  it("lists the caller's donations", async () => {
    const { client, fetchMock } = setup([BACKEND_RESPONSE]);
    const rows = await client.billingListDonations(5);
    expect(fetchMock.mock.calls[0]![0]).toBe("https://x.test/api/billing/api/v1/billing/donations?limit=5");
    expect(rows).toHaveLength(1);
  });

  it("has no confirm call: a browser callback can never settle a donation", () => {
    const { client } = setup({});
    expect((client as unknown as Record<string, unknown>).billingConfirmDonation).toBeUndefined();
  });
});

describe("donation hand-over API (auth-svc)", () => {
  const HANDOVER = { url: "https://aeivinternational.com/billing/blisswork/donate?session=v1.a.b", origin: "https://aeivinternational.com", expiresIn: 600 };

  it("names only the donation: the browser never supplies an amount", async () => {
    const { client, fetchMock } = setup(HANDOVER);
    await expect(client.donationHandover("donation-1")).resolves.toEqual(HANDOVER);
    const [url, init] = fetchMock.mock.calls[0]!;
    expect(url).toBe("https://x.test/api/auth/auth/billing/donations/handover");
    expect(init?.method).toBe("POST");
    expect(JSON.parse(init?.body as string)).toEqual({ donationId: "donation-1" });
  });

  it("reads whether donations are available", async () => {
    const { client, fetchMock } = setup({ available: true });
    await expect(client.donationAvailability()).resolves.toEqual({ available: true });
    expect(fetchMock.mock.calls[0]![0]).toBe("https://x.test/api/auth/auth/billing/donations/availability");
  });
});
