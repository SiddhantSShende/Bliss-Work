/**
 * Settings → Credits & Billing. org_admin only — gated the same way
 * OrgActivity.tsx gates its admin-only page (client-side convenience; the
 * backend already scopes every billing-svc endpoint to the caller's own org
 * and requires org_admin for the reconcile diagnostic).
 *
 * Balance, monthly cost, reference/discounted pricing, the active package
 * catalog, transaction history, and a credit-purchase flow (quote ->
 * initiate -> Razorpay Checkout.js -> confirm -> poll for authoritative
 * completion). All pricing shown here is computed server-side by
 * billing-svc (app/pricing_quote.py) — this view only formats and displays
 * it. Checkout's own success callback is NEVER trusted to mean "paid" —
 * see handleCheckoutSuccess below, which always defers to the backend.
 */
import { useId, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { CreditCard, AlertTriangle } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Badge, Button, Card, EmptyState, Input, PageHeader, Spinner, StatTile } from "@taskboard/ui";
import { useRuntime } from "../lib/runtime";
import { useSession } from "../store/session";
import { useGoBack } from "../lib/useGoBack";
import { qk } from "../lib/queryKeys";
import { formatCents } from "../lib/money";
import { openRazorpayCheckout } from "../lib/razorpayCheckout";

const MIN_CREDITS_FALLBACK = 10;

const MONTHLY_CREDIT_KEYS = { admin: "admin_monthly_credits", member: "member_monthly_credits" } as const;
const REFERENCE_PRICE_KEYS = { admin: "admin_reference_price_cents", member: "member_reference_price_cents" } as const;
const CURRENT_PRICE_KEYS = { admin: "admin_current_price_cents", member: "member_current_price_cents" } as const;

