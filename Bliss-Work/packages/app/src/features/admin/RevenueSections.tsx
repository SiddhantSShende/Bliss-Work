import { useState } from "react";
import { BadgeCheck, Coins, RefreshCw } from "lucide-react";
import { BarChart, Button } from "@taskboard/ui";
import type { AdminApi } from "./api";
import type {
  CreditSummary,
  CreditsResponse,
  CurrencyResponse,
  LedgerResponse,
  Metric,
  TrialsResponse,
} from "./types";
import {
  DataTable,
  EmptyBlock,
  ErrorBlock,
  ExportButton,
  LoadingBlock,
  MetricCard,
  Pagination,
  Panel,
  SectionHeading,
  StatusBadge,
  Td,
  Th,
  UnavailableBanner,
  formatCents,
  formatDate,
  formatDateTime,
  formatMetricValue,
  shortId,
} from "./ui";
import { useAdminData } from "./ui";
import type { AdminFilters } from "./OverviewSection";

function unavailableMetric(reason: string, lifetime = false): Metric {
  return {
    value: null,
    previous: null,
    changePct: null,
    available: false,
    reason,
    lifetime,
    unit: null,
  };
}

function numberMetric(value: number, previous: number | null = null, changePct: number | null = null, lifetime = false): Metric {
  return {
    value,
    previous,
    changePct,
    available: true,
    reason: null,
    lifetime,
    unit: null,
  };
}

