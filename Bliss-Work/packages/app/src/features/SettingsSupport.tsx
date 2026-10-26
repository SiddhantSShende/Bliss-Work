import { useEffect, useId, useRef, useState, type FormEvent, type ReactNode } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Building2, CheckCircle2, ChevronDown, CreditCard, HeartHandshake, LoaderCircle, Send } from "lucide-react";
import { Button } from "@taskboard/ui";
import type { ApiClient, BillingDonationDTO } from "@taskboard/shared";
import { openRazorpayCheckout } from "../lib/razorpayCheckout";
import { errorText } from "../lib/errorText";

const SUPPORT_EMAIL = "siddhant.shende@consultrnr.com";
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

type SupportApi = Pick<ApiClient, "createMailDraft" | "sendMail">;

type SettingsApi = SupportApi & Pick<
  ApiClient,
  "billingInitiateDonation" | "billingGetDonation" | "billingConfirmDonation"
>;

type SettingsSupportProps = {
  api: SettingsApi;
  billingConfigured: boolean;
};

export function SettingsSupport({ api, billingConfigured }: SettingsSupportProps) {
  return (
    <div className="space-y-4">
      <DonationOption api={api} billingConfigured={billingConfigured} />
      <OnPremOption api={api} />
      <CustomizationOption api={api} />
    </div>
  );
}

