import type { HandoverPurpose } from "@taskboard/shared";

/** The slice of the API / platform config the hand-over needs (keeps it testable). */
export interface HandoverDeps {
  api: { subscriptionHandover(purpose: HandoverPurpose): Promise<{ url: string; origin: string }> };
  config: {
    /** Electron: system browser, AEIV origin only (re-checked in the main process). */
    openBillingHandover?: (url: string) => void;
  };
  /** Web: same-tab navigation. Injected so tests don't navigate. */
  navigate?: (url: string) => void;
}

export class HandoverRefused extends Error {}

/**
 * Upgrade / Manage / Renew / Billing history. The server mints a short-lived
 * signed token and returns AEIV's URL; this sends the admin there. Nothing about
 * plans, prices or payment lives in BlissWork.
 *
 * Even though the URL comes from our own server, it is only followed if it is an
 * https URL on exactly the AEIV origin the server reported — a bug or a
 * tampered response can't turn this into an open redirect.
 */
export async function startHandover(deps: HandoverDeps, purpose: HandoverPurpose): Promise<void> {
  followHandover(deps, await deps.api.subscriptionHandover(purpose));
}

/** The donation variant: a signed hand-over to AEIV's hosted DONATION page for a pending donation. The browser
 *  names the donation; the amount is whatever the server recorded and signs. Same origin guard as above. */
export async function startDonationHandover(
  deps: Pick<HandoverDeps, "config" | "navigate"> & {
    api: { donationHandover(donationId: string): Promise<{ url: string; origin: string }> };
  },
  donationId: string,
): Promise<void> {
  followHandover(deps, await deps.api.donationHandover(donationId));
}

function followHandover(
  deps: Pick<HandoverDeps, "config" | "navigate">,
  { url, origin }: { url: string; origin: string },
): void {
  let target: URL;
  let expected: URL;
  try {
    target = new URL(url);
    expected = new URL(origin);
  } catch {
    throw new HandoverRefused("malformed hand-over URL");
  }
  if (target.protocol !== "https:" || expected.protocol !== "https:" || target.origin !== expected.origin || target.username || target.password) {
    throw new HandoverRefused("hand-over URL is not on the billing origin");
  }
  if (deps.config.openBillingHandover) {
    deps.config.openBillingHandover(target.toString()); // desktop: system browser
    return;
  }
  (deps.navigate ?? ((u) => window.location.assign(u)))(target.toString());
}
