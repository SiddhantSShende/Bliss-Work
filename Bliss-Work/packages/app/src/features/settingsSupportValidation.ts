/**
 * Pure validation helpers for the Settings > Support forms (on-prem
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