function DonationOption({
  api,
  billingConfigured,
}: {
  api: SettingsApi;
  billingConfigured: boolean;
}) {
  const [choice, setChoice] = useState<string>("1");
  const [customAmount, setCustomAmount] = useState("");
  const [donation, setDonation] = useState<BillingDonationDTO | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const [checkoutError, setCheckoutError] = useState<string | null>(null);
  const [checkoutDismissed, setCheckoutDismissed] = useState(false);
  const idempotencyKey = useRef<string | null>(null);
  const submissionInFlight = useRef(false);
  const queryClient = useQueryClient();
  const donationQuery = useQuery({
    queryKey: ["settingsDonation", donation?.id ?? "none"],
    queryFn: () => api.billingGetDonation(donation!.id),
    enabled: Boolean(donation?.id),
    refetchInterval: (query) => (query.state.data?.status === "pending" ? 4000 : false),
  });
  const currentDonation = donationQuery.data ?? donation;
  const amount = choice === "custom" ? parseDonationAmount(customAmount) : parseDonationAmount(choice);
  const pendingDonation = currentDonation?.status === "pending" ? currentDonation : null;

  async function launchCheckout(target: BillingDonationDTO) {
    if (!target.gatewayOrderId || !target.razorpayKeyId) {
      setCheckoutError("Donation checkout is unavailable right now. Please try again later.");
      return;
    }
    setCheckoutError(null);
    setCheckoutDismissed(false);
    try {
      await openRazorpayCheckout({
        key: target.razorpayKeyId,
        order_id: target.gatewayOrderId,
        amount: target.amountInrPaise,
        currency: "INR",
        name: "BlissWork",
        handler: (response) => {
          void api.billingConfirmDonation(target.id, {
            razorpayOrderId: response.razorpay_order_id,
            razorpayPaymentId: response.razorpay_payment_id,
            razorpaySignature: response.razorpay_signature,
          }).then((confirmed) => {
            setDonation(confirmed);
            queryClient.setQueryData(["settingsDonation", target.id], confirmed);
          }).catch((error: unknown) => {
            setCheckoutError(`Payment confirmation is pending. ${errorText(error)}`);
          });
        },
        modal: { ondismiss: () => setCheckoutDismissed(true) },
      });
    } catch {
      setCheckoutError("Could not open payment checkout. Please try again.");
    }
  }

  async function submitDonation(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!amount || !billingConfigured || submissionInFlight.current || pendingDonation) return;
    submissionInFlight.current = true;
    setSubmitting(true);
    setCheckoutError(null);
    idempotencyKey.current ??= globalThis.crypto.randomUUID();
    try {
      const created = await api.billingInitiateDonation(amount, idempotencyKey.current);
      setDonation(created);
      if (created.status === "pending") await launchCheckout(created);
      else idempotencyKey.current = null;
    } catch (error) {
      setCheckoutError(`Could not start your donation. ${errorText(error)}`);
    } finally {
      submissionInFlight.current = false;
      setSubmitting(false);
    }
  }

  useEffect(() => {
    if (currentDonation?.status === "completed" || currentDonation?.status === "failed") {
      idempotencyKey.current = null;
    }
  }, [currentDonation?.status]);

  return (
    <SupportPanel
      icon={<HeartHandshake size={18} />}
      title="Donate to BlissWork"
      description="Support the continued development of BlissWork."
    >
      <form onSubmit={submitDonation} className="space-y-4">
        <fieldset disabled={!billingConfigured || Boolean(pendingDonation) || submitting}>
          <legend className="mb-2 text-sm font-medium text-fg">Choose a donation amount (USD)</legend>
          <div className="grid grid-cols-2 gap-2 sm:grid-cols-5">
            {DONATION_AMOUNTS_USD.map((suggestion) => (
              <label
                key={suggestion}
                className={`flex cursor-pointer items-center justify-center rounded-lg border px-3 py-2 text-sm font-semibold transition-colors ${
                  choice === String(suggestion)
                    ? "border-accent bg-accent-soft text-accent"
                    : "border-border bg-surface text-fg hover:bg-surface-2"
                }`}
              >
                <input
                  className="sr-only"
                  type="radio"
                  name="donation-amount"
                  value={suggestion}
                  checked={choice === String(suggestion)}
                  onChange={() => setChoice(String(suggestion))}
                />
                ${suggestion}
              </label>
            ))}
            <label
              className={`flex cursor-pointer items-center justify-center rounded-lg border px-3 py-2 text-sm font-semibold transition-colors ${
                choice === "custom"
                  ? "border-accent bg-accent-soft text-accent"
                  : "border-border bg-surface text-fg hover:bg-surface-2"
              }`}
            >
              <input
                className="sr-only"
                type="radio"
                name="donation-amount"
                value="custom"
                checked={choice === "custom"}
                onChange={() => setChoice("custom")}
              />
              Custom
            </label>
          </div>
          {choice === "custom" && (
            <label className="mt-3 block max-w-xs text-sm font-medium text-fg">
              Custom amount in USD
              <span className="mt-1 flex items-center rounded-lg border border-border bg-surface px-3 focus-within:border-accent">
                <span aria-hidden="true" className="text-muted">$</span>
                <input
                  type="number"
                  min="1"
                  max={MAX_DONATION_USD}
                  step="0.01"
                  inputMode="decimal"
                  value={customAmount}
                  onChange={(event) => setCustomAmount(event.target.value)}
                  aria-label="Custom donation amount in USD"
                  aria-invalid={Boolean(customAmount) && amount === null}
                  className="w-full bg-transparent px-2 py-2 text-fg outline-none"
                />
              </span>
              <span className="mt-1 block text-xs font-normal text-muted">Minimum $1.00; maximum $1,000,000.00.</span>
            </label>
          )}
        </fieldset>
        {!billingConfigured && (
          <p role="status" className="text-sm text-amber-600">
            Online donations are temporarily unavailable.
          </p>
        )}
        {choice === "custom" && customAmount && amount === null && (
          <p role="alert" className="text-sm text-red-500">
            Enter a valid USD amount from $1.00 to $1,000,000.00, using up to two decimal places.
          </p>
        )}
        {checkoutError && <p role="alert" className="text-sm text-red-500">{checkoutError}</p>}
        {donationQuery.isError && pendingDonation && (
          <div className="flex flex-wrap items-center gap-2 text-sm">
            <p role="alert" className="text-red-500">Unable to refresh donation status.</p>
            <Button type="button" variant="subtle" size="sm" onClick={() => void donationQuery.refetch()}>
              Check again
            </Button>
          </div>
        )}
        {currentDonation?.status === "completed" && (
          <p role="status" className="flex items-center gap-2 text-sm text-emerald-500">
            <CheckCircle2 size={16} /> Thank you. Your {formatUsd(currentDonation.amountUsd)} donation is confirmed.
          </p>
        )}
        {currentDonation?.status === "failed" && (
          <p role="alert" className="text-sm text-red-500">The payment was not completed. You can try again.</p>
        )}
        {pendingDonation && (
          <div className="flex flex-wrap items-center gap-3 text-sm">
            <span role="status" className="text-muted">
              {checkoutDismissed
                ? "Checkout closed. Payment status is being verified."
                : "Waiting for payment confirmation…"}
            </span>
            <Button type="button" variant="subtle" size="sm" onClick={() => void launchCheckout(pendingDonation)}>
              Resume payment
            </Button>
          </div>
        )}
        <Button type="submit" disabled={!billingConfigured || !amount || submitting || Boolean(pendingDonation)}>
          {submitting ? <LoaderCircle size={16} className="animate-spin" /> : <CreditCard size={16} />}
          {submitting ? "Starting checkout…" : `Donate ${amount ? formatUsd(amount) : ""}`}
        </Button>
        <p className="text-xs text-muted">Checkout will show the converted INR payment amount.</p>
      </form>
    </SupportPanel>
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
  const [values, setValues] = useState(INITIAL_ON_PREM);
  const [validationError, setValidationError] = useState<string | null>(null);
  const email = useSupportEmail(api);
  const locked = email.isSending || email.retryPending || email.sent || email.deliveryFailed;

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
      title="Request On-Prem Deployment"
      description="Discuss a paid deployment on infrastructure managed by your organization."
    >
      <form onSubmit={submit} className="space-y-4" noValidate>
        <fieldset disabled={locked} className="grid grid-cols-1 gap-3 sm:grid-cols-2">
          <TextField label="Organization name" required value={values.organizationName} onChange={(organizationName) => setValues({ ...values, organizationName })} />
          <TextField label="Work email" type="email" required value={values.workEmail} onChange={(workEmail) => setValues({ ...values, workEmail })} />
          <TextField label="Contact person's name" required value={values.contactName} onChange={(contactName) => setValues({ ...values, contactName })} />
          <SelectField label="Company size" value={values.companySize} onChange={(companySize) => setValues({ ...values, companySize })} options={["1-10", "11-50", "51-200", "201-1,000", "1,001+"]} />
          <TextField label="Industry" value={values.industry} onChange={(industry) => setValues({ ...values, industry })} />
          <TextField label="Expected number of users" type="number" min="1" step="1" value={values.expectedUsers} onChange={(expectedUsers) => setValues({ ...values, expectedUsers })} />
          <SelectField label="Preferred deployment environment" value={values.deploymentEnvironment} onChange={(deploymentEnvironment) => setValues({ ...values, deploymentEnvironment })} options={["On-premises", "Private cloud", "Other"]} />
          <TextAreaField label="Infrastructure and technical requirements" required rows={4} value={values.technicalRequirements} onChange={(technicalRequirements) => setValues({ ...values, technicalRequirements })} className="sm:col-span-2" />
          <TextAreaField label="Security or compliance requirements (optional)" rows={3} value={values.securityRequirements} onChange={(securityRequirements) => setValues({ ...values, securityRequirements })} className="sm:col-span-2" />
          <TextAreaField label="Additional details (optional)" rows={3} value={values.additionalDetails} onChange={(additionalDetails) => setValues({ ...values, additionalDetails })} className="sm:col-span-2" />
        </fieldset>
        {validationError && <p role="alert" className="text-sm text-red-500">{validationError}</p>}
        <EmailFeedback email={email} />
        <SubmitButton pending={email.isSending} retry={email.retryPending} sent={email.sent} blocked={email.deliveryFailed} />
        <p className="text-xs text-muted">Pricing depends on deployment requirements and will be discussed after review.</p>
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
  const [values, setValues] = useState(INITIAL_CUSTOMIZATION);
  const [validationError, setValidationError] = useState<string | null>(null);
  const email = useSupportEmail(api);
  const locked = email.isSending || email.retryPending || email.sent || email.deliveryFailed;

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
      title="Customizable Support"
      description="Request custom development, integrations, or feature modifications. Work may be chargeable."
    >
      <form onSubmit={submit} className="space-y-4" noValidate>
        <fieldset disabled={locked} className="grid grid-cols-1 gap-3 sm:grid-cols-2">
          <TextField label="Organization name" required value={values.organizationName} onChange={(organizationName) => setValues({ ...values, organizationName })} />
          <TextField label="Work email" type="email" required value={values.workEmail} onChange={(workEmail) => setValues({ ...values, workEmail })} />
          <TextField label="Contact person's name" required value={values.contactName} onChange={(contactName) => setValues({ ...values, contactName })} />
          <SelectField label="Request type" required value={values.requestType} onChange={(requestType) => setValues({ ...values, requestType })} options={["Custom feature", "UI/UX modification", "Integration", "Workflow customization", "Other"]} />
          <TextField label="Subject" required value={values.subject} onChange={(subject) => setValues({ ...values, subject })} className="sm:col-span-2" />
          <TextAreaField label="Detailed requirements" required rows={5} value={values.requirements} onChange={(requirements) => setValues({ ...values, requirements })} className="sm:col-span-2" />
          <TextField label="Expected timeline (optional)" value={values.timeline} onChange={(timeline) => setValues({ ...values, timeline })} />
          <TextField label="Budget range in USD (optional)" value={values.budgetUsd} onChange={(budgetUsd) => setValues({ ...values, budgetUsd })} placeholder="e.g. $1,000–$5,000" />
          <TextAreaField label="Additional information (optional)" rows={3} value={values.additionalInformation} onChange={(additionalInformation) => setValues({ ...values, additionalInformation })} className="sm:col-span-2" />
        </fieldset>
        {validationError && <p role="alert" className="text-sm text-red-500">{validationError}</p>}
        <EmailFeedback email={email} />
        <SubmitButton pending={email.isSending} retry={email.retryPending} sent={email.sent} blocked={email.deliveryFailed} />
        <p className="text-xs text-muted">Requests are reviewed before any implementation, timeline, or pricing is confirmed.</p>
      </form>
    </SupportPanel>
  );
}

