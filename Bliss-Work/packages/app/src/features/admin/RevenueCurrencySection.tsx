import type { AdminApi } from "./api";
import type { CurrencyResponse } from "./types";
import { DataTable, EmptyBlock, ErrorBlock, LoadingBlock, Panel, SectionHeading, StatusBadge, Td, Th, UnavailableBanner, formatCents, formatDateTime } from "./ui";
import { useAdminData } from "./ui";
import type { AdminFilters } from "./OverviewSection";

export function CurrencySection({ api, filters }: { api: AdminApi; filters: AdminFilters }) {
  const data = useAdminData<CurrencyResponse>(api, "/currency", {
    from: filters.from,
    to: filters.to,
    workspace: filters.workspace,
    currency: filters.currency,
  });

  if (data.loading) return <LoadingBlock label="Loading payment analytics…" />;
  if (data.error) return <ErrorBlock message={data.error} onRetry={data.reload} />;
  if (!data.data) return null;

  return (
    <div className="space-y-4">
      <SectionHeading
        eyebrow="Revenue"
        title="Currency & payments"
        description="Revenue is grouped by the currency recorded on each purchase. Multiple currencies are never summed without an explicitly recorded FX rate and timestamp."
      />
      {!data.data.available && (
        <UnavailableBanner title="Payment metrics are unavailable" reason={data.data.reason ?? "billingdb is not deployed or configured."} />
      )}

      <div className="grid gap-3 md:grid-cols-2 xl:grid-cols-3">
        {data.data.byCurrency.map((currency) => (
          <div key={currency.currency} className="rounded-2xl border border-border/70 bg-surface p-4">
            <div className="flex items-center justify-between">
              <span className="text-sm font-semibold text-fg">{currency.currency}</span>
              <StatusBadge status="active" />
            </div>
            <p className="mt-2 text-2xl font-semibold tabular-nums text-fg">{formatCents(currency.amountCents, currency.currency)}</p>
            <p className="text-xs text-muted">{currency.purchases.toLocaleString()} purchases</p>
            <p className="mt-1 text-xs text-muted">{currency.credits.toLocaleString()} credits · avg {formatCents(currency.averageAmountCents, currency.currency)}</p>
          </div>
        ))}
        {data.data.byCurrency.length === 0 && (
          <div className="md:col-span-2 xl:col-span-3">
            <EmptyBlock title={data.data.available ? "No completed purchases" : "Currency data unavailable"} hint={data.data.available ? "No completed purchases in this range." : data.data.reason ?? undefined} />
          </div>
        )}
      </div>

      {data.data.canTotal === false && data.data.reasonIfNotTotalled && (
        <UnavailableBanner title="Combined revenue total intentionally hidden" reason={data.data.reasonIfNotTotalled} />
      )}
      {data.data.canTotal && data.data.totalAmountCents !== null && data.data.totalAmountCents !== undefined && (
        <Panel title="Combined total" description="Only shown when every purchase in range uses one currency.">
          <p className="text-3xl font-semibold tabular-nums text-fg">
            {formatCents(data.data.totalAmountCents, data.data.totalCurrency ?? null)}
          </p>
        </Panel>
      )}

      <div className="grid gap-4 lg:grid-cols-2">
        <Panel title="Purchase status" description="All attempts created in range.">
          {Object.keys(data.data.statusCounts).length === 0 ? (
            <p className="text-sm text-muted">No purchase attempts in range.</p>
          ) : (
            <div className="space-y-2">
              {Object.entries(data.data.statusCounts).map(([status, count]) => (
                <div key={status} className="flex items-center justify-between rounded-lg border border-border/50 px-3 py-2 text-sm">
                  <StatusBadge status={status} />
                  <span className="tabular-nums text-fg">{count.toLocaleString()}</span>
                </div>
              ))}
            </div>
          )}
        </Panel>
        <Panel title="Providers" description="Completed purchases grouped by gateway.">
          {data.data.providers.length === 0 ? (
            <p className="text-sm text-muted">No completed purchases in range.</p>
          ) : (
            <div className="space-y-2">
              {data.data.providers.map((provider) => (
                <div key={provider.provider} className="flex items-center justify-between rounded-lg border border-border/50 px-3 py-2 text-sm">
                  <span className="text-fg">{provider.provider}</span>
                  <span className="text-muted">{provider.purchases.toLocaleString()} · {provider.amountCents.toLocaleString()} minor units</span>
                </div>
              ))}
            </div>
          )}
        </Panel>
      </div>

      <Panel title="Recorded FX rates" description="Rates exactly as stored on each purchase. No conversion is recalculated in this panel.">
        {data.data.fxRecords.length === 0 ? (
          <EmptyBlock title="No FX records" hint="No purchase in range recorded a non-base currency conversion." />
        ) : (
          <DataTable>
            <thead>
              <tr>
                <Th>Currency</Th>
                <Th>Rate</Th>
                <Th>Source</Th>
                <Th>Quoted at</Th>
                <Th>Base (INR minor)</Th>
                <Th>Payable (INR minor)</Th>
                <Th>Purchases</Th>
              </tr>
            </thead>
            <tbody>
              {data.data.fxRecords.map((record, index) => (
                <tr key={`${record.currency}-${record.quotedAt ?? index}`}>
                  <Td>{record.currency}</Td>
                  <Td>{record.rate ?? "—"}</Td>
                  <Td>{record.source ?? "—"}</Td>
                  <Td>{formatDateTime(record.quotedAt)}</Td>
                  <Td>{record.baseInrCents?.toLocaleString() ?? "—"}</Td>
                  <Td>{record.totalPayableInrCents?.toLocaleString() ?? "—"}</Td>
                  <Td>{record.count}</Td>
                </tr>
              ))}
            </tbody>
          </DataTable>
        )}
      </Panel>

      <p className="text-[11px] text-muted">
        A blank currency or missing FX row is not backfilled from today's rate. Historical revenue is reported only with the conversion that was actually recorded at purchase time.
      </p>
    </div>
  );
}
