/*
 * DEFERRED FEATURE — BLISSWORK EXTERNAL MAIL V2
 *
 * Intentionally retained for future Google/Microsoft SSO email integration.
 * External Mail is temporarily disabled.
 *
 * DO NOT DELETE as dead code.
 * Preserve associated components, services, hooks, interfaces and types.
 * Reactivation requires approved External Mail V2 implementation.
 * See docs/architecture/DEFERRED_EXTERNAL_MAIL_V2.md.
 */
/**
 * Which mail the list shows — everything, BlissWork's own, or connected
 * mailboxes — and which connected account, if any.
 *
 * Kept on THIS DEVICE, the same place lib/mailPrefs keeps stars, and for a
 * reason specific to this screen: the folder and the person already ride in the
 * URL (see lib/mailView), and every Mail link in the app rebuilds its query
 * string from exactly those two values. Adding a third and fourth to the URL
 * would mean touching every one of those call sites; a view preference that
 * belongs to the reader rather than to a link does not need to be in one.
 */
import { createLocalStore } from "./localStore";

export type MailSourceFilter = "all" | "internal" | "external";

type Prefs = Readonly<{ source: MailSourceFilter | null; accountId: string | null }>;

const EMPTY: Prefs = { source: null, accountId: null };

const store = createLocalStore<Prefs>("tb.mail.source", EMPTY, (raw) => {
  if (!raw || typeof raw !== "object") return EMPTY;
  const r = raw as { source?: unknown; accountId?: unknown };
  const source = r.source === "all" || r.source === "internal" || r.source === "external" ? r.source : null;
  const accountId = typeof r.accountId === "string" && /^[0-9a-f-]{36}$/i.test(r.accountId) ? r.accountId : null;
  return { source, accountId };
});

export function setMailSource(source: MailSourceFilter): void {
  // Choosing a source other than External clears an account filter that could
  // no longer apply: an account is an external-mail concept.
  store.set({ source, accountId: source === "internal" ? null : store.get().accountId });
}

export function setMailAccount(accountId: string | null): void {
  const s = store.get();
  store.set({ source: accountId && s.source === "internal" ? "all" : s.source, accountId });
}

/**
 * The effective filter. `hasAccounts` decides the DEFAULT: until a mailbox is
 * connected the mail screen is exactly what it was before external mail existed
 * (Internal), and the moment one is, it becomes All Mail.
 */
export function useMailSource(hasAccounts: boolean): { source: MailSourceFilter; accountId: string | null } {
  const snap = store.useSnapshot();
  const source: MailSourceFilter = snap.source ?? (hasAccounts ? "all" : "internal");
  return { source, accountId: source === "internal" ? null : snap.accountId };
}

/** Which list renders: the untouched internal feed, or the unified one. */
export function listModeFor(extEnabled: boolean, source: MailSourceFilter): "internal" | "unified" {
  return extEnabled && source !== "internal" ? "unified" : "internal";
}