function useSupportEmail(api: SupportApi) {
  const [isSending, setIsSending] = useState(false);
  const [retryPending, setRetryPending] = useState(false);
  const [sent, setSent] = useState(false);
  const [deliveryFailed, setDeliveryFailed] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const draftId = useRef<string | null>(null);
  const submissionInFlight = useRef(false);

  async function submit(subject: string, bodyText: string) {
    if (submissionInFlight.current) return;
    submissionInFlight.current = true;
    setIsSending(true);
    setError(null);
    try {
      if (!draftId.current) {
        const draft = await api.createMailDraft();
        draftId.current = draft.mailId;
      }
      const mailId = draftId.current;
      if (!mailId) throw new Error("The email draft could not be created.");
      const result = await api.sendMail(
        mailId,
        { to: [SUPPORT_EMAIL], subject: subject.replace(/[\r\n]+/g, " ").slice(0, 200), bodyText },
        mailId,
      );
      if (result.queuedExternal < 1) {
        draftId.current = null;
        setDeliveryFailed(true);
        setError("The support email was not queued. Please use the Contact us email address instead.");
        return;
      }
      draftId.current = null;
      setRetryPending(false);
      setSent(true);
    } catch (sendError) {
      setRetryPending(Boolean(draftId.current));
      setError(`We couldn't submit this request. ${errorText(sendError)}`);
    } finally {
      submissionInFlight.current = false;
      setIsSending(false);
    }
  }

  return { isSending, retryPending, sent, deliveryFailed, error, submit };
}

