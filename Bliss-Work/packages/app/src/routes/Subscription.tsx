/**
 * Settings → Subscription. Owners and administrators only.
 *
 * BlissWork is NOT a billing system: AEIV Global bills the organization. This
 * page shows the entitlement snapshot (status, trial, plan, seats, dates) and
 * four actions — Upgrade, Manage, Renew, Billing history — every one of which
 * hands the admin over to AEIV with a short-lived signed token. There is no plan
 * picker, price, or payment form here, by design.
 *
 * "Add seats" is the same hand-over with a requested seat count: BlissWork records the request, AEIV collects the
 * incremental payment on its own site, and the seats appear only when AEIV's signed confirmation arrives. Until then the
 * page shows the purchase as PENDING; returning from AEIV changes nothing by itself.
 *
 * A suspended organization still reaches this page: the server lets owners and
 * admins through to billing while blocking everyone else (everything else is
 * enforced server-side, never by this page).
 */
import { useState } from "react";
import { useSearchParams } from "react-router-dom";
import { useTranslation } from "react-i18next";
import { AlertTriangle, CheckCircle2, CreditCard, Loader2 } from "lucide-react";
import { Badge, Button, Card, EmptyState, PageHeader, Spinner } from "@taskboard/ui";
import { ApiError, type HandoverPurpose, type SubscriptionStatusDTO } from "@taskboard/shared";
import { useRuntime } from "../lib/runtime";
import { useSession } from "../store/session";
import { useGoBack } from "../lib/useGoBack";
import { Modal } from "../features/Modal";
import { BillingDisclosure } from "../features/BillingDisclosure";
import { startHandover } from "../lib/billingHandover";
import { hasPaidPlan, isComplimentary, isLiveComplimentary, subscriptionIndicator } from "../lib/subscriptionIndicator";
import { useReturnConfirmation, useSubscriptionStatus } from "../lib/useSubscription";

