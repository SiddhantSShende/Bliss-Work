import { useState } from "react";
import { Coins, RefreshCw } from "lucide-react";
import { BarChart, Button } from "@taskboard/ui";
import type { AdminApi } from "./api";
import type { CreditSummary, CreditsResponse, LedgerResponse, Metric } from "./types";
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
  formatDateTime,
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
