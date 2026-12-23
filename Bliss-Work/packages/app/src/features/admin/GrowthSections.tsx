import { Link } from "react-router-dom";
import { Activity, ArrowRight, DownloadCloud, MessageCircle, Radar } from "lucide-react";
import { Card } from "@taskboard/ui";
import type { AdminApi } from "./api";
import type { SocialResponse, UnavailableMetricResponse } from "./types";
import {
  DataTable,
  ErrorBlock,
  LoadingBlock,
  MetricCard,
  Panel,
  SectionHeading,
  StatusBadge,
  Td,
  Th,
  UnavailableBanner,
  formatDateTime,
} from "./ui";
import { useAdminData } from "./ui";

export function VisitorsSection({ api }: { api: AdminApi }) {
  const data = useAdminData<UnavailableMetricResponse>(api, "/visitors");
  if (data.loading) return <LoadingBlock label="Checking visitor instrumentation…" />;
  if (data.error) return <ErrorBlock message={data.error} onRetry={data.reload} />;
  if (!data.data) return null;

  return (
    <div className="space-y-4">
      <SectionHeading
        eyebrow="Growth"
        title="Website visitors & acquisition"
        description="Public-site traffic, referrers and the visitor → signup → trial funnel. This is intentionally empty until first-party visitor instrumentation is deployed."
      />
      <UnavailableBanner title="Visitor analytics are unavailable" reason={data.data.reason} />
      <div className="grid gap-3 sm:grid-cols-2 xl:grid-cols-4">
        {Object.entries(data.data.metrics ?? {}).map(([key, metric]) => (
          <MetricCard key={key} label={labelize(key)} metric={metric} />
        ))}
      </div>

      <div className="grid gap-4 lg:grid-cols-2">
        <Panel title="What must be instrumented" description="No raw request count will be presented as a unique visitor.">
          <ul className="space-y-2">
            {(data.data.instrumentationNeeded ?? []).map((item) => (
              <li key={item} className="flex gap-2 rounded-lg border border-border/50 p-3 text-sm text-fg">
                <Radar className="mt-0.5 h-4 w-4 shrink-0 text-accent-ink" />
                {item}
              </li>
            ))}
          </ul>
        </Panel>
        <Panel title="Acquisition funnel" description="Every stage requires an explicit attribution identifier.">
          <div className="space-y-2">
            {[
              ["Visit", "No visitor session"],
              ["Signup", "Registration exists; source not recorded"],
              ["Trial", "Billing trial state; source not recorded"],
              ["Paid", "Purchase state; trial-cancellation not recorded"],
            ].map(([stage, detail]) => (
              <div key={stage} className="flex items-center justify-between gap-3 rounded-lg border border-border/50 px-3 py-2 text-sm">
                <span className="font-medium text-fg">{stage}</span>
                <span className="text-right text-xs text-muted">{detail}</span>
              </div>
            ))}
          </div>
        </Panel>
      </div>
    </div>
  );
}

export function DownloadsSection({ api }: { api: AdminApi }) {
  const data = useAdminData<UnavailableMetricResponse>(api, "/downloads");
  if (data.loading) return <LoadingBlock label="Checking download instrumentation…" />;
  if (data.error) return <ErrorBlock message={data.error} onRetry={data.reload} />;
  if (!data.data) return null;

  return (
    <div className="space-y-4">
      <SectionHeading
        eyebrow="Growth"
        title="Downloads & installations"
        description="Installer downloads by platform, version and source, plus first-launch installations. A link click is not a download and a download is not an installation."
      />
      <UnavailableBanner title="Download analytics are unavailable" reason={data.data.reason} />

      <div className="grid gap-3 md:grid-cols-3">
        {(data.data.platforms ?? []).map((platform) => (
          <div key={platform.platform} className="rounded-2xl border border-border/70 bg-surface p-4">
            <div className="flex items-center justify-between gap-2">
              <span className="text-sm font-semibold text-fg">{platform.platform}</span>
              <StatusBadge status="not_connected" />
            </div>
            <p className="mt-3 text-2xl font-semibold text-muted">—</p>
            <p className="text-xs text-muted">downloads · installations</p>
          </div>
        ))}
      </div>

      <div className="grid gap-4 lg:grid-cols-2">
        <Panel title="Instrumentation required" description="Emit idempotent events at the server, not in the browser.">
          <ul className="space-y-2">
            {(data.data.instrumentationNeeded ?? []).map((item) => (
              <li key={item} className="flex gap-2 rounded-lg border border-border/50 p-3 text-sm text-fg">
                <DownloadCloud className="mt-0.5 h-4 w-4 shrink-0 text-accent-ink" />
                {item}
              </li>
            ))}
          </ul>
        </Panel>
        <Panel title="Why no estimate" description="A plausible number is worse than an honest gap here.">
          <p className="text-sm text-muted">
            CDN request logs include bots, retries and partial downloads; they are not unique installs. Until a signed
            installer endpoint records attempts and the app records first launch after consent, the panel shows no
            download or installation figure.
          </p>
          <Link to="/admin/dashboard/integrations" className="mt-3 inline-flex items-center gap-1 text-xs font-medium text-accent-ink hover:underline">
            Review integrations <ArrowRight className="h-3 w-3" />
          </Link>
        </Panel>
      </div>
    </div>
  );
}