export function Subscription() {
  const { t, i18n } = useTranslation(["subscription", "common"]);
  const { api, config } = useRuntime();
  const goBack = useGoBack("/app/settings");
  const isOrgAdmin = useSession((s) => s.user?.roles.includes("org_admin") ?? false);
  const [params] = useSearchParams();
  const phase = useReturnConfirmation(isOrgAdmin && params.get("billing") === "return");
  const q = useSubscriptionStatus(isOrgAdmin);
  const [busy, setBusy] = useState<HandoverPurpose | "history" | null>(null);
  const [addSeatsOpen, setAddSeatsOpen] = useState(false);
  // Why opening the billing site failed: the server's own code when it sent one,
  // so "billing isn't set up" is not reported as "try again".
  const [failed, setFailed] = useState<"generic" | "notConfigured" | "complimentary" | "seatsUnavailable" | "seatLimit" | null>(null);

  if (!isOrgAdmin) {
    return (
      <div className="flex h-full items-center justify-center">
        <EmptyState
          icon={<CreditCard size={24} />}
          title={t("subscription:adminsOnly.title")}
          hint={t("subscription:adminsOnly.hint")}
        />
      </div>
    );
  }

  const fmt = (iso?: string | null) =>
    iso ? new Date(iso).toLocaleDateString(i18n.language, { dateStyle: "long" }) : t("subscription:fields.none");

  const go = async (purpose: HandoverPurpose, which: HandoverPurpose | "history", requestedSeats?: number) => {
    setBusy(which);
    setFailed(null);
    try {
      await startHandover({ api, config }, purpose, requestedSeats);
      if (purpose === "add_seats") void q.refetch(); // the request is recorded now: show it as pending when the admin is back
    } catch (err) {
      const code = err instanceof ApiError ? err.domainCode : undefined;
      setFailed(
        code === "BILLING_NOT_CONFIGURED" ? "notConfigured"
          : code === "COMPLIMENTARY_ACTIVE" ? "complimentary"
            : code === "SEAT_PURCHASE_UNAVAILABLE" ? "seatsUnavailable"
              : code === "SEAT_LIMIT_EXCEEDED" ? "seatLimit"
                : "generic",
      );
    } finally {
      setBusy(null);
    }
  };

  const s = q.data;
  return (
    <div className="flex h-full flex-col">
      <PageHeader title={t("subscription:title")} subtitle={t("subscription:subtitle")} onBack={goBack} />
      <div className="min-h-0 flex-1 overflow-auto p-6">
        <div className="mx-auto max-w-2xl space-y-5">
          {phase !== "idle" && <ReturnBanner phase={phase} seatsPending={!!q.data?.pendingSeatRequest} t={t} />}
          {q.isLoading ? (
            <div className="flex items-center justify-center py-16">
              <Spinner />
              <span className="ml-2 text-sm text-muted">{t("subscription:states.loading")}</span>
            </div>
          ) : q.isError || !s ? (
            <EmptyState icon={<AlertTriangle size={24} />} title={t("subscription:states.error")} />
          ) : (
            <>
              <Notice s={s} fmt={fmt} t={t} seller={s.billedBy || "AEIV Global"} />
              {s.pendingSeatRequest && (
                <div role="status" className="flex items-start gap-3 rounded-xl border border-border bg-surface-2 p-3 text-sm text-fg">
                  <Loader2 size={18} className="mt-0.5 shrink-0 text-muted" />
                  <div className="space-y-1">
                    <div className="font-medium">{t("subscription:pendingSeats.title")}</div>
                    <div>{t("subscription:pendingSeats.body", { count: s.pendingSeatRequest.requestedSeats, date: fmt(s.pendingSeatRequest.requestedAt) })}</div>
                  </div>
                </div>
              )}
              <Card className="p-4">
                <div className="mb-3 flex items-center justify-between">
                  <h2 className="text-sm font-semibold text-fg">{t(`subscription:status.${s.status}`)}</h2>
                  <Badge>{t("subscription:billedBy")}</Badge>
                </div>
                <dl className="space-y-2 text-sm">
                  <Row label={t("subscription:fields.status")} value={t(`subscription:status.${s.status}`)} />
                  {s.subscriptionType && (
                    <Row label={t("subscription:fields.type")} value={t(`subscription:type.${s.subscriptionType}`)} />
                  )}
                  {!hasPaidPlan(s) && !isComplimentary(s) && (
                    <Row label={t("subscription:fields.trial")} value={fmt(s.trialEndsAt)} />
                  )}
                  <Row
                    label={t("subscription:fields.plan")}
                    value={t(`subscription:plan.${hasPaidPlan(s) || isComplimentary(s) ? s.planType : "trial"}`)}
                  />
                  <Row label={t("subscription:fields.purchased")} value={String(s.memberLimit ?? 0)} />
                  <Row label={t("subscription:fields.active")} value={String(s.activeMembers ?? 0)} />
                  <Row label={t("subscription:fields.available")} value={String(s.availableSeats ?? 0)} />
                  {isComplimentary(s) && (
                    <>
                      <Row label={t("subscription:fields.started")} value={fmt(s.periodStart)} />
                      <Row label={t("subscription:fields.expires")} value={fmt(s.periodEnd)} />
                      <Row label={t("subscription:fields.payment")} value={t("subscription:payment.NOT_REQUIRED")} />
                      <Row
                        label={t("subscription:fields.amount")}
                        value={new Intl.NumberFormat(i18n.language).format((s.paymentAmountMinor ?? 0) / 100)}
                      />
                      <Row label={t("subscription:fields.renewal")} value={t("subscription:payment.renewalDisabled")} />
                    </>
                  )}
                  {hasPaidPlan(s) && (
                    <>
                      <Row label={t("subscription:fields.started")} value={fmt(s.periodStart)} />
                      <Row label={t("subscription:fields.expires")} value={fmt(s.periodEnd)} />
                      <Row
                        label={t("subscription:fields.nextRenewal")}
                        value={s.cancelAtPeriodEnd ? t("subscription:fields.none") : fmt(s.nextBillingDate)}
                      />
                    </>
                  )}
                </dl>
              </Card>

              <Card className="p-4">
                {isLiveComplimentary(s) ? (
                  <p className="text-sm text-muted">{t("subscription:actions.complimentaryHint")}</p>
                ) : (
                  <>
                    <div className="flex flex-wrap gap-2">
                      {!hasPaidPlan(s) && (
                        <Button disabled={busy !== null} onClick={() => void go("checkout", "checkout")}>
                          {busy === "checkout" ? t("subscription:actions.opening") : t("subscription:actions.upgrade")}
                        </Button>
                      )}
                      {hasPaidPlan(s) && (
                        <Button variant="subtle" disabled={busy !== null} onClick={() => void go("manage", "manage")}>
                          {busy === "manage" ? t("subscription:actions.opening") : t("subscription:actions.manage")}
                        </Button>
                      )}
                      {hasPaidPlan(s) && needsRenewal(s) && (
                        <Button disabled={busy !== null} onClick={() => void go("checkout", "checkout")}>
                          {busy === "checkout" ? t("subscription:actions.opening") : t("subscription:actions.renew")}
                        </Button>
                      )}
                      {hasPaidPlan(s) && (
                        <Button variant="subtle" disabled={busy !== null} onClick={() => void go("manage", "history")}>
                          {busy === "history" ? t("subscription:actions.opening") : t("subscription:actions.history")}
                        </Button>
                      )}
                      {hasPaidPlan(s) && s.canAddSeats && (
                        <Button variant="subtle" disabled={busy !== null} onClick={() => setAddSeatsOpen(true)}>
                          {busy === "add_seats" ? t("subscription:actions.opening") : t("subscription:actions.addSeats")}
                        </Button>
                      )}
                    </div>
                    <p className="mt-3 text-xs text-muted">{t("subscription:actions.hint")}</p>
                    {failed && (
                      <p role="alert" className="mt-2 text-sm text-danger">
                        {t(
                          failed === "notConfigured"
                            ? "subscription:actions.failedNotConfigured"
                            : failed === "complimentary"
                              ? "subscription:actions.failedComplimentary"
                              : failed === "seatsUnavailable"
                                ? "subscription:actions.failedSeatsUnavailable"
                                : failed === "seatLimit"
                                  ? "subscription:actions.failedSeatLimit"
                                  : "subscription:actions.failed",
                        )}
                      </p>
                    )}
                  </>
                )}
              </Card>
              <BillingDisclosure seller={s.billedBy || "AEIV Global"} />
              <AddSeatsDialog
                open={addSeatsOpen}
                currentLimit={s.memberLimit ?? 0}
                maxAdditional={s.maxAdditionalSeats ?? 0}
                busy={busy === "add_seats"}
                onClose={() => setAddSeatsOpen(false)}
                onConfirm={async (n) => {
                  await go("add_seats", "add_seats", n);
                  setAddSeatsOpen(false);
                }}
                t={t}
              />
            </>
          )}
        </div>
      </div>
    </div>
  );
}

