import { useId, useRef, useState, type FormEvent, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Building2, CheckCircle2, ChevronRight, HeartHandshake, LoaderCircle, Send } from "lucide-react";
import { Button } from "@taskboard/ui";
import type { ApiClient } from "@taskboard/shared";
import { errorText } from "../lib/errorText";
import { Modal } from "./Modal";
import {
  isValidWorkEmail,
  validateOnPremRequest,
  validateCustomizationRequest,
  type OnPremRequest,
  type CustomizationRequest,
  type SupportValidationErrorCode,
} from "./settingsSupportValidation";

export { isValidWorkEmail, validateOnPremRequest, validateCustomizationRequest };
export type { OnPremRequest, CustomizationRequest };

type SettingsApi = Pick<ApiClient, "submitSupportRequest">;
type SupportApi = SettingsApi;

export function SettingsSupport({ api }: { api: SettingsApi }) {
  return (
    <>
      <OnPremOption api={api} />
      <CustomizationOption api={api} />
    </>
  );
}

const INITIAL_ON_PREM: OnPremRequest = {
  organizationName: "",
  workEmail: "",
  contactName: "",
  companySize: "",
  industry: "",
  expectedUsers: "",
  deploymentEnvironment: "",
  technicalRequirements: "",
  securityRequirements: "",
  additionalDetails: "",
};

function OnPremOption({ api }: { api: SettingsApi }) {
  const { t } = useTranslation("settings");
  const [values, setValues] = useState(INITIAL_ON_PREM);
  const [validationError, setValidationError] = useState<SupportValidationErrorCode | null>(null);
  const email = useSupportEmail(api);
  const locked = email.isSending || email.retryPending || email.sent;

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const error = validateOnPremRequest(values);
    setValidationError(error);
    if (error) return;
    void email.submit(
      "BlissWork on-prem deployment request",
      [
        `Organization: ${values.organizationName.trim()}`,
        `Work email: ${values.workEmail.trim()}`,
        `Contact person: ${values.contactName.trim()}`,
        `Company size: ${values.companySize || "Not provided"}`,
        `Industry: ${values.industry.trim() || "Not provided"}`,
        `Expected users: ${values.expectedUsers.trim() || "Not provided"}`,
        `Preferred deployment environment: ${values.deploymentEnvironment || "Not provided"}`,
        "",
        "Infrastructure and technical requirements:",
        values.technicalRequirements.trim(),
        "",
        `Security or compliance requirements: ${values.securityRequirements.trim() || "Not provided"}`,
        "",
        `Additional details: ${values.additionalDetails.trim() || "Not provided"}`,
      ].join("\n"),
    );
  }

  return (
    <SupportPanel
      icon={<Building2 size={18} />}
      title={t("settings:support.onPrem.title")}
      description={t("settings:support.onPrem.description")}
    >
      <form onSubmit={submit} className="space-y-4" noValidate>
        <fieldset disabled={locked} className="grid grid-cols-1 gap-3 sm:grid-cols-2">
          <TextField label={t("settings:support.common.fields.organizationName")} required value={values.organizationName} onChange={(organizationName) => setValues({ ...values, organizationName })} />
          <TextField label={t("settings:support.common.fields.workEmail")} type="email" required value={values.workEmail} onChange={(workEmail) => setValues({ ...values, workEmail })} />
          <TextField label={t("settings:support.common.fields.contactName")} required value={values.contactName} onChange={(contactName) => setValues({ ...values, contactName })} />
          <SelectField label={t("settings:support.onPrem.form.companySize")} value={values.companySize} onChange={(companySize) => setValues({ ...values, companySize })} options={["1-10", "11-50", "51-200", "201-1,000", "1,001+"].map((value) => ({ value, label: value }))} />
          <TextField label={t("settings:support.onPrem.form.industry")} value={values.industry} onChange={(industry) => setValues({ ...values, industry })} />
          <TextField label={t("settings:support.onPrem.form.expectedUsers")} type="number" min="1" step="1" value={values.expectedUsers} onChange={(expectedUsers) => setValues({ ...values, expectedUsers })} />
          <SelectField
            label={t("settings:support.onPrem.form.deploymentEnvironment")}
            value={values.deploymentEnvironment}
            onChange={(deploymentEnvironment) => setValues({ ...values, deploymentEnvironment })}
            options={[
              { value: "On-premises", label: t("settings:support.onPrem.form.deploymentEnvironmentOptions.onPremises") },
              { value: "Private cloud", label: t("settings:support.onPrem.form.deploymentEnvironmentOptions.privateCloud") },
              { value: "Other", label: t("settings:support.onPrem.form.deploymentEnvironmentOptions.other") },
            ]}
          />
          <TextAreaField label={t("settings:support.onPrem.form.technicalRequirements")} required rows={4} value={values.technicalRequirements} onChange={(technicalRequirements) => setValues({ ...values, technicalRequirements })} className="sm:col-span-2" />
          <TextAreaField label={t("settings:support.onPrem.form.securityRequirements")} rows={3} value={values.securityRequirements} onChange={(securityRequirements) => setValues({ ...values, securityRequirements })} className="sm:col-span-2" />
          <TextAreaField label={t("settings:support.onPrem.form.additionalDetails")} rows={3} value={values.additionalDetails} onChange={(additionalDetails) => setValues({ ...values, additionalDetails })} className="sm:col-span-2" />
        </fieldset>
        {validationError && <p role="alert" className="text-sm text-danger">{t(`settings:support.validation.${validationError}`)}</p>}
        <EmailFeedback email={email} />
        <SubmitButton pending={email.isSending} retry={email.retryPending} sent={email.sent} />
        <p className="text-xs text-muted">{t("settings:support.onPrem.form.pricingNote")}</p>
      </form>
    </SupportPanel>
  );
}

