import { useTranslation } from "react-i18next";
import { useQuery } from "@tanstack/react-query";
import { CheckCircle2 } from "lucide-react";
import type { ApiClient, BillingDonationDTO } from "@taskboard/shared";

/** Presentational pieces of the donation card (SettingsSupport.tsx owns the flow). */

export function formatMoney(amountMinor: number, currency: string): string {
  try {
    return new Intl.NumberFormat(undefined, { style: "currency", currency }).format(amountMinor / 100);
  } catch {
    return `${(amountMinor / 100).toFixed(2)} ${currency}`; // unknown currency code from the server
  }
}

function formatDate(iso: string | null): string {
  const date = iso ? new Date(iso) : null;
  if (!date || Number.isNaN(date.getTime())) return "";
  return new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" }).format(date);
}

function StatusText({ status }: { status: BillingDonationDTO["status"] }) {
  const { t } = useTranslation("settings");
  return <>{t(`settings:support.donate.status.${status}`)}</>;
}

/** What the donor sees once AEIV has reported a result: amount, status, reference, and (once any part is
 *  returned) how much. Never shown for a donation merely because the donor came back from the payment page. */
export function DonationReceipt({ donation }: { donation: BillingDonationDTO }) {
  const { t } = useTranslation("settings");
  const reference = donation.transactionReference ?? donation.aeivReference;
  const date = formatDate(donation.completedAt ?? donation.createdAt);
  return (
    <dl role="status" className="grid max-w-md grid-cols-[auto_1fr] gap-x-4 gap-y-1 rounded-lg border border-border bg-surface p-3 text-sm">
      <dt className="text-muted">{t("settings:support.donate.receipt.amount")}</dt>
      <dd className="font-semibold text-fg">{formatMoney(donation.amountMinor, donation.currency)}</dd>
      <dt className="text-muted">{t("settings:support.donate.receipt.status")}</dt>
      <dd className="flex items-center gap-1 text-fg">
        {donation.status === "completed" && <CheckCircle2 size={14} className="text-emerald-500" />}
        <StatusText status={donation.status} />
      </dd>
      {donation.amountRefundedMinor > 0 && (
        <>
          <dt className="text-muted">{t("settings:support.donate.receipt.refunded")}</dt>
          <dd className="text-fg">{formatMoney(donation.amountRefundedMinor, donation.currency)}</dd>
        </>
      )}
      {reference && (
        <>
          <dt className="text-muted">{t("settings:support.donate.receipt.reference")}</dt>
          <dd className="break-all font-mono text-xs text-fg">{reference}</dd>
        </>
      )}
      {date && (
        <>
          <dt className="text-muted">{t("settings:support.donate.receipt.date")}</dt>
          <dd className="text-fg">{date}</dd>
        </>
      )}
    </dl>
  );
}

export function DonationHistory({
  api,
  enabled,
}: {
  api: Pick<ApiClient, "billingListDonations">;
  enabled: boolean;
}) {
  const { t } = useTranslation("settings");
  const query = useQuery({
    queryKey: ["settingsDonations"],
    queryFn: () => api.billingListDonations(10),
    enabled,
  });
  if (!enabled) return null;
  return (
    <section aria-label={t("settings:support.donate.history.title")} className="space-y-2">
      <h4 className="text-sm font-medium text-fg">{t("settings:support.donate.history.title")}</h4>
      {query.isError && (
        <p role="alert" className="text-sm text-red-500">{t("settings:support.donate.history.loadFailed")}</p>
      )}
      {query.data && query.data.length === 0 && (
        <p className="text-sm text-muted">{t("settings:support.donate.history.empty")}</p>
      )}
      {query.data && query.data.length > 0 && (
        <ul className="divide-y divide-border rounded-lg border border-border text-sm">
          {query.data.map((donation) => (
            <li key={donation.id} className="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1 px-3 py-2">
              <span className="font-semibold text-fg">{formatMoney(donation.amountMinor, donation.currency)}</span>
              <span className="text-muted"><StatusText status={donation.status} /></span>
              <span className="text-xs text-muted">{formatDate(donation.completedAt ?? donation.createdAt)}</span>
              {(donation.transactionReference ?? donation.aeivReference) && (
                <span className="w-full break-all font-mono text-xs text-muted">
                  {donation.transactionReference ?? donation.aeivReference}
                </span>
              )}
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