/** Ended or lapsing: the paid period is over (or set to stop), so a fresh checkout makes sense. */
function needsRenewal(s: SubscriptionStatusDTO): boolean {
  return s.cancelAtPeriodEnd === true || s.status === "CANCELLED" || s.status === "SUSPENDED" || s.status === "DELETION_PENDING";
}

type T = ReturnType<typeof useTranslation>["t"];

function Notice({ s, fmt, t, seller }: { s: SubscriptionStatusDTO; fmt: (iso?: string | null) => string; t: T; seller: string }) {
  const level = subscriptionIndicator(s);
  const lines: string[] = [];
  const dates = { date: fmt(s.status === "TRIAL_ACTIVE" ? s.trialEndsAt : s.periodEnd), suspend: fmt(s.suspendAt), delete: fmt(s.deleteAt) };
  if (s.status !== "ACTIVE") lines.push(t(`subscription:banner.${s.status}`, { ...dates, defaultValue: "" }));
  if (s.cancelAtPeriodEnd && s.status !== "CANCELLED") lines.push(t("subscription:banner.cancelScheduled", dates));
  if (s.overLimit) lines.push(t("subscription:banner.overLimit"));
  const shown = lines.filter(Boolean);
  if (shown.length === 0) return null;
  const tone = level === "suspended" ? "border-danger/40 bg-danger/10" : "border-amber-500/40 bg-amber-500/10";
  return (
    <div role="status" className={`flex items-start gap-3 rounded-xl border p-3 text-sm text-fg ${tone}`}>
      <AlertTriangle size={18} className={`mt-0.5 shrink-0 ${level === "suspended" ? "text-danger" : "text-warning"}`} />
      <div className="space-y-1">
        {shown.map((l) => (
          <div key={l}>{l}</div>
        ))}
        {!isLiveComplimentary(s) && <div className="text-xs text-muted">{t("subscription:disclosure.noticeCheckout", { seller })}</div>}
      </div>
    </div>
  );
}