export function CreditsSection({ api, filters }: { api: AdminApi; filters: AdminFilters }) {
  const data = useAdminData<CreditsResponse>(api, "/credits", {
    from: filters.from,
    to: filters.to,
    workspace: filters.workspace,
  });
  const [ledgerPage, setLedgerPage] = useState(1);
  const ledger = useAdminData<LedgerResponse>(api, "/ledger", {
    from: filters.from,
    to: filters.to,
    workspace: filters.workspace,
    page: ledgerPage,
    pageSize: 25,
  });

  if (data.loading) return <LoadingBlock label="Loading credit analytics…" />;
  if (data.error) return <ErrorBlock message={data.error} onRetry={data.reload} />;
  if (!data.data) return null;

  const summary = data.data.summary as Partial<CreditSummary>;
  const billingReady = data.data.available;
  const reason = data.data.reason ?? "billingdb is not deployed or configured.";
  const byWorkspace = data.data.byWorkspace ?? summary.byWorkspace ?? [];
  const byReference = data.data.byReference ?? summary.byReference ?? [];

  const purchased = billingReady && typeof summary.purchasedCredits === "number"
    ? numberMetric(summary.purchasedCredits, summary.prevPurchasedCredits ?? null, summary.purchaseChangePct ?? null)
    : unavailableMetric(reason);
  const consumed = billingReady && typeof summary.consumedCredits === "number"
    ? numberMetric(summary.consumedCredits, summary.prevConsumedCredits ?? null, summary.consumptionChangePct ?? null)
    : unavailableMetric(reason);
  const outstanding = billingReady && typeof summary.outstandingCredits === "number"
    ? numberMetric(summary.outstandingCredits, null, null, true)
    : unavailableMetric(reason, true);
  const granted = billingReady && typeof summary.grantedFreeCredits === "number"
    ? numberMetric(summary.grantedFreeCredits)
    : unavailableMetric(reason);

  return (
    <div className="space-y-4">
      <SectionHeading
        eyebrow="Revenue"
        title="Credits"
        description="Credits are a usage unit, not money. They are never added to a currency. Exemptions waive the charge at the ledger choke point, and each waived usage is counted on its grant."
        actions={
          <>
            <Button size="sm" variant="secondary" onClick={data.reload} loading={data.refreshing}>
              <RefreshCw className="h-3.5 w-3.5" /> Refresh
            </Button>
            <ExportButton
              api={api}
              path="/export/ledger.csv"
              label="Export ledger"
              params={{ from: filters.from, to: filters.to, workspace: filters.workspace }}
            />
          </>
        }
      />

      {!billingReady && (
        <UnavailableBanner
          title="Credit metrics are unavailable"
          reason={`${reason} The panel will not substitute zeros for a missing billing database.`}
        />
      )}

      <div className="grid gap-3 sm:grid-cols-2 xl:grid-cols-4">
        <MetricCard label="Credits purchased" metric={purchased} />
        <MetricCard label="Credits consumed" metric={consumed} />
        <MetricCard label="Outstanding balance" metric={outstanding} />
        <MetricCard label="Credits granted free" metric={granted} />
      </div>

      {billingReady && (
        <div className="grid gap-4 lg:grid-cols-2">
          <Panel title="Purchases" description="Credits added by completed purchases.">
            {(summary.dailyPurchased?.length ?? 0) > 1 ? (
              <BarChart
                data={(summary.dailyPurchased ?? []).slice(-31).map((row) => ({ label: row.date, value: row.credits }))}
                height={170}
                format={(value) => value.toLocaleString()}
                valueLabel="Credits purchased"
              />
            ) : (
              <p className="py-8 text-center text-sm text-muted">No completed credit purchases in this range.</p>
            )}
          </Panel>
          <Panel title="Consumption" description="Credits debited, including membership renewals and feature usage.">
            {(summary.dailyConsumed?.length ?? 0) > 1 ? (
              <BarChart
                data={(summary.dailyConsumed ?? []).slice(-31).map((row) => ({ label: row.date, value: row.credits }))}
                height={170}
                format={(value) => value.toLocaleString()}
                valueLabel="Credits consumed"
              />
            ) : (
              <p className="py-8 text-center text-sm text-muted">No credit debits in this range.</p>
            )}
          </Panel>
        </div>
      )}

      <Panel
        title="Credits by workspace"
        description="Ledger activity grouped by tenant. The balance shown is the last recorded balance_after in the range, not a live account balance."
      >
        {!billingReady ? (
          <UnavailableBanner title="Unavailable" reason={reason} />
        ) : byWorkspace.length === 0 ? (
          <EmptyBlock title="No ledger activity in range" hint="Credit purchases and debits appear here once billing is used." />
        ) : (
          <DataTable>
            <thead>
              <tr>
                <Th>Workspace</Th>
                <Th>Credits granted</Th>
                <Th>Credits consumed</Th>
                <Th>Last balance</Th>
              </tr>
            </thead>
            <tbody>
              {byWorkspace.map((row) => (
                <tr key={row.workspaceId}>
                  <Td><span className="font-mono text-xs">{shortId(row.workspaceId, 12)}</span></Td>
                  <Td>{row.granted.toLocaleString()}</Td>
                  <Td>{row.consumed.toLocaleString()}</Td>
                  <Td>{row.balanceAfter.toLocaleString()}</Td>
                </tr>
              ))}
            </tbody>
          </DataTable>
        )}
      </Panel>

      <Panel
        title="Credits by reference"
        description="What the debit was attached to. The ledger records reference_type/reference_id, but not user, module, feature or monetary currency."
      >
        {byReference.length === 0 ? (
          <EmptyBlock title="No attributed debits" hint={billingReady ? "No debits in this range." : reason} />
        ) : (
          <DataTable>
            <thead>
              <tr>
                <Th>Reference type</Th>
                <Th>Reference</Th>
                <Th>Credits consumed</Th>
              </tr>
            </thead>
            <tbody>
              {byReference.map((row) => (
                <tr key={`${row.referenceType}:${row.referenceId}`}>
                  <Td><StatusBadge status={row.referenceType} /></Td>
                  <Td><span className="font-mono text-xs">{row.referenceId ? shortId(row.referenceId, 20) : "—"}</span></Td>
                  <Td>{row.consumed.toLocaleString()}</Td>
                </tr>
              ))}
            </tbody>
          </DataTable>
        )}
      </Panel>

      <div className="grid gap-4 lg:grid-cols-2">
        <Panel title="Exemption impact" description="Exemptions waive charges without changing the ledger's append-only shape.">
          <div className="flex flex-wrap items-end gap-6">
            <div>
              <p className="text-2xl font-semibold text-fg">{data.data.exemptions.active}</p>
              <p className="text-xs text-muted">active exemptions</p>
            </div>
            <div>
              <p className="text-2xl font-semibold text-fg">{data.data.exemptions.usageEvents.toLocaleString()}</p>
              <p className="text-xs text-muted">usage events covered</p>
            </div>
            <div>
              <p className="text-2xl font-semibold text-fg">{data.data.exemptions.expiringSoon}</p>
              <p className="text-xs text-muted">expiring in 7 days</p>
            </div>
          </div>
          <p className="mt-3 text-[11px] text-muted">{data.data.exemptions.creditsSavedReason}</p>
          <p className="mt-1 text-[11px] text-muted">Precedence: {data.data.exemptions.precedence}</p>
        </Panel>
        <Panel title="Data notes" description="What the credit model does and does not record.">
          <ul className="space-y-2 text-xs text-muted">
            {data.data.notes.map((note) => (
              <li key={note} className="flex gap-2">
                <Coins className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                <span>{note}</span>
              </li>
            ))}
          </ul>
        </Panel>
      </div>

      <Panel
        title="Credit ledger"
        description="Append-only ledger. A zero-delta exemption_applied row is written when a debit was waived."
        actions={
          <Button size="sm" variant="secondary" onClick={ledger.reload} loading={ledger.refreshing}>
            Refresh ledger
          </Button>
        }
      >
        {ledger.loading ? (
          <LoadingBlock label="Loading ledger…" />
        ) : ledger.error ? (
          <ErrorBlock message={ledger.error} onRetry={ledger.reload} />
        ) : !ledger.data?.available ? (
          <UnavailableBanner title="Ledger unavailable" reason={ledger.data?.reason ?? reason} />
        ) : ledger.data.items.length === 0 ? (
          <EmptyBlock title="No ledger entries" hint="Ledger entries appear when credits are granted or spent." />
        ) : (
          <>
            <DataTable>
              <thead>
                <tr>
                  <Th>When</Th>
                  <Th>Workspace</Th>
                  <Th>Delta</Th>
                  <Th>Balance after</Th>
                  <Th>Reason</Th>
                  <Th>Reference</Th>
                  <Th>Recorded attributes</Th>
                </tr>
              </thead>
              <tbody>
                {ledger.data.items.map((entry) => (
                  <tr key={entry.id}>
                    <Td><span className="text-xs text-muted">{formatDateTime(entry.createdAt)}</span></Td>
                    <Td><span className="font-mono text-xs">{shortId(entry.workspaceId, 12)}</span></Td>
                    <Td>
                      <span className={entry.delta > 0 ? "font-semibold text-success" : entry.delta < 0 ? "font-semibold text-danger" : "font-semibold text-muted"}>
                        {entry.delta > 0 ? "+" : ""}{entry.delta.toLocaleString()}
                      </span>
                    </Td>
                    <Td>{entry.balanceAfter.toLocaleString()}</Td>
                    <Td><span className="text-xs">{entry.reason}</span></Td>
                    <Td>
                      <span className="text-[11px] text-muted">
                        {entry.referenceType ?? "—"}{entry.referenceId ? ` · ${shortId(entry.referenceId, 14)}` : ""}
                      </span>
                    </Td>
                    <Td><span className="text-[11px] text-warning">user/currency not recorded</span></Td>
                  </tr>
                ))}
              </tbody>
            </DataTable>
            <Pagination page={ledger.data.page} pageSize={ledger.data.pageSize} total={ledger.data.total} onChange={setLedgerPage} />
          </>
        )}
      </Panel>
    </div>
  );
}

