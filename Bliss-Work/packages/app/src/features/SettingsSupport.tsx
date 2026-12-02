import { useEffect, useId, useRef, useState, type FormEvent, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Building2, CheckCircle2, ChevronRight, CreditCard, HeartHandshake, LoaderCircle, Send } from "lucide-react";
import { Button } from "@taskboard/ui";
import type { ApiClient, BillingDonationCheckoutDTO, BillingDonationDTO } from "@taskboard/shared";
import { errorText } from "../lib/errorText";
import {
  loadRazorpayCheckout,
  RazorpayLoadError,
  type RazorpayConstructor,
  type RazorpaySuccessResponse,
} from "../lib/razorpayCheckout";
import { Modal } from "./Modal";
import { DonationHistory, DonationReceipt, formatMoney } from "./SettingsDonationParts";
import {
  DONATION_AMOUNTS_USD,
  MAX_DONATION_USD,
  MIN_DONATION_USD,
  parseDonationAmount,
  parseDonationAmountCents,
  isValidWorkEmail,
  validateOnPremRequest,
  validateCustomizationRequest,
  type OnPremRequest,
  type CustomizationRequest,
  type SupportValidationErrorCode,
} from "./settingsSupportValidation";

export {
  DONATION_AMOUNTS_USD,
  MAX_DONATION_USD,
  parseDonationAmount,
  parseDonationAmountCents,
  isValidWorkEmail,
  validateOnPremRequest,
  validateCustomizationRequest,
};
export type { OnPremRequest, CustomizationRequest };

type SupportApi = Pick<ApiClient, "submitSupportRequest">;

type SettingsApi = SupportApi & Pick<
  ApiClient,
  | "billingDonationConfig"
  | "billingInitiateDonation"
  | "billingCheckoutDonation"
  | "billingVerifyDonation"
  | "billingRefreshDonation"
  | "billingCancelDonation"
  | "billingListDonations"
  | "billingDonationReceipt"
>;

/** After Checkout reports a payment we poll the backend (which re-syncs from Razorpay), starting at `intervalMs`
 *  and backing off by 1.5x per attempt up to 4x that, for at most `maxMs`, and then stop and tell the donor the
 *  history will update once the payment is confirmed. */
export type DonationPolling = { intervalMs: number; maxMs: number };
const DEFAULT_POLLING: DonationPolling = { intervalMs: 3000, maxMs: 60_000 };

type SettingsSupportProps = {
  api: SettingsApi;
  billingConfigured: boolean;
  /** Poll cadence override (tests only; the defaults are 3 s for 60 s). */
  polling?: DonationPolling;
};

/** `key` names a `settings:support.donate.form.*` key; `detail` is the raw,
 *  untranslatable backend/network message interpolated into it as `{{error}}`. */
type DonationError = { key: string; detail?: string };

export function SettingsSupport({ api, billingConfigured, polling = DEFAULT_POLLING }: SettingsSupportProps) {
  return (
    <>
      <DonationOption api={api} billingConfigured={billingConfigured} polling={polling} />
      <OnPremOption api={api} />
      <CustomizationOption api={api} />
    </>
  );
}

const statusOf = (error: unknown): number | undefined =>
  typeof error === "object" && error !== null ? (error as { status?: number }).status : undefined;
/** billing-svc's own machine code (DONATIONS_NOT_CONFIGURED, DONATION_PROVIDER_UNAVAILABLE, ...). */
const domainCodeOf = (error: unknown): string | undefined =>
  typeof error === "object" && error !== null ? (error as { domainCode?: string }).domainCode : undefined;

/** Why Donate is off, from GET /donations/config `reason`. Never a guess: an unknown reason is the generic text. */
const UNAVAILABLE_KEYS: Record<string, string> = {
  not_configured: "unavailableNotConfigured",
  disabled: "unavailableDisabled",
  live_not_authorised: "unavailableNotOpen",
};

/** Where the donation flow is. Only the BACKEND can move it to "success" (a verify/refresh answer of
 *  `completed`); Checkout's own browser callbacks only ever move it towards "verifying". */
type Phase =
  | "idle"
  | "starting" // creating the donation / order and loading checkout.js
  | "checkout" // Razorpay Checkout is open
  | "verifying" // Checkout reported a payment; waiting for the backend's verdict
  | "cancelling" // Checkout was dismissed; asking the backend
  | "pending" // the backend has not confirmed yet; polling
  | "timeout" // polling gave up; the history will update when confirmed
  | "success" // the backend reports a final, paid state
  | "failed"
  | "cancelled";