function ReturnBanner({ phase, seatsPending, t }: { phase: "confirming" | "confirmed" | "unconfirmed"; seatsPending: boolean; t: T }) {
  return (
    <div role="status" aria-live="polite" className="flex items-center gap-3 rounded-xl border border-border bg-surface-2 p-3 text-sm text-fg">
      {phase === "confirming" ? (
        <Loader2 size={18} className="animate-spin text-muted" />
      ) : phase === "confirmed" ? (
        <CheckCircle2 size={18} className="text-success" />
      ) : (
        <AlertTriangle size={18} className="text-warning" />
      )}
      {t(phase === "unconfirmed" && seatsPending ? "subscription:return.unconfirmedSeats" : `subscription:return.${phase}`)}
    </div>
  );
}

function Row({ label, value }: { label: string; value: string }) {
  return (
    <div className="flex items-center justify-between">
      <dt className="text-muted">{label}</dt>
      <dd className="font-medium text-fg">{value}</dd>
    </div>
  );
}

/**
 * How many seats to ADD. No price is shown or sent: AEIV prices the purchase on its own site and BlissWork only records
 * the request. The new total is what the organisation will have AFTER AEIV confirms the payment, not before.
 */
function AddSeatsDialog({ open, currentLimit, maxAdditional, busy, onClose, onConfirm, t }: {
  open: boolean;
  currentLimit: number;
  maxAdditional: number;
  busy: boolean;
  onClose: () => void;
  onConfirm: (seats: number) => void | Promise<void>;
  t: T;
}) {
  const [raw, setRaw] = useState("1");
  const seats = /^\d+$/.test(raw.trim()) ? Number(raw.trim()) : NaN;
  const valid = Number.isInteger(seats) && seats >= 1 && seats <= maxAdditional;
  return (
    <Modal
      open={open}
      onClose={busy ? () => {} : onClose}
      title={t("subscription:addSeats.title")}
      footer={
        <div className="flex justify-end gap-2">
          <Button variant="subtle" disabled={busy} onClick={onClose}>
            {t("common:buttons.cancel")}
          </Button>
          <Button disabled={busy || !valid} onClick={() => void onConfirm(seats)}>
            {busy ? t("subscription:actions.opening") : t("subscription:addSeats.confirm")}
          </Button>
        </div>
      }
    >
      <form
        className="space-y-3"
        onSubmit={(e) => {
          e.preventDefault();
          if (valid && !busy) void onConfirm(seats);
        }}
      >
        <p className="text-sm text-muted">{t("subscription:addSeats.description", { count: currentLimit })}</p>
        <label className="block text-sm font-medium text-fg" htmlFor="add-seats-count">
          {t("subscription:addSeats.label")}
        </label>
        <input
          id="add-seats-count"
          inputMode="numeric"
          autoFocus
          value={raw}
          disabled={busy}
          aria-invalid={!valid}
          aria-describedby="add-seats-hint"
          onChange={(e) => setRaw(e.target.value)}
          className="w-full rounded-lg border border-border bg-surface-2 px-3 py-2 text-fg"
        />
        <p id="add-seats-hint" className={`text-xs ${valid ? "text-muted" : "text-danger"}`}>
          {valid
            ? t("subscription:addSeats.newTotal", { total: currentLimit + seats })
            : t("subscription:addSeats.invalid", { max: maxAdditional })}
        </p>
      </form>
    </Modal>
  );
}
