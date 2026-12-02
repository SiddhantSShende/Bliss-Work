import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { CheckCircle2, Download, LoaderCircle } from "lucide-react";
import { Button } from "@taskboard/ui";
import type { ApiClient, BillingDonationDTO } from "@taskboard/shared";
import { downloadReceipt } from "./donationReceiptFile";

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

function StatusText({ status }: { status: string }) {
  const { t } = useTranslation("settings");
  return <>{t(`settings:support.donate.status.${status}`, { defaultValue: status })}</>;
}

const PAID_STATUSES = new Set(["completed", "partially_refunded", "refunded", "disputed"]);

/** A receipt exists once the payment was verified: the server says so, or the status implies it. */
export function hasReceipt(donation: Pick<BillingDonationDTO, "status" | "receiptAvailable">): boolean {
  return donation.receiptAvailable || PAID_STATUSES.has(donation.status);
}

/** Fetches the receipt record and downloads it as a small HTML file. One download at a time. */
export function useReceiptDownload(api: Pick<ApiClient, "billingDonationReceipt">) {
  const [busyId, setBusyId] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  async function download(donationId: string) {
    if (busyId) return;
    setBusyId(donationId);
    setFailed(false);
    try {
      downloadReceipt(await api.billingDonationReceipt(donationId));
    } catch {
      setFailed(true);
    } finally {
      setBusyId(null);
    }
  }
  return { download, busyId, failed };
}

function ReceiptButton({ donationId, busyId, onDownload }: { donationId: string; busyId: string | null; onDownload: (id: string) => void }) {
  const { t } = useTranslation("settings");
  return (
    <Button type="button" variant="subtle" size="sm" disabled={busyId !== null} onClick={() => onDownload(donationId)}>
      {busyId === donationId ? <LoaderCircle size={14} className="animate-spin" /> : <Download size={14} />}
      {t("settings:support.donate.receipt.download")}
    </Button>
  );
}

/** What the donor sees once the backend has reported a result: amount, status, reference, and (once any part is
 *  returned) how much. Never shown merely because Checkout's browser callback fired. */
export function DonationReceipt({
  donation,
  api,
}: {
  donation: BillingDonationDTO;
  api: Pick<ApiClient, "billingDonationReceipt">;
}) {
  const { t } = useTranslation("settings");
  const receipt = useReceiptDownload(api);
  const reference = donation.transactionReference;
  const date = formatDate(donation.completedAt ?? donation.createdAt);
  return (
    <div className="space-y-2">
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
      {hasReceipt(donation) && (
        <div className="flex flex-wrap items-center gap-2">
          <ReceiptButton donationId={donation.id} busyId={receipt.busyId} onDownload={(id) => void receipt.download(id)} />
          {receipt.failed && (
            <p role="alert" className="text-sm text-red-500">{t("settings:support.donate.receipt.downloadFailed")}</p>
          )}
        </div>
      )}
    </div>
  );
}

export function DonationHistory({
  api,
  enabled,
}: {
  api: Pick<ApiClient, "billingListDonations" | "billingDonationReceipt" | "billingRefreshDonation">;
  enabled: boolean;
}) {
  const { t } = useTranslation("settings");
  const queryClient = useQueryClient();
  const receipt = useReceiptDownload(api);
  const [checkingId, setCheckingId] = useState<string | null>(null);
  const query = useQuery({
    queryKey: ["settingsDonations"],
    queryFn: () => api.billingListDonations(10),
    enabled,
  });
  if (!enabled) return null;

  /** The donor asks the backend to re-sync a donation that has not reached a final state. */
  async function checkStatus(donationId: string) {
    if (checkingId) return;
    setCheckingId(donationId);
    try {
      await api.billingRefreshDonation(donationId);
    } catch {
      // the list below still shows the last known state
    } finally {
      setCheckingId(null);
      void queryClient.invalidateQueries({ queryKey: ["settingsDonations"] });
    }
  }

  return (
    <section aria-label={t("settings:support.donate.history.title")} className="space-y-2">
      <h4 className="text-sm font-medium text-fg">{t("settings:support.donate.history.title")}</h4>
      {query.isError && (
        <p role="alert" className="text-sm text-red-500">{t("settings:support.donate.history.loadFailed")}</p>
      )}
      {receipt.failed && (
        <p role="alert" className="text-sm text-red-500">{t("settings:support.donate.receipt.downloadFailed")}</p>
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
              {donation.transactionReference && (
                <span className="w-full break-all font-mono text-xs text-muted">{donation.transactionReference}</span>
              )}
              {(hasReceipt(donation) || donation.status === "processing" || (donation.status === "pending" && donation.hasOrder)) && (
                <span className="flex w-full flex-wrap gap-2">
                  {hasReceipt(donation) && (
                    <ReceiptButton donationId={donation.id} busyId={receipt.busyId} onDownload={(id) => void receipt.download(id)} />
                  )}
                  {(donation.status === "processing" || donation.status === "pending") && (
                    <Button
                      type="button"
                      variant="subtle"
                      size="sm"
                      disabled={checkingId !== null}
                      onClick={() => void checkStatus(donation.id)}
                    >
                      {t("settings:support.donate.history.checkStatus")}
                    </Button>
                  )}
                </span>
              )}
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
