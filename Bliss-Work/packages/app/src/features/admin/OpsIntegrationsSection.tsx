import { Check } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@taskboard/ui";
import type { AdminApi } from "./api";
import type { IntegrationRow, IntegrationsResponse } from "./types";
import { EmptyBlock, ErrorBlock, LoadingBlock, Panel, SectionHeading, StatusBadge, formatDateTime } from "./ui";
import { useAdminData } from "./ui";

export function IntegrationsSection({ api }: { api: AdminApi }) {
  const data = useAdminData<IntegrationsResponse>(api, "/integrations");

  const update = async (provider: string, body: Record<string, string>) => {
    try {
      await api.patch(`/integrations/${provider}`, body);
      toast.success(`${provider} updated`);
      data.reload();
    } catch (err) {
      toast.error(err instanceof Error ? err.message : "Could not update the integration.");
    }
  };

  if (data.loading) return <LoadingBlock label="Loading integrations…" />;
  if (data.error) return <ErrorBlock message={data.error} onRetry={data.reload} />;
  if (!data.data) return null;

  const grouped = new Map<string, IntegrationRow[]>();
  for (const item of data.data.items) {
    const rows = grouped.get(item.category) ?? [];
    rows.push(item);
    grouped.set(item.category, rows);
  }

  return (
    <div className="space-y-4">
      <SectionHeading
        eyebrow="Operations"
        title="Integrations"
        description="External providers and their connection state. Credentials are configured through the deployment's secret store, never entered into this page. A connected status means an operator recorded it; provider metrics are only shown after a successful sync."
      />
      <div className="rounded-xl border border-border/60 bg-surface-2/40 p-3 text-xs text-muted">{data.data.note}</div>

      {[...grouped.entries()].map(([category, rows]) => (
        <div key={category}>
          <h3 className="mb-2 text-xs font-semibold uppercase tracking-[0.16em] text-muted">{category}</h3>
          <div className="grid gap-3 md:grid-cols-2 xl:grid-cols-3">
            {rows.map((item) => (
              <div key={item.provider} className="rounded-2xl border border-border/70 bg-surface p-4">
                <div className="flex items-start justify-between gap-2">
                  <div>
                    <p className="text-sm font-semibold capitalize text-fg">{item.provider}</p>
                    <p className="text-[11px] text-muted">{item.accountLabel ?? "No account label"}</p>
                  </div>
                  <StatusBadge status={item.status} />
                </div>
                <p className="mt-2 text-[11px] text-muted">Last sync: {formatDateTime(item.lastSyncAt)}</p>
                {item.setupHint && <p className="mt-2 rounded-lg bg-surface-2/60 p-2 text-[11px] text-muted">{item.setupHint}</p>}
                {item.lastSyncError && <p className="mt-2 text-[11px] text-danger">{item.lastSyncError}</p>}
                <div className="mt-3 flex flex-wrap gap-1">
                  <Button size="sm" variant="secondary" onClick={() => void update(item.provider, { status: "connected" })}>
                    <Check className="h-3.5 w-3.5" /> Mark connected
                  </Button>
                  {item.status === "connected" && (
                    <Button size="sm" variant="ghost" onClick={() => void update(item.provider, { status: "not_connected" })}>Disconnect</Button>
                  )}
                  <Button size="sm" variant="ghost" onClick={() => void update(item.provider, { status: "error", lastSyncError: "Operator marked this integration as failing." })}>
                    Report error
                  </Button>
                </div>
              </div>
            ))}
          </div>
        </div>
      ))}
      {data.data.items.length === 0 && (
        <EmptyBlock title="No integrations configured" hint="Provider rows are seeded by the admin migration and can be updated here." />
      )}

      <Panel title="Credentials & permissions" description="This page never accepts secrets.">
        <ul className="space-y-2 text-xs text-muted">
          <li>• Configure provider credentials via the deployment secret store, not a browser form.</li>
          <li>• Grant the narrowest scopes needed for read-only metrics.</li>
          <li>• A provider error is surfaced verbatim; it is not retried into a false success.</li>
          <li>• Payment provider credentials are not managed here: AEIV owns checkout and Razorpay for subscriptions.</li>
        </ul>
      </Panel>
    </div>
  );
}
