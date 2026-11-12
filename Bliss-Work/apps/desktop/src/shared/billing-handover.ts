/**
 * The rule for "may this URL be opened as a billing hand-over?".
 *
 * BlissWork has no checkout of its own: Upgrade / Manage / Renew / Billing
 * history all send the admin to AEIV Global's billing site with a short-lived
 * signed token in the URL. In Electron that URL must leave the app, in the
 * SYSTEM browser — and ONLY for AEIV's own origin. The renderer asks, main
 * decides: a compromised renderer must not be able to use this channel to open
 * an arbitrary site (the generic `shell:open-external` already allows any https
 * host; this one is deliberately narrower and is the only one the billing UI uses).
 *
 * Dependency-free (no electron import) so it is unit-testable and shared with
 * the main bundle.
 */
import { safeExternalUrl } from "./external-url";

/** AEIV's billing origin. Overridable for staging via AEIV_BILLING_ORIGIN in the
 *  main process environment; the renderer can never supply it. */
export const DEFAULT_AEIV_BILLING_ORIGIN = "https://aeivinternational.com";

/** The normalized URL to open, or null when it must not be opened. */
export function billingHandoverUrl(raw: unknown, allowedOrigin: string = DEFAULT_AEIV_BILLING_ORIGIN): string | null {
  const url = safeExternalUrl(raw); // https only, no credentials, bounded length
  if (!url) return null;
  let expected: string;
  try {
    const o = new URL(allowedOrigin);
    if (o.protocol !== "https:") return null;
    expected = o.origin;
  } catch {
    return null;
  }
  return new URL(url).origin === expected ? url : null;
}
