/**
 * Pure validation helpers for the Settings > Support forms (donation, on-prem
 * deployment, customization request). Split out of SettingsSupport.tsx so the
 * validation logic can be read and tested independently of the form UI.
 *
 * validateOnPremRequest/validateCustomizationRequest return a stable error
 * CODE rather than an English sentence, so this module stays i18n-independent
 * (no useTranslation here) and testable without a React/i18next context. The
 * caller — which already has `t` — renders the code via
 * `t(\`settings:support.validation.${code}\`)`.
 */
export type SupportValidationErrorCode =
  | "organizationNameRequired"
  | "invalidWorkEmail"
  | "contactNameRequired"
  | "expectedUsersInvalid"
  | "technicalRequirementsRequired"
  | "requestTypeRequired"
  | "subjectRequired"
  | "requirementsRequired";
export const DONATION_AMOUNTS_USD = [1, 5, 10, 25] as const;
export const MIN_DONATION_USD = 1;
export const MAX_DONATION_USD = 1_000_000;

/** A USD amount typed by the donor, as whole CENTS. Parsed from the decimal text itself (never `Number * 100`),
 *  so 0.07 or 1.15 cannot drift by a cent. At most two decimals; null when malformed or outside [min, max]
 *  (both in dollars, from GET /donations/config; the defaults are only the contract's own bounds until it is
 *  known). The server enforces the real limits either way. */
export function parseDonationAmountCents(
  input: string,
  max: number = MAX_DONATION_USD,
  min: number = MIN_DONATION_USD,
): number | null {
  const match = /^(\d+)(?:\.(\d{1,2}))?$/.exec(input.trim());
  if (!match) return null;
  const cents = Number(match[1]) * 100 + Number((match[2] ?? "").padEnd(2, "0"));
  if (!Number.isSafeInteger(cents)) return null;
  const minCents = Math.round(min * 100);
  const maxCents = Math.round(max * 100);
  return cents >= minCents && cents <= maxCents ? cents : null;
}

/** The same, as dollars (cents / 100 is the single float conversion, done last, for the request body). */
export function parseDonationAmount(
  input: string,
  max: number = MAX_DONATION_USD,
  min: number = MIN_DONATION_USD,
): number | null {
  const cents = parseDonationAmountCents(input, max, min);
  return cents === null ? null : cents / 100;
}

export function isValidWorkEmail(input: string): boolean {
  const email = input.trim();
  return email.length <= 254 && /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email);
}

export type OnPremRequest = {
  organizationName: string;
  workEmail: string;
  contactName: string;
  companySize: string;
  industry: string;
  expectedUsers: string;
  deploymentEnvironment: string;
  technicalRequirements: string;
  securityRequirements: string;
  additionalDetails: string;
};

export type CustomizationRequest = {
  organizationName: string;
  workEmail: string;
  contactName: string;
  requestType: string;
  subject: string;
  requirements: string;
  timeline: string;
  budgetUsd: string;
  additionalInformation: string;
};

export function validateOnPremRequest(value: OnPremRequest): SupportValidationErrorCode | null {
  if (!value.organizationName.trim()) return "organizationNameRequired";
  if (!isValidWorkEmail(value.workEmail)) return "invalidWorkEmail";
  if (!value.contactName.trim()) return "contactNameRequired";
  if (value.expectedUsers.trim() && (!/^\d+$/.test(value.expectedUsers) || Number(value.expectedUsers) < 1)) {
    return "expectedUsersInvalid";
  }
  if (!value.technicalRequirements.trim()) return "technicalRequirementsRequired";
  return null;
}

export function validateCustomizationRequest(value: CustomizationRequest): SupportValidationErrorCode | null {
  if (!value.organizationName.trim()) return "organizationNameRequired";
  if (!isValidWorkEmail(value.workEmail)) return "invalidWorkEmail";
  if (!value.contactName.trim()) return "contactNameRequired";
  if (!value.requestType.trim()) return "requestTypeRequired";
  if (!value.subject.trim()) return "subjectRequired";
  if (!value.requirements.trim()) return "requirementsRequired";
  return null;
}