const INITIAL_CUSTOMIZATION: CustomizationRequest = {
  organizationName: "",
  workEmail: "",
  contactName: "",
  requestType: "",
  subject: "",
  requirements: "",
  timeline: "",
  budgetUsd: "",
  additionalInformation: "",
};

function CustomizationOption({ api }: { api: SettingsApi }) {
  const { t } = useTranslation("settings");
  const [values, setValues] = useState(INITIAL_CUSTOMIZATION);
  const [validationError, setValidationError] = useState<SupportValidationErrorCode | null>(null);
  const email = useSupportEmail(api);
  const locked = email.isSending || email.retryPending || email.sent;

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const error = validateCustomizationRequest(values);
    setValidationError(error);
    if (error) return;
    void email.submit(
      `BlissWork customization request: ${values.subject.trim()}`,
      [
        `Organization: ${values.organizationName.trim()}`,
        `Work email: ${values.workEmail.trim()}`,
        `Contact person: ${values.contactName.trim()}`,
        `Request type: ${values.requestType}`,
        `Subject: ${values.subject.trim()}`,
        "",
        "Detailed requirements:",
        values.requirements.trim(),
        "",
        `Expected timeline: ${values.timeline.trim() || "Not provided"}`,
        `Budget range (USD): ${values.budgetUsd.trim() || "Not provided"}`,
        "",
        `Additional information: ${values.additionalInformation.trim() || "Not provided"}`,
      ].join("\n"),
    );
  }

  return (
    <SupportPanel
      icon={<HeartHandshake size={18} />}
      title={t("settings:support.customization.title")}
      description={t("settings:support.customization.description")}
    >
      <form onSubmit={submit} className="space-y-4" noValidate>
        <fieldset disabled={locked} className="grid grid-cols-1 gap-3 sm:grid-cols-2">
          <TextField label={t("settings:support.common.fields.organizationName")} required value={values.organizationName} onChange={(organizationName) => setValues({ ...values, organizationName })} />
          <TextField label={t("settings:support.common.fields.workEmail")} type="email" required value={values.workEmail} onChange={(workEmail) => setValues({ ...values, workEmail })} />
          <TextField label={t("settings:support.common.fields.contactName")} required value={values.contactName} onChange={(contactName) => setValues({ ...values, contactName })} />
          <SelectField
            label={t("settings:support.customization.form.requestType")}
            required
            value={values.requestType}
            onChange={(requestType) => setValues({ ...values, requestType })}
            options={[
              { value: "Custom feature", label: t("settings:support.customization.form.requestTypeOptions.customFeature") },
              { value: "UI/UX modification", label: t("settings:support.customization.form.requestTypeOptions.uiUxModification") },
              { value: "Integration", label: t("settings:support.customization.form.requestTypeOptions.integration") },
              { value: "Workflow customization", label: t("settings:support.customization.form.requestTypeOptions.workflowCustomization") },
              { value: "Other", label: t("settings:support.customization.form.requestTypeOptions.other") },
            ]}
          />
          <TextField label={t("settings:support.customization.form.subject")} required value={values.subject} onChange={(subject) => setValues({ ...values, subject })} className="sm:col-span-2" />
          <TextAreaField label={t("settings:support.customization.form.requirements")} required rows={5} value={values.requirements} onChange={(requirements) => setValues({ ...values, requirements })} className="sm:col-span-2" />
          <TextField label={t("settings:support.customization.form.timeline")} value={values.timeline} onChange={(timeline) => setValues({ ...values, timeline })} />
          <TextField label={t("settings:support.customization.form.budget")} value={values.budgetUsd} onChange={(budgetUsd) => setValues({ ...values, budgetUsd })} placeholder={t("settings:support.customization.form.budgetPlaceholder")} />
          <TextAreaField label={t("settings:support.customization.form.additionalInformation")} rows={3} value={values.additionalInformation} onChange={(additionalInformation) => setValues({ ...values, additionalInformation })} className="sm:col-span-2" />
        </fieldset>
        {validationError && <p role="alert" className="text-sm text-danger">{t(`settings:support.validation.${validationError}`)}</p>}
        <EmailFeedback email={email} />
        <SubmitButton pending={email.isSending} retry={email.retryPending} sent={email.sent} />
        <p className="text-xs text-muted">{t("settings:support.customization.form.reviewNote")}</p>
      </form>
    </SupportPanel>
  );
}