/** One opening of Checkout. Callbacks from an older attempt are ignored (they compare by identity). */
type Attempt = { donationId: string; paid: boolean; failed: boolean; closed: boolean };

const CHECKOUT_THEME_COLOR = "#4f46e5";
const BUSY_PHASES: ReadonlySet<Phase> = new Set(["starting", "checkout", "verifying", "cancelling", "pending"]);
// Any other status is final for this attempt (`completed`, and the post-payment `partially_refunded`,
// `refunded` and `disputed`, all mean a settled payment).
const WAITING_STATUSES: ReadonlySet<string> = new Set(["pending", "processing"]);
// The statuses billing-svc accepts a checkout for (anything else is already decided).
const PAYABLE_STATUSES: ReadonlySet<string> = new Set(["pending", "processing", "failed"]);

function DonationOption({
  api,
  billingConfigured,
  polling,
}: {
  api: SettingsApi;
  billingConfigured: boolean;
  polling: DonationPolling;
}) {
  const [choice, setChoice] = useState<string>(String(DONATION_AMOUNTS_USD[0]));
  const [customAmount, setCustomAmount] = useState("");
  const [phase, setPhase] = useState<Phase>("idle");
  const [error, setError] = useState<DonationError | null>(null);
  // The last donation the backend reported for the attempt in progress (drives the receipt panel).
  const [donation, setDonation] = useState<BillingDonationDTO | null>(null);
  const [pollingId, setPollingId] = useState<string | null>(null);
  // One key per distinct amount: retrying the SAME donation reuses it (so a double click or a lost response
  // never creates two donations); changing the amount needs a new one. It is dropped once the donation reaches
  // a final state, so the next donation is a new one.
  const idempotency = useRef<{ cents: number; key: string } | null>(null);
  const inFlight = useRef(false);
  const attemptRef = useRef<Attempt | null>(null);
  const queryClient = useQueryClient();
  const { t } = useTranslation("settings");

  const config = useQuery({
    queryKey: ["donationConfig"],
    queryFn: () => api.billingDonationConfig(),
    enabled: billingConfigured,
    staleTime: 60_000,
    retry: false,
  });

  const presets: readonly number[] = config.data?.presetsUsd.length ? config.data.presetsUsd : DONATION_AMOUNTS_USD;
  const min = config.data?.minUsd ?? MIN_DONATION_USD;
  const max = config.data?.maxUsd ?? MAX_DONATION_USD;
  const maxLabel = new Intl.NumberFormat(undefined, { maximumFractionDigits: 0 }).format(max);
  const minLabel = min.toFixed(2);
  const effectiveChoice = choice === "custom" || presets.some((p) => String(p) === choice) ? choice : String(presets[0]);
  const cents = parseDonationAmountCents(choice === "custom" ? customAmount : effectiveChoice, max, min);
  const amount = cents === null ? null : cents / 100;

  const donationsEnabled = billingConfigured && config.data?.enabled === true;
  const unavailableKey: string | null =
    !billingConfigured || config.isError
      ? "unavailable"
      : config.data !== undefined && !config.data.enabled
        ? (UNAVAILABLE_KEYS[config.data.reason ?? ""] ?? "unavailable")
        : null;
  const locked = BUSY_PHASES.has(phase);

  /** The backend's answer is the only thing that decides what the donor sees. Returns whether it is still open. */
  function applyResult(result: BillingDonationDTO): "waiting" | "final" {
    setDonation(result);
    if (WAITING_STATUSES.has(result.status)) {
      setPhase("pending");
      setPollingId(result.id);
      return "waiting";
    }
    void queryClient.invalidateQueries({ queryKey: ["settingsDonations"] });
    if (result.status === "failed") {
      setPhase("failed"); // the backend allows another attempt on the same donation, so keep the key
    } else if (result.status === "cancelled") {
      idempotency.current = null;
      setPhase("cancelled");
    } else {
      idempotency.current = null;
      setPhase("success");
    }
    return "final";
  }
  const applyRef = useRef(applyResult);
  applyRef.current = applyResult;

  // Bounded polling while the backend has not confirmed: re-sync every `intervalMs` until `maxMs`.
  useEffect(() => {
    if (phase !== "pending" || !pollingId) return;
    let stopped = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const startedAt = Date.now();
    let attempt = 0;
    const nextDelay = () => Math.min(polling.intervalMs * 1.5 ** attempt++, polling.intervalMs * 4);
    const tick = async () => {
      try {
        const result = await api.billingRefreshDonation(pollingId);
        if (stopped) return;
        if (applyRef.current(result) === "final") return;
      } catch {
        if (stopped) return; // a failed poll is not a verdict; keep asking until the time is up
      }
      if (Date.now() - startedAt >= polling.maxMs) {
        setPhase("timeout");
        void queryClient.invalidateQueries({ queryKey: ["settingsDonations"] });
        return;
      }
      timer = setTimeout(() => void tick(), nextDelay());
    };
    timer = setTimeout(() => void tick(), nextDelay());
    return () => {
      stopped = true;
      clearTimeout(timer);
    };
  }, [phase, pollingId, api, polling.intervalMs, polling.maxMs, queryClient]);

  async function submitDonation(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (cents === null || !donationsEnabled || inFlight.current || locked) return;
    inFlight.current = true;
    setPhase("starting");
    setError(null);
    setDonation(null);
    if (idempotency.current?.cents !== cents) idempotency.current = { cents, key: globalThis.crypto.randomUUID() };
    try {
      const created = await api.billingInitiateDonation(cents / 100, idempotency.current.key);
      if (!PAYABLE_STATUSES.has(created.status)) {
        // The same key returned a donation that already moved on (paid, cancelled, ...): show what the backend
        // says instead of opening Checkout for it. The next attempt starts a new donation.
        applyResult(created);
        idempotency.current = null;
        return;
      }
      const checkout = await api.billingCheckoutDonation(created.id);
      const Razorpay = await loadRazorpayCheckout();
      openCheckout(Razorpay, created.id, checkout);
    } catch (failure) {
      setPhase("idle");
      explainStartFailure(failure, cents);
    } finally {
      inFlight.current = false;
    }
  }

  function openCheckout(Razorpay: RazorpayConstructor, donationId: string, checkout: BillingDonationCheckoutDTO) {
    const attempt: Attempt = { donationId, paid: false, failed: false, closed: false };
    attemptRef.current = attempt;
    const prefill: { name?: string; email?: string } = {};
    if (checkout.prefill.name) prefill.name = checkout.prefill.name;
    if (checkout.prefill.email) prefill.email = checkout.prefill.email;
    const instance = new Razorpay({
      key: checkout.keyId,
      order_id: checkout.orderId,
      amount: checkout.amountMinor,
      currency: checkout.currency,
      name: checkout.name,
      description: checkout.description,
      prefill,
      theme: { color: CHECKOUT_THEME_COLOR },
      handler: (response) => void onCheckoutPaid(attempt, response),
      modal: { ondismiss: () => void onCheckoutDismissed(attempt) },
    });
    instance.on("payment.failed", () => onCheckoutFailed(attempt));
    setPhase("checkout");
    instance.open();
  }

  /** Checkout says the donor paid. That is a claim, not a fact: the backend verifies it with Razorpay. */
  async function onCheckoutPaid(attempt: Attempt, response: RazorpaySuccessResponse) {
    if (attemptRef.current !== attempt) return;
    attempt.paid = true;
    setPhase("verifying");
    setError(null);
    try {
      applyResult(
        await api.billingVerifyDonation(attempt.donationId, {
          razorpayOrderId: response.razorpay_order_id,
          razorpayPaymentId: response.razorpay_payment_id,
          razorpaySignature: response.razorpay_signature,
        }),
      );
    } catch (failure) {
      // Not verified (yet): never a success. Keep asking the backend, which re-checks with Razorpay itself.
      if (statusOf(failure) === 400) setError({ key: "verifyFailed" });
      setPhase("pending");
      setPollingId(attempt.donationId);
    }
  }

  /** A failed attempt inside Checkout: the donor may retry there, so the window stays open; the backend is told. */
  function onCheckoutFailed(attempt: Attempt) {
    if (attemptRef.current !== attempt || attempt.paid) return;
    attempt.failed = true;
    setError({ key: "paymentFailed" });
    api.billingRefreshDonation(attempt.donationId).then(
      () => void queryClient.invalidateQueries({ queryKey: ["settingsDonations"] }),
      () => undefined,
    );
  }

  /** The donor closed Checkout without paying. The backend, not the browser, decides what that means. */
  async function onCheckoutDismissed(attempt: Attempt) {
    if (attemptRef.current !== attempt || attempt.paid || attempt.closed) return;
    attempt.closed = true;
    setPhase("cancelling");
    try {
      const result = attempt.failed
        ? await api.billingRefreshDonation(attempt.donationId)
        : await api.billingCancelDonation(attempt.donationId);
      if (attempt.paid) return; // the success callback arrived while we were asking
      if (result.status === "pending") {
        // Still open and unpaid on the server: nothing to wait for. The same donation can be paid later.
        setDonation(result);
        setPhase(attempt.failed ? "failed" : "cancelled");
        void queryClient.invalidateQueries({ queryKey: ["settingsDonations"] });
      } else {
        applyResult(result);
      }
    } catch {
      if (!attempt.paid) setPhase(attempt.failed ? "failed" : "cancelled"); // no error toast for a dismissal
    }
  }

  function explainStartFailure(failure: unknown, attemptedCents: number) {
    const status = statusOf(failure);
    if (failure instanceof RazorpayLoadError) return setError({ key: "checkoutLoadFailed" });
    if (status === 429) return setError({ key: "rateLimited" });
    if (status === 503) {
      if (domainCodeOf(failure) === "DONATION_PROVIDER_UNAVAILABLE") return setError({ key: "providerUnavailable" });
      void config.refetch(); // DONATIONS_NOT_CONFIGURED: the config now says why
      return setError({ key: "unavailable" });
    }
    if (status === 409 && domainCodeOf(failure) === "DONATION_IN_PROGRESS") {
      // An earlier donation (with a Razorpay order) is still open: the donor continues or cancels that one.
      void queryClient.invalidateQueries({ queryKey: ["settingsDonations"] });
      return setError({ key: "inProgress" });
    }
    if (status === 409) {
      idempotency.current = null; // that donation can no longer be paid: the next attempt is a new one
      return setError({ key: "notPayable" });
    }
    if (status === 422 && attemptedCents > Math.round(max * 100)) return setError({ key: "amountAboveLimit" });
    setError({ key: "startFailed", detail: errorText(failure) });
  }

  function checkAgain() {
    if (pollingId) {
      setError(null);
      setPhase("pending");
    }
  }

  return (
    <SupportPanel
      icon={<HeartHandshake size={18} />}
      title={t("settings:support.donate.title")}
      description={t("settings:support.donate.description")}
      busy={phase !== "pending" && locked}
    >
      <form onSubmit={submitDonation} className="space-y-4">
        <fieldset disabled={!donationsEnabled || locked}>
          <legend className="mb-2 text-sm font-medium text-fg">{t("settings:support.donate.form.amountLabel")}</legend>
          <div className="grid grid-cols-2 gap-2 sm:grid-cols-5">
            {presets.map((suggestion) => (
              <label
                key={suggestion}
                className={`flex cursor-pointer items-center justify-center rounded-lg border px-3 py-2 text-sm font-semibold transition-colors ${
                  effectiveChoice === String(suggestion)
                    ? "border-accent bg-accent-soft text-accent"
                    : "border-border bg-surface text-fg hover:bg-surface-2"
                }`}
              >
                <input
                  className="sr-only"
                  type="radio"
                  name="donation-amount"
                  value={suggestion}
                  checked={effectiveChoice === String(suggestion)}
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
              {t("settings:support.donate.form.custom")}
            </label>
          </div>
          {choice === "custom" && (
            <label className="mt-3 block max-w-xs text-sm font-medium text-fg">
              {t("settings:support.donate.form.customAmountLabel")}
              <span className="mt-1 flex items-center rounded-lg border border-border bg-surface px-3 focus-within:border-accent">
                <span aria-hidden="true" className="text-muted">$</span>
                <input
                  type="number"
                  min={min}
                  max={max}
                  step="0.01"
                  inputMode="decimal"
                  value={customAmount}
                  onChange={(event) => setCustomAmount(event.target.value)}
                  aria-label={t("settings:support.donate.form.customAmountAriaLabel")}
                  aria-invalid={Boolean(customAmount) && amount === null}
                  className="w-full bg-transparent px-2 py-2 text-fg outline-none"
                />
              </span>
              <span className="mt-1 block text-xs font-normal text-muted">{t("settings:support.donate.form.amountHelp", { min: minLabel, max: maxLabel })}</span>
            </label>
          )}
        </fieldset>
        {unavailableKey && error?.key !== "unavailable" && (
          <p role="status" className="text-sm text-amber-600">
            {t(`settings:support.donate.form.${unavailableKey}`)}
          </p>
        )}
        {choice === "custom" && customAmount && amount === null && (
          <p role="alert" className="text-sm text-red-500">
            {t("settings:support.donate.form.invalidAmount", { min: minLabel, max: maxLabel })}
          </p>
        )}
        {error && (
          <p role="alert" className="text-sm text-red-500">
            {t(`settings:support.donate.form.${error.key}`, { min: minLabel, max: maxLabel, ...(error.detail !== undefined ? { error: error.detail } : {}) })}
          </p>
        )}
        {(phase === "verifying" || phase === "cancelling") && (
          <p role="status" className="flex items-center gap-2 text-sm text-muted">
            <LoaderCircle size={14} className="animate-spin" /> {t("settings:support.donate.form.confirmingPayment")}
          </p>
        )}
        {phase === "pending" && (
          <p role="status" className="text-sm text-muted">{t("settings:support.donate.form.waitingConfirmation")}</p>
        )}
        {phase === "timeout" && (
          <div className="flex flex-wrap items-center gap-3 text-sm">
            <span role="status" className="text-muted">{t("settings:support.donate.form.confirmationDelayed")}</span>
            <Button type="button" variant="subtle" size="sm" onClick={checkAgain}>
              {t("settings:support.donate.form.checkAgain")}
            </Button>
          </div>
        )}
        {phase === "cancelled" && (
          <p role="status" className="text-sm text-muted">{t("settings:support.donate.form.cancelled")}</p>
        )}
        {phase === "failed" && !error && (
          <p role="alert" className="text-sm text-red-500">{t("settings:support.donate.form.paymentFailed")}</p>
        )}
        {phase === "success" && donation && (
          <div className="space-y-2">
            {donation.status === "completed" && (
              <p role="status" className="flex items-center gap-2 text-sm text-emerald-500">
                <CheckCircle2 size={16} /> {t("settings:support.donate.form.thankYou", { amount: formatMoney(donation.amountMinor, donation.currency) })}
              </p>
            )}
            <DonationReceipt donation={donation} api={api} />
          </div>
        )}
        <Button type="submit" disabled={!donationsEnabled || cents === null || locked}>
          {locked ? <LoaderCircle size={16} className="animate-spin" /> : <CreditCard size={16} />}
          {phase === "starting"
            ? t("settings:support.donate.form.startingCheckout")
            : phase === "checkout"
              ? t("settings:support.donate.form.paymentInProgress")
              : locked
                ? t("settings:support.donate.form.confirmingPayment")
                : t("settings:support.donate.form.donateButton", { amount: amount ? formatUsd(amount) : "" })}
        </Button>
        <p className="text-xs text-muted">
          {t("settings:support.donate.form.checkoutNote")}
          {config.data?.paypalEnabled ? ` ${t("settings:support.donate.form.paypalNote")}` : ""}
        </p>
      </form>
      <DonationHistory api={api} enabled={billingConfigured} />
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
        {validationError && <p role="alert" className="text-sm text-red-500">{t(`settings:support.validation.${validationError}`)}</p>}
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
        {validationError && <p role="alert" className="text-sm text-red-500">{t(`settings:support.validation.${validationError}`)}</p>}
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
        <p role="alert" className="text-sm text-red-500">
          {t("settings:support.common.submitError", { error: email.error })}
        </p>
      )}
      {email.sent && (
        <p role="status" className="flex items-center gap-2 text-sm text-emerald-500">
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
  busy = false,
}: {
  icon: ReactNode;
  title: string;
  description: string;
  children: ReactNode;
  /** A payment is in progress: ignore close requests (Escape, backdrop, X) so the flow is never orphaned. */
  busy?: boolean;
}) {
  const [open, setOpen] = useState(false);
  return (
    <section className="glass h-full overflow-hidden rounded-2xl">
      <button
        type="button"
        onClick={() => setOpen(true)}
        className="flex h-full w-full items-center gap-4 p-4 text-left transition-colors hover:bg-surface-2/40"
      >
        <span className="flex h-10 w-10 shrink-0 items-center justify-center rounded-xl bg-gradient-to-br from-brand-from/15 to-brand-to/15 text-accent">{icon}</span>
        <span className="min-w-0 flex-1">
          <span className="block text-sm font-semibold text-fg">{title}</span>
          <span className="mt-0.5 block text-xs text-muted">{description}</span>
        </span>
        <ChevronRight size={18} className="shrink-0 text-muted" />
      </button>
      <Modal open={open} onClose={() => { if (!busy) setOpen(false); }} title={title} showClose wide>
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
        className="mt-1 w-full rounded-lg border border-border bg-surface px-3 py-2 text-sm text-fg focus:border-accent focus:outline-none"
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
        className="mt-1 w-full resize-y rounded-lg border border-border bg-surface px-3 py-2 text-sm text-fg placeholder:text-muted focus:border-accent focus:outline-none"
      />
    </label>
  );
}

function formatUsd(value: string | number): string {
  return new Intl.NumberFormat("en-US", { style: "currency", currency: "USD" }).format(Number(value));
}
