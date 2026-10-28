/**
 * Pure validation helpers for the Settings > Support forms (donation, on-prem
 * deployment, customization request). Split out of SettingsSupport.tsx so the
 * validation logic can be read and tested independently of the form UI.
 */
export const DONATION_AMOUNTS_USD = [1, 5, 10, 25] as const;
export const MAX_DONATION_USD = 1_000_000;

export function parseDonationAmount(input: string): number | null {
  const normalized = input.trim();
  if (!/^\d+(?:\.\d{1,2})?$/.test(normalized)) return null;
  const amount = Number(normalized);
  return Number.isFinite(amount) && amount >= 1 && amount <= MAX_DONATION_USD ? amount : null;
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

export function validateOnPremRequest(value: OnPremRequest): string | null {
  if (!value.organizationName.trim()) return "Organization name is required.";
  if (!isValidWorkEmail(value.workEmail)) return "Enter a valid work email address.";
  if (!value.contactName.trim()) return "Contact person's name is required.";
  if (value.expectedUsers.trim() && (!/^\d+$/.test(value.expectedUsers) || Number(value.expectedUsers) < 1)) {
    return "Expected number of users must be a positive whole number.";
  }
  if (!value.technicalRequirements.trim()) return "Infrastructure and technical requirements are required.";
  return null;
}

export function validateCustomizationRequest(value: CustomizationRequest): string | null {
  if (!value.organizationName.trim()) return "Organization name is required.";
  if (!isValidWorkEmail(value.workEmail)) return "Enter a valid work email address.";
  if (!value.contactName.trim()) return "Contact person's name is required.";
  if (!value.requestType.trim()) return "Choose a request type.";
  if (!value.subject.trim()) return "Subject is required.";
  if (!value.requirements.trim()) return "Detailed requirements are required.";
  return null;
}