function useSupportEmail(api: SupportApi) {
  const [isSending, setIsSending] = useState(false);
  const [retryPending, setRetryPending] = useState(false);
  const [sent, setSent] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const submissionInFlight = useRef(false);

  async function submit(subject: string, bodyText: string) {
    if (submissionInFlight.current) return;
    submissionInFlight.current = true;
    setIsSending(true);
    setError(null);
    try {
      const subjectLine = subject.replace(/[\r\n]+/g, " ").slice(0, 200);
      await api.submitSupportRequest(`${subjectLine}\n\n${bodyText}`);
      setRetryPending(false);
      setSent(true);
    } catch (sendError) {
      // Any rejection here — a validation error, a rate limit, a malformed
      // response, a network failure — means the request was NOT accepted
      // into the transactional pipeline. There is no success path that
      // reaches this catch, so it is always safe to offer a retry.
      setRetryPending(true);
      setError(errorText(sendError));
    } finally {
      submissionInFlight.current = false;
      setIsSending(false);
    }
  }

  return { isSending, retryPending, sent, error, submit };
}

function EmailFeedback({ email }: { email: ReturnType<typeof useSupportEmail> }) {
  const { t } = useTranslation("settings");
  return (
    <>
      {email.error && (
        <p role="alert" className="text-sm text-danger">
          {t("settings:support.common.submitError", { error: email.error })}
        </p>
      )}
      {email.sent && (
        <p role="status" className="flex items-center gap-2 text-sm text-success">
          <CheckCircle2 size={16} /> {t("settings:support.common.submittedStatus")}
        </p>
      )}
    </>
  );
}

function SubmitButton({
  pending,
  retry,
  sent,
}: {
  pending: boolean;
  retry: boolean;
  sent: boolean;
}) {
  const { t } = useTranslation("settings");
  return (
    <Button type="submit" disabled={pending || sent}>
      {pending ? <LoaderCircle size={16} className="animate-spin" /> : <Send size={16} />}
      {pending
        ? t("settings:support.common.submitting")
        : sent
          ? t("settings:support.common.submitted")
          : retry
            ? t("settings:support.common.retrySubmission")
            : t("settings:support.common.submitRequest")}
    </Button>
  );
}

