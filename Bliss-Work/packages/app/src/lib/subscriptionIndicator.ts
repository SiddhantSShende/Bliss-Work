import type { SubscriptionStatusDTO } from "@taskboard/shared";

/**
 * How loudly the left-rail billing indicator should speak. Pure, so the rule is
 * one place and testable:
 *
 *   ok         nothing to do (active, or a trial with time left)
 *   reminder   action coming up: renewal is near, the trial ends within 24 h, a
 *              cancellation is scheduled, or the org has more members than seats
 *   overdue    payment is late / the trial has ended: access still works but is
 *              about to stop
 *   suspended  members are locked out; owners/admins can still reach billing
 */
export type IndicatorLevel = "ok" | "reminder" | "overdue" | "suspended";

const DAY_MS = 24 * 60 * 60 * 1000;

export function subscriptionIndicator(s: SubscriptionStatusDTO, now: number = Date.now()): IndicatorLevel {
  if (!s.access || s.status === "SUSPENDED" || s.status === "DELETION_PENDING" || s.status === "DELETED") {
    return "suspended";
  }
  if (s.status === "PAYMENT_PENDING" || s.status === "PAST_DUE" || s.status === "TRIAL_EXPIRED" || s.status === "CANCELLED") {
    return "overdue";
  }
  if (s.status === "RENEWAL_DUE" || s.cancelAtPeriodEnd || s.overLimit) return "reminder";
  if (s.status === "TRIAL_ACTIVE" && s.trialEndsAt) {
    const left = Date.parse(s.trialEndsAt) - now;
    if (Number.isFinite(left) && left <= DAY_MS) return "reminder";
  }
  return "ok";
}

/** An owner-authorized grant: a real subscription (seats, a year) that nobody pays for. */
export function isComplimentary(s: SubscriptionStatusDTO): boolean {
  return s.subscriptionType === "COMPLIMENTARY";
}

/** Has this org bought a plan from AEIV (as opposed to being on the free trial, or on a grant)? */
export function hasPaidPlan(s: SubscriptionStatusDTO): boolean {
  return (s.planType === "monthly" || s.planType === "annual") && !isComplimentary(s);
}

/** A complimentary subscription that is still running: there is nothing to buy, manage or renew. */
export function isLiveComplimentary(s: SubscriptionStatusDTO): boolean {
  return isComplimentary(s) && s.status === "ACTIVE";
}
