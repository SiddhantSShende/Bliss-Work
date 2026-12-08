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
 * Data hooks and pure helpers for external mail.
 *
 * `useExtMail().enabled` is the single switch the rest of the Mail UI consults.
 * It is false when the `feature.mail.external` capability is off (it is OFF by
 * default while External Mail is deferred to V2 — no request is even made) or
 * when the deployment has not turned external mail on (the account route does
 * not exist there and the request fails), so nothing external ever renders —
 * and Mail is, to the pixel, what it was before.
 */
import { useQuery } from "@tanstack/react-query";
import { ApiError, type ExtAccountDTO, type ExtMessageDTO } from "@taskboard/shared";
import { useRuntime } from "./runtime";
import { useFeature } from "./featureControl/FeatureControlProvider";
import { useSession } from "../store/session";
import type { MailFolder } from "./mailView";

export const extKeys = {
  accounts: ["extMail", "accounts"] as const,
  unified: (p: Record<string, unknown>) => ["extMail", "unified", p] as const,
  message: (id: string) => ["extMail", "message", id] as const,
};

export function useExtMail() {
  const { api } = useRuntime();
  const authed = useSession((s) => s.status === "authed");
  // Deferred to V2: with the capability off nothing is fetched and nothing renders.
  const featureOn = useFeature("feature.mail.external");
  const q = useQuery({
    queryKey: extKeys.accounts,
    queryFn: () => api.extMailAccounts(),
    enabled: authed && featureOn,
    // A 400/404 means "not enabled here"; retrying would only delay that answer.
    retry: false,
    staleTime: 30_000,
    refetchOnWindowFocus: true,
  });
  const data = featureOn ? q.data : undefined;
  return {
    enabled: !!data,
    isLoading: featureOn && q.isLoading,
    accounts: data?.accounts ?? [],
    entitlements: data?.entitlements ?? {},
    available: data?.available ?? {},
    refetch: q.refetch,
  };
}

/** The server-side folder a UI folder maps to. */
export function serverFolder(folder: MailFolder): "inbox" | "sent" | "drafts" | "archive" | "trash" {
  if (folder === "deleted") return "trash";
  if (folder === "favorites") return "inbox"; // filtered client-side, see UnifiedMailList
  return folder;
}

/**
 * A complete, script-less document for the sandboxed iframe that shows a message.
 *
 * The HTML in it was already reduced to an allow-list on the server; this is the
 * second wall. The CSP forbids everything but inline presentation, images from
 * this message's own attachments (blob:) and data:, and the iframe itself is
 * sandboxed without allow-scripts.
 */
export function buildSandboxDoc(html: string): string {
  const csp =
    "default-src 'none'; img-src blob: data:; style-src 'unsafe-inline'; font-src data:; base-uri 'none'; form-action 'none'";
  return (
    `<!doctype html><html><head><meta charset="utf-8">` +
    `<meta http-equiv="Content-Security-Policy" content="${csp}">` +
    `<meta name="referrer" content="no-referrer"><base target="_blank">` +
    `<style>body{margin:0;font:15px/1.55 system-ui,sans-serif;color:#1f2430;word-wrap:break-word;overflow-wrap:anywhere}` +
    `img{max-width:100%;height:auto}table{max-width:100%}a{color:#2563eb}blockquote{margin:0 0 0 .5em;padding-left:.8em;border-left:3px solid #cbd5e1}</style>` +
    `</head><body>${html}</body></html>`
  );
}

/** Replaces `cid:` references with object URLs for this message's own inline images. */
export function resolveCids(html: string, urls: ReadonlyMap<string, string>): string {
  let out = html;
  for (const [cid, url] of urls) out = out.split(`cid:${cid}`).join(url);
  return out;
}

/** Bare addresses of one side of a message, minus the reader's own. */
export function addressesExcept(people: readonly { address: string }[], me: string): string[] {
  const mine = me.trim().toLowerCase();
  const seen = new Set<string>();
  return people
    .map((p) => p.address.trim())
    .filter((a) => {
      const k = a.toLowerCase();
      if (!k || k === mine || seen.has(k)) return false;
      seen.add(k);
      return true;
    });
}

/** What the composer is given for Reply / Reply all / Forward of an external message. */
export interface ExtPrefill {
  kind: "new" | "reply" | "forward";
  accountId?: string;
  to: string[];
  cc?: string[];
  subject: string;
  quoted: string;
  replyToMessageId?: string;
}

export function extReplyPrefill(m: ExtMessageDTO, all: boolean, mailbox: string): ExtPrefill {
  const s = m.subject.trim();
  const subject = /^re:/i.test(s) ? s : `Re: ${s}`.trim();
  // Reply goes to the sender — except on a message the mailbox itself sent (its
  // Sent copy), where "the sender" is the reader and the original To takes over.
  const fromSender = addressesExcept(m.from.address ? [{ address: m.from.address }] : [], mailbox);
  const to = fromSender.length ? fromSender : addressesExcept(m.to, mailbox);
  const cc = all ? addressesExcept([...m.to, ...m.cc], mailbox).filter((a) => !to.includes(a)) : [];
  return { kind: "reply", accountId: m.accountId, to, cc, subject, quoted: quote(m), replyToMessageId: m.id };
}

export function extForwardPrefill(m: ExtMessageDTO): ExtPrefill {
  const s = m.subject.trim();
  return {
    kind: "forward",
    accountId: m.accountId,
    to: [],
    subject: /^fwd?:/i.test(s) ? s : `Fwd: ${s}`.trim(),
    quoted:
      `\n\n---------- Forwarded message ----------\nFrom: ${m.from.name ? `${m.from.name} <${m.from.address}>` : m.from.address}\n` +
      `Date: ${m.receivedAt}\nSubject: ${m.subject}\n\n${m.bodyText}`,
  };
}

function quote(m: ExtMessageDTO): string {
  const who = m.from.name || m.from.address;
  const body = m.bodyText
    .split("\n")
    .map((l) => `> ${l}`)
    .join("\n");
  return `\n\nOn ${m.receivedAt}, ${who} wrote:\n${body}`;
}

export function isExtAccountUsable(a: ExtAccountDTO): boolean {
  return a.status === "active" && a.capabilities.send;
}

/**
 * The server's machine code for a failed request (auth_failed, plan_required,
 * attachment_infected, …). ApiError keeps codes it recognises in `code` and every
 * other server code in `domainCode`; these are all the latter, so read that first.
 */
export function domainCodeOf(e: unknown): string {
  return e instanceof ApiError ? (e.domainCode ?? e.code ?? "") : "";
}