export function SocialSection({ api }: { api: AdminApi }) {
  const data = useAdminData<SocialResponse>(api, "/social");
  if (data.loading) return <LoadingBlock label="Loading market sentiment…" />;
  if (data.error) return <ErrorBlock message={data.error} onRetry={data.reload} />;
  if (!data.data) return null;

  return (
    <div className="space-y-4">
      <SectionHeading
        eyebrow="Growth"
        title="Market sentiment"
        description="Official social-platform metrics and mention sentiment. No scraping, no inferred follower counts, no model score without a documented sample."
      />
      <UnavailableBanner title="Social metrics are unavailable" reason={data.data.reason} />

      <div className="grid gap-4 lg:grid-cols-3">
        {(data.data.accounts ?? []).map((account) => (
          <Card key={account.provider} className="p-4">
            <div className="flex items-center justify-between gap-2">
              <div className="flex items-center gap-2 text-sm font-semibold capitalize text-fg">
                <MessageCircle className="h-4 w-4 text-accent-ink" />
                {account.provider}
              </div>
              <StatusBadge status={account.status} />
            </div>
            <p className="mt-2 text-xs text-muted">{account.accountLabel ?? "No account connected"}</p>
            <p className="mt-1 text-[11px] text-muted">Last sync: {formatDateTime(account.lastSyncAt)}</p>
            {account.setupHint && <p className="mt-3 rounded-lg bg-surface-2/70 p-2 text-[11px] text-muted">{account.setupHint}</p>}
            {account.lastSyncError && <p className="mt-2 text-[11px] text-danger">{account.lastSyncError}</p>}
          </Card>
        ))}
        {(data.data.accounts ?? []).length === 0 && (
          <div className="lg:col-span-3">
            <Panel>
              <p className="text-sm text-muted">No social providers are configured.</p>
            </Panel>
          </div>
        )}
      </div>

      <div className="grid gap-4 lg:grid-cols-2">
        <Panel title="Sentiment" description="Requires an authorized mention feed and a documented classifier.">
          <div className="flex items-start gap-3 rounded-xl border border-border/60 p-3">
            <Activity className="mt-0.5 h-4 w-4 text-warning" />
            <div>
              <p className="text-sm font-medium text-fg">Not calculated</p>
              <p className="mt-1 text-xs text-muted">{data.data.sentiment.reason}</p>
            </div>
          </div>
        </Panel>
        <Panel title="Methodology" description="The panel will display these fields when a feed exists.">
          <DataTable>
            <thead>
              <tr>
                <Th>Field</Th>
                <Th>Current value</Th>
              </tr>
            </thead>
            <tbody>
              <tr><Td>Methodology</Td><Td><span className="text-muted">Not configured</span></Td></tr>
              <tr><Td>Sample size</Td><Td><span className="text-muted">—</span></Td></tr>
              <tr><Td>Confidence</Td><Td><span className="text-muted">—</span></Td></tr>
              <tr><Td>Sources</Td><Td><span className="text-muted">No authorized mention feed</span></Td></tr>
            </tbody>
          </DataTable>
        </Panel>
      </div>
    </div>
  );
}

function labelize(value: string): string {
  return value.replaceAll(/([A-Z])/g, " $1").replace(/^./, (char) => char.toUpperCase());
}