export function Billing() {
  const { t } = useTranslation(["billing", "common"]);
  const { api, config } = useRuntime();
  const goBack = useGoBack();
  const queryClient = useQueryClient();
  const user = useSession((s) => s.user);
  const isAdmin = Boolean(user?.roles.includes("org_admin"));
  const billingConfigured = Boolean(config.billingBase);

  const idemBase = useId();
  const [creditsInput, setCreditsInput] = useState("10");
  const [quote, setQuote] = useState<Awaited<ReturnType<typeof api.billingPurchaseQuote>> | null>(null);
  const [quoteState, setQuoteState] = useState<"idle" | "loading" | "error">("idle");
  const [purchase, setPurchase] = useState<Awaited<ReturnType<typeof api.billingInitiatePurchase>> | null>(null);
  const [purchaseError, setPurchaseError] = useState<string | null>(null);
  const [initiating, setInitiating] = useState(false);
  const [checkoutState, setCheckoutState] = useState<"idle" | "opening" | "confirming" | "dismissed" | "error">(
    "idle",
  );
  const [retrying, setRetrying] = useState(false);

  const purchaseStatusQ = useQuery({
    queryKey: purchase ? qk.billingPurchase(purchase.id) : qk.billingPurchase("none"),
    queryFn: () => api.billingGetPurchase(purchase!.id),
    enabled: Boolean(purchase) && isAdmin && billingConfigured,
    refetchInterval: (query) => {
      const status = query.state.data?.status ?? purchase?.status;
      return status === "pending" ? 4000 : false;
    },
  });
  const effectivePurchase = purchaseStatusQ.data ?? purchase;

  const creditsRequested = Number.parseInt(creditsInput, 10);
  const minCredits = quote?.minCredits ?? MIN_CREDITS_FALLBACK;
  const creditsValid = Number.isInteger(creditsRequested) && creditsRequested > 0;
  const belowMinimum = creditsValid && creditsRequested < minCredits;

  async function handleGetQuote() {
    if (!creditsValid) return;
    setQuoteState("loading");
    setPurchaseError(null);
    try {
      const q = await api.billingPurchaseQuote({ credits: creditsRequested });
      setQuote(q);
      setQuoteState("idle");
    } catch {
      setQuote(null);
      setQuoteState("error");
    }
  }

  async function handleBuyNow() {
    if (!creditsValid || !quote) return;
    setInitiating(true);
    setPurchaseError(null);
    try {
      const key = `${idemBase}:${creditsRequested}:${Date.now()}`;
      const p = await api.billingInitiatePurchase({ credits: creditsRequested }, key);
      setPurchase(p);
      queryClient.invalidateQueries({ queryKey: qk.billingBalance });
      queryClient.invalidateQueries({ queryKey: qk.billingLedger });
      await launchCheckout(p);
    } catch {
      setPurchaseError(t("billing:org.purchase.initiateFailed"));
    } finally {
      setInitiating(false);
    }
  }

  async function launchCheckout(p: NonNullable<typeof purchase>) {
    if (!p.gatewayOrderId || !p.razorpayKeyId) return;
    setCheckoutState("opening");
    try {
      await openRazorpayCheckout({
        key: p.razorpayKeyId,
        order_id: p.gatewayOrderId,
        name: t("billing:org.purchase.checkoutName", { defaultValue: "Credits" }),
        handler: (response) => {
          void handleCheckoutSuccess(p.id, response);
        },
        modal: {
          ondismiss: () => {
            // A dismiss is NOT evidence of failure — never marks anything
            // failed client-side. Polling (purchaseStatusQ) keeps watching
            // the backend-authoritative status regardless.
            setCheckoutState("dismissed");
          },
        },
      });
    } catch {
      setCheckoutState("error");
      setPurchaseError(t("billing:org.purchase.checkoutLoadFailed"));
    }
  }

  async function handleCheckoutSuccess(
    purchaseId: string,
    response: { razorpay_order_id: string; razorpay_payment_id: string; razorpay_signature: string },
  ) {
    setCheckoutState("confirming");
    try {
      // The backend independently re-verifies this with Razorpay before
      // settling — this call alone never implies credits were granted.
      await api.billingConfirmPurchase(purchaseId, {
        razorpayOrderId: response.razorpay_order_id,
        razorpayPaymentId: response.razorpay_payment_id,
        razorpaySignature: response.razorpay_signature,
      });
    } catch {
      // Confirmation failing here doesn't mean the payment failed — the
      // webhook/reconciliation paths are still authoritative. Keep polling.
    } finally {
      setCheckoutState("idle");
      queryClient.invalidateQueries({ queryKey: qk.billingPurchase(purchaseId) });
      queryClient.invalidateQueries({ queryKey: qk.billingBalance });
      queryClient.invalidateQueries({ queryKey: qk.billingLedger });
    }
  }

  async function handleRetryCheckout() {
    if (!purchase) return;
    setRetrying(true);
    setPurchaseError(null);
    try {
      const retried = await api.billingRetryPurchase(purchase.id);
      setPurchase(retried);
      await launchCheckout(retried);
    } catch {
      // Most commonly a 409: the backend couldn't authoritatively confirm
      // the previous attempt failed yet (e.g. still authorized, or a
      // retry is already in flight) — never silently retried anyway.
      setPurchaseError(t("billing:org.purchase.retryNotYetAvailable"));
    } finally {
      setRetrying(false);
    }
  }

  function handleRefreshBalance() {
    queryClient.invalidateQueries({ queryKey: qk.billingBalance });
    queryClient.invalidateQueries({ queryKey: qk.billingLedger });
    if (purchase) queryClient.invalidateQueries({ queryKey: qk.billingPurchase(purchase.id) });
  }

  const balanceQ = useQuery({
    queryKey: qk.billingBalance,
    queryFn: () => api.billingBalance(),
    enabled: isAdmin && billingConfigured,
  });
  const ledgerQ = useQuery({
    queryKey: qk.billingLedger,
    queryFn: () => api.billingLedger({ limit: 50 }),
    enabled: isAdmin && billingConfigured,
  });
  const packagesQ = useQuery({
    queryKey: qk.billingPackages,
    queryFn: () => api.billingPackages(),
    enabled: isAdmin && billingConfigured,
  });
  const pricingQ = useQuery({
    queryKey: qk.billingPricing,
    queryFn: () => api.billingPricing(),
    enabled: isAdmin && billingConfigured,
  });

  if (!isAdmin) {
    return (
      <div className="flex h-full items-center justify-center">
        <EmptyState
          icon={<CreditCard size={24} />}
          title={t("billing:org.adminsOnly.title")}
          hint={t("billing:org.adminsOnly.hint")}
        />
      </div>
    );
  }

  const pricingValue = (key: string): number | undefined => {
    const row = pricingQ.data?.find((p) => p.key === key);
    return typeof row?.value === "number" ? row.value : undefined;
  };

  const isLoading = balanceQ.isLoading || ledgerQ.isLoading || packagesQ.isLoading || pricingQ.isLoading;
  const hasError = balanceQ.isError || ledgerQ.isError || packagesQ.isError || pricingQ.isError;

  return (
    <div className="flex h-full flex-col">
      <PageHeader title={t("billing:org.header.title")} subtitle={t("billing:org.header.subtitle")} onBack={goBack} />
      <div className="min-h-0 flex-1 overflow-auto p-6">
        <div className="mx-auto max-w-2xl space-y-5">
          {!billingConfigured ? (
            <EmptyState
              icon={<CreditCard size={24} />}
              title={t("billing:org.freemium.title")}
              hint={t("billing:org.freemium.hint")}
            />
          ) : isLoading ? (
            <div className="flex items-center justify-center py-16">
              <Spinner />
              <span className="ml-2 text-sm text-muted">{t("billing:org.states.loading")}</span>
            </div>
          ) : hasError ? (
            <EmptyState icon={<AlertTriangle size={24} />} title={t("billing:org.states.error")} />
          ) : (
            <>
              {balanceQ.data && balanceQ.data.balance <= 0 && (
                <div className="flex items-start gap-3 rounded-xl border border-amber-500/40 bg-amber-500/10 p-3 text-sm text-fg">
                  <AlertTriangle size={18} className="mt-0.5 shrink-0 text-amber-500" />
                  <div>
                    <div className="font-semibold">{t("billing:org.insufficientBanner.title")}</div>
                    <div className="text-muted">{t("billing:org.insufficientBanner.description")}</div>
                  </div>
                </div>
              )}

              <StatTile
                label={t("billing:org.balance.label")}
                value={t("billing:org.balance.credits", { count: balanceQ.data?.balance ?? 0 })}
              />

              <Card className="p-4">
                <h2 className="mb-3 text-sm font-semibold text-fg">{t("billing:org.monthlyCost.title")}</h2>
                <div className="grid grid-cols-2 gap-3">
                  <MonthlyCostRow
                    label={t("billing:org.monthlyCost.admin")}
                    credits={pricingValue(MONTHLY_CREDIT_KEYS.admin)}
                    referenceCents={pricingValue(REFERENCE_PRICE_KEYS.admin)}
                    currentCents={pricingValue(CURRENT_PRICE_KEYS.admin)}
                    t={t}
                  />
                  <MonthlyCostRow
                    label={t("billing:org.monthlyCost.member")}
                    credits={pricingValue(MONTHLY_CREDIT_KEYS.member)}
                    referenceCents={pricingValue(REFERENCE_PRICE_KEYS.member)}
                    currentCents={pricingValue(CURRENT_PRICE_KEYS.member)}
                    t={t}
                  />
                </div>
              </Card>

              <Card className="p-4">
                <h2 className="mb-3 text-sm font-semibold text-fg">{t("billing:org.packages.title")}</h2>
                {packagesQ.data && packagesQ.data.length > 0 ? (
                  <ul className="space-y-2">
                    {packagesQ.data.map((p) => (
                      <li key={p.id} className="flex items-center justify-between rounded-lg border border-border/60 px-3 py-2 text-sm">
                        <span className="font-medium text-fg">{p.name}</span>
                        <span className="text-muted">
                          {t("billing:org.packages.creditsLabel", { count: p.credits })} · {formatCents(p.priceCents, p.currency)}
                        </span>
                      </li>
                    ))}
                  </ul>
                ) : (
                  <p className="text-sm text-muted">{t("billing:org.packages.empty")}</p>
                )}
              </Card>

              <Card className="p-4">
                <h2 className="mb-3 text-sm font-semibold text-fg">{t("billing:org.purchase.title")}</h2>
                <div className="flex flex-wrap items-end gap-3">
                  <label className="flex flex-col gap-1 text-xs text-muted">
                    {t("billing:org.purchase.creditsLabel")}
                    <Input
                      type="number"
                      min={1}
                      step={1}
                      value={creditsInput}
                      onChange={(e) => {
                        setCreditsInput(e.target.value);
                        setQuote(null);
                      }}
                      className="w-28"
                    />
                  </label>
                  <Button
                    onClick={handleGetQuote}
                    disabled={!creditsValid || belowMinimum || quoteState === "loading"}
                  >
                    {quoteState === "loading" ? t("billing:org.purchase.quoteLoading") : t("billing:org.purchase.getQuote")}
                  </Button>
                </div>

                {belowMinimum && (
                  <p className="mt-2 text-xs text-amber-600">
                    {t("billing:org.purchase.minHint", { count: minCredits })}
                  </p>
                )}
                {quoteState === "error" && (
                  <p className="mt-2 text-xs text-red-600">{t("billing:org.purchase.quoteError")}</p>
                )}

                {quote && (
                  <div className="mt-3 space-y-1 rounded-lg border border-border/60 p-3 text-sm">
                    <Row label={t("billing:org.purchase.quote.usdValue")} value={`$${quote.baseUsd}`} />
                    <Row label={t("billing:org.purchase.quote.inrValue")} value={`₹${quote.baseInr}`} />
                    <Row label={t("billing:org.purchase.quote.gst")} value={`₹${quote.gstInr}`} />
                    <Row label={t("billing:org.purchase.quote.total")} value={`₹${quote.totalPayableInr}`} strong />
                    {quote.displayCurrency && quote.displayCurrencyAmount && (
                      <p className="pt-1 text-xs text-muted">
                        {t("billing:org.purchase.quote.displayEquivalent", {
                          amount: quote.displayCurrencyAmount,
                          currency: quote.displayCurrency,
                        })}
                      </p>
                    )}
                    <p className="pt-1 text-xs text-muted">{t("billing:org.purchase.quote.gatewayNote")}</p>
                    <p className="text-xs text-muted">{t("billing:org.purchase.quote.tocNote")}</p>

                    <div className="pt-2">
                      <Button onClick={handleBuyNow} disabled={initiating}>
                        {t("billing:org.purchase.buyNow")}
                      </Button>
                    </div>
                  </div>
                )}

                {purchaseError && <p className="mt-2 text-xs text-red-600">{purchaseError}</p>}

                {effectivePurchase && (
                  <div className="mt-3 flex items-center justify-between gap-3 rounded-lg border border-border/60 p-3 text-sm">
                    <div>
                      <Badge
                        className={
                          effectivePurchase.status === "completed"
                            ? "bg-emerald-500/15 text-emerald-600"
                            : effectivePurchase.status === "pending"
                              ? "bg-amber-500/15 text-amber-600"
                              : "bg-red-500/15 text-red-600"
                        }
                      >
                        {effectivePurchase.status}
                      </Badge>
                      <p className="mt-1 text-xs text-muted">
                        {t(`billing:org.purchase.status.${effectivePurchase.status}`)}
                      </p>
                      {effectivePurchase.status === "pending" && !effectivePurchase.gatewayEnabled && (
                        <p className="mt-1 text-xs text-amber-600">{t("billing:org.purchase.gatewayDisabled")}</p>
                      )}
                      {effectivePurchase.status === "pending" &&
                        effectivePurchase.gatewayEnabled &&
                        (checkoutState === "dismissed" || checkoutState === "error") && (
                          <p className="mt-1 text-xs text-muted">{t("billing:org.purchase.checkoutDismissed")}</p>
                        )}
                    </div>
                    <div className="flex items-center gap-2">
                      {effectivePurchase.status === "pending" &&
                        effectivePurchase.gatewayEnabled &&
                        (checkoutState === "dismissed" || checkoutState === "error") && (
                          <Button onClick={handleRetryCheckout} disabled={retrying}>
                            {t("billing:org.purchase.retry")}
                          </Button>
                        )}
                      <Button onClick={handleRefreshBalance}>{t("billing:org.purchase.refreshBalance")}</Button>
                    </div>
                  </div>
                )}
              </Card>

              <Card className="p-4">
                <h2 className="mb-3 text-sm font-semibold text-fg">{t("billing:org.ledger.title")}</h2>
                {ledgerQ.data && ledgerQ.data.length > 0 ? (
                  <ul className="space-y-1.5">
                    {ledgerQ.data.map((entry) => (
                      <li key={entry.id} className="flex items-center justify-between gap-3 rounded-lg px-2 py-1.5 text-sm">
                        <div className="min-w-0">
                          <div className="truncate text-fg">{t(`billing:org.ledger.reasons.${entry.reason}`, { defaultValue: entry.reason })}</div>
                          <div className="text-xs text-muted">{new Date(entry.createdAt).toLocaleString()}</div>
                        </div>
                        <div className="flex shrink-0 items-center gap-2">
                          <Badge className={entry.delta >= 0 ? "bg-emerald-500/15 text-emerald-600" : "bg-red-500/15 text-red-600"}>
                            {entry.delta >= 0 ? "+" : ""}
                            {entry.delta}
                          </Badge>
                          <span className="tabular-nums text-muted">{entry.balanceAfter}</span>
                        </div>
                      </li>
                    ))}
                  </ul>
                ) : (
                  <p className="text-sm text-muted">{t("billing:org.ledger.empty")}</p>
                )}
              </Card>
            </>
          )}
        </div>
      </div>
    </div>
  );
}

function Row({ label, value, strong }: { label: string; value: string; strong?: boolean }) {
  return (
    <div className="flex items-center justify-between">
      <span className="text-muted">{label}</span>
      <span className={strong ? "font-semibold text-fg" : "text-fg"}>{value}</span>
    </div>
  );
}

function MonthlyCostRow({
  label,
  credits,
  referenceCents,
  currentCents,
  t,
}: {
  label: string;
  credits?: number;
  referenceCents?: number;
  currentCents?: number;
  t: (key: string, opts?: Record<string, unknown>) => string;
}) {
  return (
    <div className="rounded-lg border border-border/60 p-3">
      <div className="text-xs text-muted">{label}</div>
      <div className="mt-0.5 text-lg font-semibold tabular-nums text-fg">
        {credits !== undefined ? t("billing:org.monthlyCost.creditsPerMonth", { count: credits }) : "—"}
      </div>
      {referenceCents !== undefined && currentCents !== undefined && (
        <div className="mt-1 text-xs text-muted">
          <span className="line-through">{formatCents(referenceCents)}</span>{" "}
          <span className="font-medium text-fg">{formatCents(currentCents)}</span>
        </div>
      )}
    </div>
  );
}
