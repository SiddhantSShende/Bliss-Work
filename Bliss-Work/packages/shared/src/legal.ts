/**
 * Single source of truth for the public legal / support addresses the clients
 * link to (auth screens, Settings, the desktop Help menu, mobile).
 *
 * Centralising only: these are the values the product already used before this
 * file existed. The pages behind the URLs are published from the marketing
 * website, not from this repository (see docs/legal/LEGAL_IDENTITY_AND_STORE_BLOCKERS.md);
 * whether that host is the final one, and which mailbox should be the public
 * contact, are OWNER decisions recorded there — change them here, once, when
 * decided.
 *
 * Dependency-free on purpose: the Electron main process, the web/desktop
 * renderer and the React Native app all import it.
 */

/** https URLs only — the desktop external-URL allow-list accepts nothing else. */
export const LEGAL_URLS = {
  privacyPolicy: "https://blissworknetwork.com/privacy",
  termsOfService: "https://blissworknetwork.com/terms",
  dataProcessingAddendum: "https://blissworknetwork.com/dpa",
} as const;

/** The mailbox shown as the support / privacy contact (value unchanged; see the blockers doc). */
export const SUPPORT_EMAIL = "siddhant.shende@consultrnr.com";

/** `mailto:` form of {@link SUPPORT_EMAIL}. */
export const SUPPORT_MAILTO = `mailto:${SUPPORT_EMAIL}`;
