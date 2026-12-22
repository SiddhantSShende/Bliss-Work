/**
 * The organization's subscription, as AEIV Global bills it. BlissWork holds
 * only an entitlement snapshot (auth-svc `routes/billing.py`); every action —
 * upgrade, manage, renew, billing history — is a signed hand-over to AEIV. There
 * is deliberately no plan, price or payment call here.
 */
import { z } from "zod";
import type { ApiConfig, CoreTransport } from "./core";

export const SubscriptionState = z.enum([
  "TRIAL_ACTIVE",
  "TRIAL_EXPIRED",
  "ACTIVE",
  "RENEWAL_DUE",
  "PAYMENT_PENDING",
  "PAST_DUE",
  "SUSPENDED",
  "CANCELLED",
  "DELETION_PENDING",
  "DELETED",
]);
export type SubscriptionState = z.infer<typeof SubscriptionState>;

/** Members receive only status/access/isAdmin; owners and admins receive the rest. */
export const SubscriptionStatusDTO = z.object({
  status: SubscriptionState,
  access: z.boolean(),
  isAdmin: z.boolean(),
  /** TRIAL | PAID (AEIV-billed) | COMPLIMENTARY (owner-authorized grant, no payment). */
  subscriptionType: z.enum(["TRIAL", "PAID", "COMPLIMENTARY"]).optional(),
  /** Present only on a complimentary subscription: nothing is owed and nothing renews. */
  paymentStatus: z.literal("NOT_REQUIRED").optional(),
  paymentAmountMinor: z.number().int().optional(),
  autoRenew: z.boolean().optional(),
  planType: z.string().nullable().optional(),
  memberLimit: z.number().int().optional(),
  activeMembers: z.number().int().optional(),
  reservedInvitations: z.number().int().optional(),
  availableSeats: z.number().int().optional(),
  overLimit: z.boolean().optional(),
  trialEndsAt: z.string().nullable().optional(),
  periodStart: z.string().nullable().optional(),
  periodEnd: z.string().nullable().optional(),
  nextBillingDate: z.string().nullable().optional(),
  cancelAtPeriodEnd: z.boolean().optional(),
  suspendAt: z.string().nullable().optional(),
  deleteAt: z.string().nullable().optional(),
  billedBy: z.string().optional(),
  /** Admins only. Seats can be added to a running, paid, not-ending subscription (never a trial or complimentary grant). */
  canAddSeats: z.boolean().optional(),
  /** How many more seats the configured ceiling allows. */
  maxAdditionalSeats: z.number().int().optional(),
  /** A seat purchase the admin started on AEIV that BlissWork has not yet seen confirmed; null once settled. */
  pendingSeatRequest: z.object({ requestedSeats: z.number().int(), requestedAt: z.string() }).nullable().optional(),
});
export type SubscriptionStatusDTO = z.infer<typeof SubscriptionStatusDTO>;

export const HandoverDTO = z.object({
  /** Where to send the admin: AEIV's checkout or manage page, with a signed session token. */
  url: z.string().url(),
  /** AEIV's origin as the server is configured; the client refuses any URL that is not on it. */
  origin: z.string().url(),
  expiresIn: z.number().int(),
});
export type HandoverDTO = z.infer<typeof HandoverDTO>;

export const RefreshDTO = z.object({ applied: z.boolean(), result: z.string() });
export type RefreshDTO = z.infer<typeof RefreshDTO>;

/** `add_seats` buys more seats on the running subscription (`requestedSeats` more, not a new total). */
export type HandoverPurpose = "checkout" | "manage" | "add_seats";

export class SubscriptionClient {
  constructor(
    private readonly core: CoreTransport,
    private readonly cfg: ApiConfig,
  ) {}

  subscriptionStatus() {
    return this.core.req(this.cfg.authBase, "/auth/billing/status", {}, SubscriptionStatusDTO);
  }
  /** Owner/admin only (re-checked on the server). `requestedSeats` is required for, and only sent with, `add_seats`. */
  subscriptionHandover(purpose: HandoverPurpose, requestedSeats?: number) {
    const body = purpose === "add_seats" ? { purpose, requested_seats: requestedSeats } : { purpose };
    return this.core.req(
      this.cfg.authBase,
      "/auth/billing/handover",
      { method: "POST", body: JSON.stringify(body) },
      HandoverDTO,
    );
  }
  /** Snapshot-on-return: one server-side pull of AEIV's state for this org. */
  subscriptionRefresh() {
    return this.core.req(this.cfg.authBase, "/auth/billing/refresh", { method: "POST" }, RefreshDTO);
  }
}
