/**
 * Single source of truth for the public legal / support addresses the clients
 * link to (auth screens, Settings, the desktop Help menu, mobile).
 *
 * Since 2026-12-29 the pages live on the canonical application host
 * (https://app.blissworknetwork.com): static files shipped from apps/web/public,
 * generated verbatim from the reviewed texts in docs/legal by
 * scripts/legal/render-public-pages.py. The earlier marketing-site URLs
 * (https://blissworknetwork.com/privacy ...) are NOT used: that site defines no
 * such pages (every path returns its home page). Which mailbox should be the
 * public contact is still an OWNER decision (see
 * docs/legal/LEGAL_IDENTITY_AND_STORE_BLOCKERS.md) — change it here, once, when decided.
 *
 * Dependency-free on purpose: the Electron main process, the web/desktop
 * renderer and the React Native app all import it.
 */

/** https URLs only — the desktop external-URL allow-list accepts nothing else. */
export const LEGAL_URLS = {
  privacyPolicy: "https://app.blissworknetwork.com/privacy",
  termsOfService: "https://app.blissworknetwork.com/terms",
  dataProcessingAddendum: "https://app.blissworknetwork.com/dpa",
} as const;

/** The mailbox shown as the support / privacy contact (value unchanged; see the blockers doc). */
export const SUPPORT_EMAIL = "siddhant.shende@consultrnr.com";

/** `mailto:` form of {@link SUPPORT_EMAIL}. */
export const SUPPORT_MAILTO = `mailto:${SUPPORT_EMAIL}`;
