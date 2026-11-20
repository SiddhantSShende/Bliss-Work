import { describe, expect, it } from "vitest";
import type { SubscriptionStatusDTO } from "@taskboard/shared";
import { hasPaidPlan, subscriptionIndicator } from "./subscriptionIndicator";

const NOW = Date.parse("2026-11-12T09:00:00Z");
const s = (o: Partial<SubscriptionStatusDTO>): SubscriptionStatusDTO => ({ status: "ACTIVE", access: true, isAdmin: true, ...o });

describe("subscriptionIndicator", () => {
  it("is quiet for a healthy plan and for a trial with time left", () => {
    expect(subscriptionIndicator(s({}), NOW)).toBe("ok");
    expect(subscriptionIndicator(s({ status: "TRIAL_ACTIVE", trialEndsAt: "2026-11-18T09:00:00Z" }), NOW)).toBe("ok");
  });
  it("reminds when action is coming up", () => {
    expect(subscriptionIndicator(s({ status: "RENEWAL_DUE" }), NOW)).toBe("reminder");
    expect(subscriptionIndicator(s({ cancelAtPeriodEnd: true }), NOW)).toBe("reminder");
    expect(subscriptionIndicator(s({ overLimit: true }), NOW)).toBe("reminder");
    expect(subscriptionIndicator(s({ status: "TRIAL_ACTIVE", trialEndsAt: "2026-11-13T08:59:00Z" }), NOW)).toBe("reminder");
  });
  it("flags overdue payment and an ended trial/plan while access still works", () => {
    for (const status of ["PAYMENT_PENDING", "PAST_DUE", "TRIAL_EXPIRED", "CANCELLED"] as const) {
      expect(subscriptionIndicator(s({ status }), NOW), status).toBe("overdue");
    }
  });
  it("is loudest when members are locked out, whatever the state says", () => {
    for (const status of ["SUSPENDED", "DELETION_PENDING", "DELETED"] as const) {
      expect(subscriptionIndicator(s({ status, access: false }), NOW), status).toBe("suspended");
    }
    expect(subscriptionIndicator(s({ status: "ACTIVE", access: false }), NOW)).toBe("suspended");
  });
  it("hasPaidPlan only for a bought plan", () => {
    expect(hasPaidPlan(s({ planType: "monthly" }))).toBe(true);
    expect(hasPaidPlan(s({ planType: "annual" }))).toBe(true);
    expect(hasPaidPlan(s({ planType: "trial" }))).toBe(false);
    expect(hasPaidPlan(s({ planType: null }))).toBe(false);
  });
});