function EmailFeedback({ email }: { email: ReturnType<typeof useSupportEmail> }) {
  return (
    <>
      {email.error && <p role="alert" className="text-sm text-red-500">{email.error}</p>}
      {email.sent && (
        <p role="status" className="flex items-center gap-2 text-sm text-emerald-500">
          <CheckCircle2 size={16} /> Request submitted and queued for email delivery.
        </p>
      )}
    </>
  );
}

function SubmitButton({
  pending,
  retry,
  sent,
  blocked,
}: {
  pending: boolean;
  retry: boolean;
  sent: boolean;
  blocked: boolean;
}) {
  return (
    <Button type="submit" disabled={pending || sent || blocked}>
      {pending ? <LoaderCircle size={16} className="animate-spin" /> : <Send size={16} />}
      {pending
        ? "Submitting…"
        : sent
          ? "Submitted"
          : blocked
            ? "Unable to submit"
            : retry
              ? "Retry submission"
              : "Submit request"}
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
  const panelId = useId();
  const [open, setOpen] = useState(false);
  return (
    <section className="glass overflow-hidden rounded-2xl border border-border/60">
      <button
        type="button"
        aria-expanded={open}
        aria-controls={panelId}
        onClick={() => setOpen((value) => !value)}
        className="flex w-full items-start gap-4 p-4 text-left transition-colors hover:bg-surface-2/40"
      >
        <span className="flex h-10 w-10 shrink-0 items-center justify-center rounded-xl bg-surface-2 text-accent">{icon}</span>
        <span className="min-w-0 flex-1">
          <span className="block text-sm font-semibold text-fg">{title}</span>
          <span className="mt-0.5 block text-xs text-muted">{description}</span>
        </span>
        <ChevronDown size={18} className={`mt-1 shrink-0 text-muted transition-transform ${open ? "rotate-180" : ""}`} />
      </button>
      {open && <div id={panelId} className="border-t border-border/60 p-4">{children}</div>}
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
        className="mt-1 w-full rounded-lg border border-border bg-surface px-3 py-2 text-sm text-fg placeholder:text-muted focus:border-accent focus:outline-none"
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
  options: string[];
  required?: boolean;
}) {
  const id = useId();
  return (
    <label htmlFor={id} className="block text-sm font-medium text-fg">
      {label}{required && <span aria-hidden="true"> *</span>}
      <select
        id={id}
        value={value}
        required={required}
        onChange={(event) => onChange(event.target.value)}
        className="mt-1 w-full rounded-lg border border-border bg-surface px-3 py-2 text-sm text-fg focus:border-accent focus:outline-none"
      >
        <option value="">Select…</option>
        {options.map((option) => <option key={option} value={option}>{option}</option>)}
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
        className="mt-1 w-full resize-y rounded-lg border border-border bg-surface px-3 py-2 text-sm text-fg placeholder:text-muted focus:border-accent focus:outline-none"
      />
    </label>
  );
}

function formatUsd(value: string | number): string {
  return new Intl.NumberFormat("en-US", { style: "currency", currency: "USD" }).format(Number(value));
}
