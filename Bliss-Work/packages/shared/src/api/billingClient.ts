/**
 * Org credit balance/ledger/catalog; operator-only pricing & package
 * management. All rejections throw rather than fail silently — unlike
 * IntegrationsClient-style empty-array fallbacks, a billing screen with no
 * base configured should show its error state, not render as if the org
 * simply has no balance.
 *
 * Extracted from ApiClient (ARCH-01 remediation, pilot domain #1) — method
 * names/signatures/behavior are unchanged, only the home file moved.
 */
import { z } from "zod";
import {
  BillingBalanceDTO,
  BillingDonationCheckoutDTO,
  BillingDonationConfigDTO,
  BillingDonationDTO,
  BillingDonationReceiptDTO,
  BillingLedgerEntryDTO,
  BillingPackageDTO,
  BillingPricingEntryDTO,
  BillingPurchaseDTO,
  BillingQuoteDTO,
  BillingReconcileDTO,
} from "../types/domain";
import type { ApiConfig, CoreTransport } from "./core";

export class BillingClient {
  constructor(
    private readonly core: CoreTransport,
    private readonly cfg: ApiConfig,
  ) {}

  billingBalance() {
    if (!this.cfg.billingBase) {
      return Promise.reject(new Error("billing service is not configured"));
    }
    return this.core.req(this.cfg.billingBase, "/api/v1/billing/balance", {}, BillingBalanceDTO);
  }
  /** Most-recent-first page of the caller's org ledger. `before` is a ledger
   *  entry id — the server paginates by its created_at, not an offset. */
  billingLedger(params?: { limit?: number; before?: string }) {
    if (!this.cfg.billingBase) {
      return Promise.reject(new Error("billing service is not configured"));
    }
    const q = new URLSearchParams();
    if (params?.limit) q.set("limit", String(params.limit));
    if (params?.before) q.set("before", params.before);
    const qs = q.toString();
    return this.core.req(
      this.cfg.billingBase,
      `/api/v1/billing/ledger${qs ? `?${qs}` : ""}`,
      {},
      z.array(BillingLedgerEntryDTO),
    );
  }
  /** org_admin-only diagnostic — see billing-svc/app/routes/balance.py. */
  billingReconcile() {
    if (!this.cfg.billingBase) {
      return Promise.reject(new Error("billing service is not configured"));
    }
    return this.core.req(this.cfg.billingBase, "/api/v1/billing/balance/reconcile", {}, BillingReconcileDTO);
  }
  /** Active packages only — the purchase catalog, not an audit view. */
  billingPackages() {
    if (!this.cfg.billingBase) {
      return Promise.reject(new Error("billing service is not configured"));
    }
    return this.core.req(this.cfg.billingBase, "/api/v1/billing/packages", {}, z.array(BillingPackageDTO));
  }
  /** Platform-operator only. Authorization is enforced server-side against
   *  platform_operators — this call is simply refused (403) for anyone else;
   *  the UI showing it only to operators is a convenience, not the gate. */
  billingCreatePackage(body: { name: string; credits: number; priceCents: number; currency?: string }) {
    if (!this.cfg.billingBase) {
      return Promise.reject(new Error("billing service is not configured"));
    }
    return this.core.req(
      this.cfg.billingBase,
      "/api/v1/billing/packages",
      { method: "POST", body: JSON.stringify(body) },
      BillingPackageDTO,
    );
  }
  /** Platform-operator only — see billingCreatePackage. Deactivating/repricing
   *  a package never touches historical purchases (they snapshot credits and
   *  amount at purchase time). */
  billingUpdatePackage(
    packageId: string,
    body: { name?: string; credits?: number; priceCents?: number; active?: boolean },
  ) {
    if (!this.cfg.billingBase) {
      return Promise.reject(new Error("billing service is not configured"));
    }
    return this.core.req(
      this.cfg.billingBase,
      `/api/v1/billing/packages/${encodeURIComponent(packageId)}`,
      { method: "PATCH", body: JSON.stringify(body) },
      BillingPackageDTO,
    );
  }
  /** Readable by any authenticated caller (pricing isn't sensitive, and the
   *  org billing view needs it to show monthly cost) — only the write below
   *  is operator-gated. */
  billingPricing() {
    if (!this.cfg.billingBase) {
      return Promise.reject(new Error("billing service is not configured"));
    }
    return this.core.req(this.cfg.billingBase, "/api/v1/billing/pricing", {}, z.array(BillingPricingEntryDTO));
  }
  /** Platform-operator only — see billingCreatePackage. */
  billingUpdatePricing(key: string, value: unknown) {
    if (!this.cfg.billingBase) {
      return Promise.reject(new Error("billing service is not configured"));
    }
    return this.core.req(
      this.cfg.billingBase,
      `/api/v1/billing/pricing/${encodeURIComponent(key)}`,
      { method: "PUT", body: JSON.stringify({ value }) },
      BillingPricingEntryDTO,
    );
  }
  /** Server-computed price quote for a credit purchase — org_admin only.
   *  credits/rate/tax are never client-supplied for the actual purchase;
   *  this is purely a preview the UI shows before the org_admin confirms. */
  billingPurchaseQuote(body: { credits: number; displayCurrency?: string }) {
    if (!this.cfg.billingBase) {
      return Promise.reject(new Error("billing service is not configured"));
    }
    return this.core.req(
      this.cfg.billingBase,
      "/api/v1/billing/purchases/quote",
      { method: "POST", body: JSON.stringify(body) },
      BillingQuoteDTO,
    );
  }
  /** Creates (or, with the same idempotencyKey, re-returns) a pending credit
   *  purchase and — if Razorpay is enabled server-side — the Razorpay order
   *  id + publishable key id needed to launch Checkout.js. org_admin only. */
  billingInitiatePurchase(
    body: { credits: number; displayCurrency?: string },
    idempotencyKey: string,
  ) {
    if (!this.cfg.billingBase) {
      return Promise.reject(new Error("billing service is not configured"));
    }
    return this.core.req(
      this.cfg.billingBase,
      "/api/v1/billing/purchases",
      {
        method: "POST",
        body: JSON.stringify(body),
        headers: { "idempotency-key": idempotencyKey },
      },
      BillingPurchaseDTO,
    );
  }
  /** Poll a purchase's status (e.g. while Checkout is open, or after it
   *  closes) — never used to optimistically credit the balance client-side. */
  billingGetPurchase(purchaseId: string) {
    if (!this.cfg.billingBase) {
      return Promise.reject(new Error("billing service is not configured"));
    }
    return this.core.req(
      this.cfg.billingBase,
      `/api/v1/billing/purchases/${encodeURIComponent(purchaseId)}`,
      {},
      BillingPurchaseDTO,
    );
  }
  /** Creates a NEW Razorpay order for a purchase whose current attempt the
   *  backend has authoritatively confirmed failed — refused (409) otherwise
   *  (e.g. a mere Checkout dismissal is never sufficient). org_admin only. */
  billingRetryPurchase(purchaseId: string) {
    if (!this.cfg.billingBase) {
      return Promise.reject(new Error("billing service is not configured"));
    }
    return this.core.req(
      this.cfg.billingBase,
      `/api/v1/billing/purchases/${encodeURIComponent(purchaseId)}/retry`,
      { method: "POST" },
      BillingPurchaseDTO,
    );
  }
  /** Reports a Checkout success callback to the backend. This NEVER grants
   *  credits by itself — the backend independently re-verifies the payment
   *  with Razorpay before settling, through the same path a webhook uses.
   *  Call billingGetPurchase (or keep polling it) to learn the authoritative
   *  outcome. org_admin only. */
  billingConfirmPurchase(
    purchaseId: string,
    body: { razorpayOrderId: string; razorpayPaymentId: string; razorpaySignature: string },
  ) {
    if (!this.cfg.billingBase) {
      return Promise.reject(new Error("billing service is not configured"));
    }
    return this.core.req(
      this.cfg.billingBase,
      `/api/v1/billing/purchases/${encodeURIComponent(purchaseId)}/confirm`,
      { method: "POST", body: JSON.stringify(body) },
      BillingPurchaseDTO,
    );
  }
  /** Whether donating is possible right now, plus the USD limits/presets and the publishable Razorpay key id.
   *  `enabled` is the only thing that may switch the Donate button on. */
  billingDonationConfig() {
    if (!this.cfg.billingBase) {
      return Promise.reject(new Error("billing service is not configured"));
    }
    return this.core.req(this.cfg.billingBase, "/api/v1/billing/donations/config", {}, BillingDonationConfigDTO);
  }
  /** Records a pending one-time USD donation (any authenticated user may donate; no org credits are
   *  granted). Nothing is paid here: the donor pays in Razorpay Checkout (`billingCheckoutDonation`), and the
   *  donation becomes `completed` only when the backend has verified the payment with Razorpay. The same
   *  idempotency key returns the same donation. */
  billingInitiateDonation(amountUsd: number, idempotencyKey: string) {
    if (!this.cfg.billingBase) {
      return Promise.reject(new Error("billing service is not configured"));
    }
    return this.core.req(
      this.cfg.billingBase,
      "/api/v1/billing/donations",
      {
        method: "POST",
        body: JSON.stringify({ amountUsd }),
        headers: { "idempotency-key": idempotencyKey },
      },
      BillingDonationDTO,
    );
  }
  /** Creates (or re-returns) the Razorpay order for a payable donation: 503 when donations are not configured,
   *  409 when the donation is not payable. */
  billingCheckoutDonation(donationId: string) {
    return this.donationPost(donationId, "checkout", BillingDonationCheckoutDTO);
  }
  /** Reports Checkout's success callback. This never settles anything by itself: the backend verifies the
   *  signature and the payment with Razorpay and answers with the authoritative donation. 400 on a bad signature. */
  billingVerifyDonation(
    donationId: string,
    body: { razorpayOrderId: string; razorpayPaymentId: string; razorpaySignature: string },
  ) {
    return this.donationPost(donationId, "verify", BillingDonationDTO, body);
  }
  /** Asks the backend to re-sync this donation from Razorpay (used to poll while it is not yet final). */
  billingRefreshDonation(donationId: string) {
    return this.donationPost(donationId, "refresh", BillingDonationDTO);
  }
  /** Tells the backend the Checkout modal was dismissed without a payment. The server decides whether the
   *  donation is really cancelled and returns its authoritative state. */
  billingCancelDonation(donationId: string) {
    return this.donationPost(donationId, "cancel", BillingDonationDTO);
  }
  /** The caller's own donations, newest first. `before` is a donation id (keyset pagination). */
  billingListDonations(limit = 10, before?: string) {
    if (!this.cfg.billingBase) {
      return Promise.reject(new Error("billing service is not configured"));
    }
    const q = new URLSearchParams({ limit: String(limit) });
    if (before) q.set("before", before);
    return this.core.req(
      this.cfg.billingBase,
      `/api/v1/billing/donations?${q.toString()}`,
      {},
      z.array(BillingDonationDTO),
    );
  }
  billingGetDonation(donationId: string) {
    if (!this.cfg.billingBase) {
      return Promise.reject(new Error("billing service is not configured"));
    }
    return this.core.req(
      this.cfg.billingBase,
      `/api/v1/billing/donations/${encodeURIComponent(donationId)}`,
      {},
      BillingDonationDTO,
    );
  }
  /** Receipt data for a paid donation (409 until it is paid). */
  billingDonationReceipt(donationId: string) {
    if (!this.cfg.billingBase) {
      return Promise.reject(new Error("billing service is not configured"));
    }
    return this.core.req(
      this.cfg.billingBase,
      `/api/v1/billing/donations/${encodeURIComponent(donationId)}/receipt`,
      {},
      BillingDonationReceiptDTO,
    );
  }

  private donationPost<T>(donationId: string, action: string, schema: z.ZodType<T, unknown>, body?: unknown): Promise<T> {
    if (!this.cfg.billingBase) {
      return Promise.reject(new Error("billing service is not configured"));
    }
    return this.core.req(
      this.cfg.billingBase,
      `/api/v1/billing/donations/${encodeURIComponent(donationId)}/${action}`,
      body === undefined ? { method: "POST" } : { method: "POST", body: JSON.stringify(body) },
      schema,
    );
  }
}