export function TrialsSection({ api, filters }: { api: AdminApi; filters: AdminFilters }) {
  const data = useAdminData<TrialsResponse>(api, "/trials", {
    from: filters.from,
    to: filters.to,
    workspace: filters.workspace,
  });

  if (data.loading) return <LoadingBlock label="Loading trial analytics…" />;
  if (data.error) return <ErrorBlock message={data.error} onRetry={data.reload} />;
  if (!data.data) return null;

  return (
    <div className="space-y-4">
      <SectionHeading
        eyebrow="Revenue"
        title="Free trials"
        description="Trial state from the per-membership billing lifecycle. A trial-to-paid conversion rate is not shown unless the lifecycle records a cancellation event."
      />
      {!data.data.available && (
        <UnavailableBanner title="Trial metrics are unavailable" reason={data.data.reason ?? "billingdb is not deployed or configured."} />
      )}
      <div className="grid gap-3 sm:grid-cols-2 xl:grid-cols-4">
        {Object.entries(data.data.metrics).map(([key, metric]) => (
          <MetricCard
            key={key}
            label={labelize(key)}
            metric={metric}
            hint={
              key === "activeTrials"
                ? "Current snapshot"
                : key === "endingSoon"
                  ? "Current snapshot · trials ending within 7 days"
                  : key === "startedTrials"
                    ? "Trials started in the selected period"
                    : key === "endedTrials"
                      ? "Trial end date falls in the selected period"
                      : undefined
            }
          />
        ))}
      </div>

      <Panel title="Trial-to-paid conversion" description="Only available if the billing lifecycle records a trial cancellation or expiry reason.">
        <div className="flex items-start gap-3 rounded-xl border border-border/60 p-3">
          <BadgeCheck className="mt-0.5 h-4 w-4 text-warning" />
          <div>
            <p className="text-sm font-medium text-fg">Not calculated</p>
            <p className="mt-1 text-xs text-muted">{data.data.conversionReason ?? "No conversion event is recorded."}</p>
          </div>
        </div>
      </Panel>

      <Panel title="Trials" description="Latest trial records across workspaces.">
        {data.data.trials.length === 0 ? (
          <EmptyBlock title={data.data.available ? "No trials yet" : "Trial data unavailable"} hint={data.data.available ? "Trial records appear when a workspace starts one." : data.data.reason ?? undefined} />
        ) : (
          <DataTable>
            <thead>
              <tr>
                <Th>Workspace</Th>
                <Th>User</Th>
                <Th>Status</Th>
                <Th>Started</Th>
                <Th>Ends</Th>
                <Th>Monthly credits</Th>
                <Th>Next renewal</Th>
              </tr>
            </thead>
            <tbody>
              {data.data.trials.map((trial) => (
                <tr key={`${trial.workspaceId}:${trial.userId}:${trial.startedAt ?? ""}`}>
                  <Td><span className="font-mono text-xs">{shortId(trial.workspaceId, 12)}</span></Td>
                  <Td><span className="font-mono text-xs">{shortId(trial.userId, 12)}</span></Td>
                  <Td><StatusBadge status={trial.status} /></Td>
                  <Td>{formatDate(trial.startedAt)}</Td>
                  <Td>{formatDate(trial.endsAt)}</Td>
                  <Td>{trial.monthlyCredits.toLocaleString()}</Td>
                  <Td>{formatDate(trial.nextRenewalAt)}</Td>
                </tr>
              ))}
            </tbody>
          </DataTable>
        )}
      </Panel>
    </div>
  );
}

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

function labelize(value: string): string {
  return value.replaceAll(/([A-Z])/g, " $1").replace(/^./, (char) => char.toUpperCase());
}