function SupportPanel({
  icon,
  title,
  description,
  children,
}: {
  icon: ReactNode;
  title: string;
  description: string;
  children: ReactNode;
}) {
  const [open, setOpen] = useState(false);
  return (
    <section className="glass h-full overflow-hidden rounded-2xl">
      <button
        type="button"
        onClick={() => setOpen(true)}
        className="flex h-full w-full items-center gap-4 p-4 text-left transition-colors hover:bg-surface-2/40"
      >
        <span className="flex h-10 w-10 shrink-0 items-center justify-center rounded-xl bg-gradient-to-br from-brand-from/15 to-brand-to/15 text-accent-ink">{icon}</span>
        <span className="min-w-0 flex-1">
          <span className="block text-sm font-semibold text-fg">{title}</span>
          <span className="mt-0.5 block text-xs text-muted">{description}</span>
        </span>
        <ChevronRight size={18} className="shrink-0 text-muted" />
      </button>
      <Modal open={open} onClose={() => setOpen(false)} title={title} showClose wide>
        <p className="mb-4 text-sm text-muted">{description}</p>
        {children}
      </Modal>
    </section>
  );
}

function TextField({
  label,
  value,
  onChange,
  required = false,
  type = "text",
  min,
  step,
  placeholder,
  className = "",
}: {
  label: string;
  value: string;
  onChange: (value: string) => void;
  required?: boolean;
  type?: string;
  min?: string;
  step?: string;
  placeholder?: string;
  className?: string;
}) {
  const id = useId();
  return (
    <label htmlFor={id} className={`block text-sm font-medium text-fg ${className}`}>
      {label}{required && <span aria-hidden="true"> *</span>}
      <input
        id={id}
        type={type}
        min={min}
        step={step}
        required={required}
        value={value}
        onChange={(event) => onChange(event.target.value)}
        placeholder={placeholder}
        maxLength={type === "email" ? 254 : 200}
        className="mt-1 w-full rounded-lg border border-border-strong bg-surface px-3 py-2 text-sm text-fg placeholder:text-muted focus:border-accent-ink focus:outline-none"
      />
    </label>
  );
}

function SelectField({
  label,
  value,
  onChange,
  options,
  required = false,
}: {
  label: string;
  value: string;
  onChange: (value: string) => void;
  options: { value: string; label: string }[];
  required?: boolean;
}) {
  const { t } = useTranslation("settings");
  const id = useId();
  return (
    <label htmlFor={id} className="block text-sm font-medium text-fg">
      {label}{required && <span aria-hidden="true"> *</span>}
      <select
        id={id}
        value={value}
        required={required}
        onChange={(event) => onChange(event.target.value)}
        className="mt-1 w-full rounded-lg border border-border-strong bg-surface px-3 py-2 text-sm text-fg focus:border-accent-ink focus:outline-none"
      >
        <option value="">{t("settings:support.common.selectPlaceholder")}</option>
        {options.map((option) => <option key={option.value} value={option.value}>{option.label}</option>)}
      </select>
    </label>
  );
}

function TextAreaField({
  label,
  value,
  onChange,
  required = false,
  rows,
  className = "",
}: {
  label: string;
  value: string;
  onChange: (value: string) => void;
  required?: boolean;
  rows: number;
  className?: string;
}) {
  const id = useId();
  return (
    <label htmlFor={id} className={`block text-sm font-medium text-fg ${className}`}>
      {label}{required && <span aria-hidden="true"> *</span>}
      <textarea
        id={id}
        required={required}
        rows={rows}
        maxLength={10000}
        value={value}
        onChange={(event) => onChange(event.target.value)}
        className="mt-1 w-full resize-y rounded-lg border border-border-strong bg-surface px-3 py-2 text-sm text-fg placeholder:text-muted focus:border-accent-ink focus:outline-none"
      />
    </label>
  );
}
