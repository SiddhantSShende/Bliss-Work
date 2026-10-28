import { BadgeCheck } from "lucide-react";
import type { AdminApi } from "./api";
import type { TrialsResponse } from "./types";
import { DataTable, EmptyBlock, ErrorBlock, LoadingBlock, MetricCard, Panel, SectionHeading, StatusBadge, Td, Th, UnavailableBanner, formatDate, shortId } from "./ui";
import { useAdminData } from "./ui";
import type { AdminFilters } from "./OverviewSection";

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

function labelize(value: string): string {
  return value.replaceAll(/([A-Z])/g, " $1").replace(/^./, (char) => char.toUpperCase());
}
