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
 * External mailboxes (Gmail, Outlook, generic IMAP/SMTP) and the unified mail
 * listing that merges them with BlissWork's own mail.
 *
 * `source` is the authoritative classification of a row — decided server-side by
 * which store a message was read from, never by inspecting its addresses.
 */
import { z } from "zod";

export const MailSource = z.enum(["INTERNAL", "EXTERNAL"]);
export type MailSource = z.infer<typeof MailSource>;

export const ExtProvider = z.enum(["gmail", "microsoft", "imap"]);
export type ExtProvider = z.infer<typeof ExtProvider>;

export const ExtAccountCapabilities = z.object({
  archive: z.boolean(),
  trash: z.boolean(),
  send: z.boolean(),
  reauth: z.boolean(),
});

export const ExtAccountDTO = z.object({
  id: z.string().uuid(),
  provider: ExtProvider,
  authKind: z.enum(["oauth", "password"]),
  email: z.string(),
  displayName: z.string(),
  imapHost: z.string(),
  smtpHost: z.string(),
  status: z.enum(["active", "needs_reauth", "error", "disabled"]),
  /** A short machine code (auth_failed, tls_failed, …) — never provider text. */
  statusDetail: z.string().optional(),
  /** Why an otherwise-active mailbox is not being served right now (plan_required,
   *  org_suspended, owner_inactive, entitlement_unverified). Clears itself on reinstatement. */
  pausedReason: z.string().optional(),
  /** This mailbox's share of the org's mirror storage, in bytes. */
  storedBytes: z.number().optional(),
  retentionDays: z.number().int(),
  syncEnabled: z.boolean(),
  lastSyncAt: z.string().nullish(),
  lastSuccessAt: z.string().nullish(),
  createdAt: z.string(),
  capabilities: ExtAccountCapabilities,
});
export type ExtAccountDTO = z.infer<typeof ExtAccountDTO>;

export const ExtAccountsDTO = z.object({
  accounts: z.array(ExtAccountDTO),
  /** What this org's PLAN may connect. */
  entitlements: z.record(z.string(), z.boolean()),
  /** What this DEPLOYMENT has configured (e.g. an OAuth app for Gmail). */
  available: z.record(z.string(), z.boolean()),
});
export type ExtAccountsDTO = z.infer<typeof ExtAccountsDTO>;

export const MailAddr = z.object({ name: z.string().default(""), address: z.string().default("") });
export type MailAddr = z.infer<typeof MailAddr>;

export const UnifiedMailItem = z.object({
  source: MailSource,
  /** Internal: the mail id. External: the external message id. */
  id: z.string(),
  folder: z.string(),
  subject: z.string(),
  snippet: z.string(),
  from: MailAddr,
  at: z.string(),
  isRead: z.boolean(),
  isStarred: z.boolean(),
  hasAttachments: z.boolean(),
  accountId: z.string().optional(),
  accountEmail: z.string().optional(),
  peerUserId: z.string().nullish(),
});
export type UnifiedMailItem = z.infer<typeof UnifiedMailItem>;

export const UnifiedMailPage = z.object({
  items: z.array(UnifiedMailItem),
  nextCursor: z.string().nullable(),
});
export type UnifiedMailPage = z.infer<typeof UnifiedMailPage>;

export const ExtAttachmentDTO = z.object({
  id: z.string().uuid(),
  filename: z.string(),
  contentType: z.string(),
  contentId: z.string().optional(),
  size: z.number(),
  inline: z.boolean(),
  /** The last download-time inspection. "unscanned" means NO scanner has looked —
   *  never a claim that the file is safe. */
  verdict: z.enum([
    "unscanned",
    "clean",
    "infected",
    "blocked_type",
    "type_mismatch",
    "too_large",
    "scan_unavailable",
  ]),
});
export type ExtAttachmentDTO = z.infer<typeof ExtAttachmentDTO>;

export const ExtMessageDTO = z.object({
  id: z.string().uuid(),
  source: z.literal("EXTERNAL"),
  accountId: z.string().uuid(),
  accountEmail: z.string().optional(),
  folder: z.string(),
  from: MailAddr,
  to: z.array(MailAddr).nullable().transform((v) => v ?? []),
  cc: z.array(MailAddr).nullable().transform((v) => v ?? []),
  subject: z.string(),
  snippet: z.string(),
  receivedAt: z.string(),
  isRead: z.boolean(),
  isStarred: z.boolean(),
  isAnswered: z.boolean(),
  hasAttachments: z.boolean(),
  bodyText: z.string(),
  /** Already reduced to an allow-list server-side. Still rendered only inside a
   *  sandboxed, script-less iframe — never injected into the app's own DOM. */
  bodyHtml: z.string(),
  bodyState: z.enum(["full", "headers_only", "failed"]),
  messageId: z.string().optional(),
  attachments: z.array(ExtAttachmentDTO),
});
export type ExtMessageDTO = z.infer<typeof ExtMessageDTO>;

export const ExtOutgoingStatus = z.object({
  id: z.string(),
  accountId: z.string(),
  /** `ambiguous` = the provider may have accepted it but never confirmed; the member decides
   *  whether to send again. `held` = sending is paused for the org; it resumes by itself. */
  status: z.enum(["queued", "sending", "sent", "failed", "ambiguous", "held", "discarded"]),
  attempts: z.number().int(),
  error: z.string().optional(),
  providerCode: z.number().optional(),
  resolution: z.string().optional(),
  sentAt: z.string().nullish(),
  createdAt: z.string(),
});
export type ExtOutgoingStatus = z.infer<typeof ExtOutgoingStatus>;

export interface ConnectImapRequest {
  email: string;
  displayName?: string;
  username: string;
  password: string;
  imapHost: string;
  imapPort: number;
  imapSecurity: "tls" | "starttls";
  smtpHost: string;
  smtpPort: number;
  smtpSecurity: "tls" | "starttls";
}

export const StagedAttachmentDTO = z.object({
  id: z.string().uuid(),
  accountId: z.string().uuid(),
  filename: z.string(),
  contentType: z.string(),
  size: z.number(),
});
export type StagedAttachmentDTO = z.infer<typeof StagedAttachmentDTO>;

export interface ExtSendRequest {
  accountId: string;
  to: MailAddr[];
  cc?: MailAddr[];
  bcc?: MailAddr[];
  subject: string;
  bodyText: string;
  replyToMessageId?: string;
  /** Files uploaded with `uploadExtAttachment`; consumed by this send. */
  attachmentIds?: string[];
  /** Required: a retry of the same compose must be the same send. */
  idempotencyKey: string;
}

export interface UnifiedMailQuery {
  source?: "all" | "internal" | "external";
  folder?: "inbox" | "sent" | "drafts" | "archive" | "trash";
  accountId?: string;
  q?: string;
  unread?: boolean;
  cursor?: string;
  limit?: number;
}
