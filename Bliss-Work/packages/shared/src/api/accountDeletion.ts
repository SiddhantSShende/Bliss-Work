/**
 * Self-service account deletion (Microsoft Store audit finding MSA-10) — wire shapes shared by the web, desktop and
 * mobile clients. Server side: services/auth-svc/app/routes/account_deletion*.py; behaviour spec:
 * docs/legal/ACCOUNT_DELETION_BEHAVIOUR.md.
 */
import { z } from "zod";

/** The phrase the person types to confirm. The server checks it too; the preflight also returns it. */
export const ACCOUNT_DELETION_PHRASE = "DELETE MY ACCOUNT";

/** Why a workspace stops the deletion. The wording is the client's (localised); the server only names the reason. */
export const AccountDeletionBlockerReason = z.enum([
  "owner_transfer_required",
  "last_admin",
  "sole_member",
  "workspace_deletion_pending",
]);
export type AccountDeletionBlockerReason = z.infer<typeof AccountDeletionBlockerReason>;

export const AccountDeletionBlocker = z.object({
  reason: AccountDeletionBlockerReason,
  orgId: z.string(),
  orgName: z.string(),
});
export type AccountDeletionBlocker = z.infer<typeof AccountDeletionBlocker>;

export const AccountDeletionPreflight = z.object({
  canDelete: z.boolean(),
  /** An authenticator code (or backup code) will be required next to the password. */
  mfaRequired: z.boolean(),
  confirmationPhrase: z.string().default(ACCOUNT_DELETION_PHRASE),
  blockers: z.array(AccountDeletionBlocker).default([]),
});
export type AccountDeletionPreflight = z.infer<typeof AccountDeletionPreflight>;

export interface DeleteAccountRequest {
  password: string;
  totpCode?: string;
  backupCode?: string;
  /** The typed phrase, as typed (the server tolerates case and spacing). */
  confirmation: string;
}

/** `ApiError.domainCode` values the endpoint can answer with (409 carries `details.blockers`). */
export const ACCOUNT_DELETION_CODES = {
  blocked: "ACCOUNT_DELETION_BLOCKED",
  mfaRequired: "ACCOUNT_DELETION_MFA_REQUIRED",
  confirmation: "ACCOUNT_DELETION_CONFIRMATION",
  notAllowed: "ACCOUNT_DELETION_NOT_ALLOWED",
} as const;
