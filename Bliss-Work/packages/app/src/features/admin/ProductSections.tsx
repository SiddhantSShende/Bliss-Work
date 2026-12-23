import { useState } from "react";
import { Globe2, LockKeyhole, MapPinned, MonitorSmartphone } from "lucide-react";
import { BarChart, RankedBars } from "@taskboard/ui";
import type { AdminApi } from "./api";
import type { GeoResponse, ModulesResponse, PlatformsResponse } from "./types";
import {
  DataTable,
  EmptyBlock,
  ErrorBlock,
  LoadingBlock,
  Panel,
  SectionHeading,
  StatusBadge,
  Td,
  Th,
  UnavailableBanner,
  formatDate,
  formatDateTime,
} from "./ui";
import { useAdminData } from "./ui";
import type { AdminFilters } from "./OverviewSection";

export function PlatformsSection({ api, filters }: { api: AdminApi; filters: AdminFilters }) {
  const data = useAdminData<PlatformsResponse>(api, "/platforms", {
    from: filters.from,
    to: filters.to,
    workspace: filters.workspace,
    platform: filters.platform,
  });

  if (data.loading) return <LoadingBlock label="Loading platform analytics…" />;
  if (data.error) return <ErrorBlock message={data.error} onRetry={data.reload} />;
  if (!data.data) return null;

  if (!data.data.available) {
    return (
      <div className="space-y-4">
        <SectionHeading eyebrow="Product" title="Platform analytics" description="Website, desktop and mobile activity." />
        <UnavailableBanner title="Telemetry is unavailable" reason={data.data.reason ?? "telemetrydb is not available."} />
      </div>
    );
  }

  const series = data.data.series;
  return (
    <div className="space-y-4">
      <SectionHeading
        eyebrow="Product"
        title="Platform analytics"
        description="Platform is inferred from the telemetry session source and a coarse device label. It is not a registration attribute, and Android is not instrumented yet."
      />

      <div className="grid gap-3 md:grid-cols-3">
        {data.data.platforms.map((platform) => (
          <div key={platform.key} className="rounded-2xl border border-border/70 bg-surface p-4">
            <div className="flex items-center justify-between gap-2">
              <div className="flex items-center gap-2 text-sm font-semibold text-fg">
                {platform.key === "desktop" ? <MonitorSmartphone className="h-4 w-4 text-accent-ink" /> : <Globe2 className="h-4 w-4 text-accent-ink" />}
                {platform.platform}
              </div>
              <StatusBadge status={platform.available ? "connected" : "not_connected"} />
            </div>
            {platform.available ? (
              <>
                <p className="mt-3 text-2xl font-semibold tabular-nums text-fg">{(platform.users ?? 0).toLocaleString()}</p>
                <p className="text-xs text-muted">distinct workspace accounts in range</p>
                <p className="mt-2 text-xs text-muted">
                  {(platform.sessions ?? 0).toLocaleString()} sessions
                  {typeof platform.avgSessionMinutes === "number" ? ` · ${platform.avgSessionMinutes} min avg` : ""}
                </p>
              </>
            ) : (
              <p className="mt-3 text-xs text-muted">{platform.reason}</p>
            )}
          </div>
        ))}
      </div>

      <Panel
        title="Activity over time"
        description={`${formatDate(filters.from)} → ${formatDate(filters.to)}. Days without recorded rollups are not drawn as zero.`}
      >
        {data.data.seriesAvailable === false ? (
          <UnavailableBanner title="Filtered activity unavailable" reason={data.data.seriesReason ?? "Daily activity cannot be filtered by platform."} />
        ) : series.length > 1 ? (
          <BarChart
            data={series.slice(-31).map((row) => ({
              label: row.date,
              value: row.activeUsers,
            }))}
            height={190}
            format={(value) => value.toLocaleString()}
            valueLabel="Active users"
          />
        ) : (
          <p className="py-8 text-center text-sm text-muted">No daily activity recorded for this range.</p>
        )}
      </Panel>

      <div className="grid gap-4 lg:grid-cols-2">
        <Panel title="Browsers" description="Website sessions only, derived from the stored device label.">
          {data.data.browsersAvailable === false ? (
            <UnavailableBanner title="Browser data unavailable" reason={data.data.browsersReason ?? "Browser labels are only available for website sessions."} />
          ) : (
            <RankedBars
              data={data.data.browsers.map((row) => ({
                key: row.browser,
                label: row.browser,
                value: row.sessions,
              }))}
              format={(value) => value.toLocaleString()}
              emptyHint="No browser-labelled website sessions in this range."
            />
          )}
        </Panel>
        <Panel title="Operating systems" description="Derived from the same low-entropy label; no user-agent string is exposed.">
          {data.data.operatingSystemsAvailable === false ? (
            <UnavailableBanner title="Operating-system data unavailable" reason={data.data.operatingSystemsReason ?? "Operating-system data is not platform-filtered."} />
          ) : <div className="space-y-4">
            {Object.entries(data.data.operatingSystems).map(([source, rows]) =>
              rows.length > 0 ? (
                <div key={source}>
                  <p className="mb-1 text-[11px] font-semibold uppercase tracking-wide text-muted">{source}</p>
                  <RankedBars
                    data={rows.map((row) => ({ key: `${source}-${row.os}`, label: row.os, value: row.sessions }))}
                    max={6}
                    format={(value) => value.toLocaleString()}
                  />
                </div>
              ) : null,
            )}
            {Object.values(data.data.operatingSystems).every((rows) => rows.length === 0) && (
              <p className="text-sm text-muted">No OS-labelled sessions in this range.</p>
            )}
          </div>}
        </Panel>
      </div>

      <div className="grid gap-4 lg:grid-cols-2">
        <Panel title="Credits by platform" description="Not attributable from the current ledger schema.">
          <UnavailableBanner title="Credit attribution unavailable" reason={data.data.creditsByPlatform?.reason ?? "credit_ledger has no platform column."} />
        </Panel>
        <Panel title="Downloads by platform" description="Installer telemetry is not deployed.">
          <UnavailableBanner title="Download attribution unavailable" reason={data.data.downloadsByPlatform?.reason ?? "Download events are not instrumented."} />
        </Panel>
      </div>
    </div>
  );
}

export function ModulesSection({ api, filters }: { api: AdminApi; filters: AdminFilters }) {
  const [rankBy, setRankBy] = useState("events");
  const data = useAdminData<ModulesResponse>(api, "/modules", {
    from: filters.from,
    to: filters.to,
    workspace: filters.workspace,
    rankBy,
  });

  if (data.loading) return <LoadingBlock label="Loading module usage…" />;
  if (data.error) return <ErrorBlock message={data.error} onRetry={data.reload} />;
  if (!data.data) return null;

  return (
    <div className="space-y-4">
      <SectionHeading
        eyebrow="Product"
        title="Modules & features"
        description="Which surfaces and actions are actually used, from durable telemetry rollups. Rankings are counts, not a priority score."
        actions={
          <select
            aria-label="Rank modules by"
            className="h-9 rounded-xl border border-border-strong bg-surface px-3 text-xs text-fg"
            value={rankBy}
            onChange={(event) => setRankBy(event.target.value)}
          >
            <option value="events">Rank by events</option>
            <option value="uniqueUsers">Rank by unique accounts</option>
          </select>
        }
      />

      {!data.data.available ? (
        <UnavailableBanner title="Telemetry unavailable" reason={data.data.reason ?? "telemetrydb is not available."} />
      ) : (
        <>
          <div className="grid gap-4 lg:grid-cols-2">
            <Panel title="Surfaces" description="Module-level destinations such as tasks, chats, channels or inbox.">
              <RankedBars
                data={data.data.surfaces.map((row) => ({
                  key: row.key,
                  label: row.name,
                  value: rankBy === "uniqueUsers" ? row.uniqueUsers : row.events,
                }))}
                max={10}
                format={(value) => value.toLocaleString()}
                emptyHint="No surface events recorded for this range."
              />
            </Panel>
            <Panel title="Actions" description="Recorded action keys such as task.completed or route.enter.">
              <RankedBars
                data={data.data.actions.map((row) => ({
                  key: row.key,
                  label: row.name,
                  value: rankBy === "uniqueUsers" ? row.uniqueUsers : row.events,
                }))}
                max={10}
                format={(value) => value.toLocaleString()}
                emptyHint="No action events recorded for this range."
              />
            </Panel>
          </div>

          <Panel title="Full usage table" description="Counts come from the same rollup; users are distinct workspace account IDs and workspaces are distinct org IDs.">
            {data.data.surfaces.length === 0 && data.data.actions.length === 0 ? (
              <EmptyBlock title="No module activity yet" hint="Once clients send telemetry, surfaces and actions appear here." />
            ) : (
              <DataTable>
                <thead>
                  <tr>
                    <Th>Metric</Th>
                    <Th>Key</Th>
                    <Th>Events</Th>
                    <Th>Unique accounts</Th>
                    <Th>Unique workspaces</Th>
                  </tr>
                </thead>
                <tbody>
                  {[...data.data.surfaces.map((row) => ({ ...row, kind: "Surface" })), ...data.data.actions.map((row) => ({ ...row, kind: "Action" }))].map((row) => (
                    <tr key={`${row.kind}-${row.key}`}>
                      <Td><span className="text-xs text-muted">{row.kind}</span></Td>
                      <Td><span className="font-mono text-xs">{row.key}</span></Td>
                      <Td>{row.events.toLocaleString()}</Td>
                      <Td>{row.uniqueUsers.toLocaleString()}</Td>
                      <Td>{row.uniqueWorkspaces.toLocaleString()}</Td>
                    </tr>
                  ))}
                </tbody>
              </DataTable>
            )}
          </Panel>

          <Panel title="Metrics that are not recorded" description="Explicit gaps rather than invented numbers.">
            <div className="grid gap-2 md:grid-cols-2">
              {data.data.unavailableMetrics.map((metric) => (
                <div key={metric.metric} className="rounded-xl border border-border/60 p-3">
                  <p className="text-xs font-semibold capitalize text-fg">{metric.metric.replaceAll(/([A-Z])/g, " $1")}</p>
                  <p className="mt-1 text-[11px] text-muted">{metric.reason}</p>
                </div>
              ))}
            </div>
          </Panel>
        </>
      )}
    </div>
  );
}

export function GeoSection({ api, filters }: { api: AdminApi; filters: AdminFilters }) {
  const data = useAdminData<GeoResponse>(api, "/geo", {
    from: filters.from,
    to: filters.to,
    workspace: filters.workspace,
  });

  if (data.loading) return <LoadingBlock label="Loading geographic data…" />;
  if (data.error) return <ErrorBlock message={data.error} onRetry={data.reload} />;
  if (!data.data) return null;

  return (
    <div className="space-y-4">
      <SectionHeading
        eyebrow="Product"
        title="Geographic distribution"
        description="Country/region/city analytics require a GeoIP provider. This page never infers a location from an IP, and never exposes a full address in a general view."
      />

      <div className="grid gap-3 md:grid-cols-3">
        <div className="rounded-2xl border border-border/70 bg-surface p-4">
          <MapPinned className="h-5 w-5 text-accent-ink" />
          <p className="mt-2 text-sm font-semibold text-fg">Country / region / city</p>
          <p className="mt-1 text-xs text-muted">Not available — no licensed GeoIP database is configured.</p>
        </div>
        <div className="rounded-2xl border border-border/70 bg-surface p-4">
          <Globe2 className="h-5 w-5 text-accent-ink" />
          <p className="mt-2 text-sm font-semibold text-fg">Network prefixes</p>
          <p className="mt-1 text-xs text-muted">Coarse /24 (IPv4) or /48 (IPv6) buckets already stored in plaintext.</p>
        </div>
        <div className="rounded-2xl border border-border/70 bg-surface p-4">
          <LockKeyhole className="h-5 w-5 text-accent-ink" />
          <p className="mt-2 text-sm font-semibold text-fg">Full IP addresses</p>
          <p className="mt-1 text-xs text-muted">{data.data.fullIpAccess.reason}</p>
        </div>
      </div>

      <UnavailableBanner title="Country-level geography is unavailable" reason={data.data.reason} />

      <Panel
        title="GeoIP integration"
        description="Configure the provider, then a background job can enrich new events. Historical events are not silently backfilled."
        actions={<StatusBadge status={data.data.geoip.status} />}
      >
        <div className="grid gap-3 sm:grid-cols-3">
          <div>
            <p className="text-[11px] text-muted">Status</p>
            <p className="mt-1 text-sm font-medium text-fg">{data.data.geoip.status}</p>
          </div>
          <div>
            <p className="text-[11px] text-muted">Last sync</p>
            <p className="mt-1 text-sm text-fg">{formatDateTime(data.data.geoip.lastSyncAt)}</p>
          </div>
          <div>
            <p className="text-[11px] text-muted">Setup</p>
            <p className="mt-1 text-sm text-fg">{data.data.geoip.setupHint ?? "No setup hint recorded."}</p>
          </div>
        </div>
        {data.data.geoip.lastSyncError && <p className="mt-2 text-xs text-danger">{data.data.geoip.lastSyncError}</p>}
      </Panel>

      <Panel title="Coarse network prefixes" description="Approximate network distribution. A prefix is not a location and is not attributed to a person.">
        {data.data.prefixes.length === 0 ? (
          <EmptyBlock title="No prefix data in range" hint="No sessions with a stored coarse prefix were recorded." />
        ) : (
          <DataTable>
            <thead>
              <tr>
                <Th>Prefix</Th>
                <Th>Sessions</Th>
                <Th>Users</Th>
              </tr>
            </thead>
            <tbody>
              {data.data.prefixes.map((row) => (
                <tr key={row.prefix}>
                  <Td><span className="font-mono text-xs">{row.prefix}</span></Td>
                  <Td>{row.sessions.toLocaleString()}</Td>
                  <Td>{row.users.toLocaleString()}</Td>
                </tr>
              ))}
            </tbody>
          </DataTable>
        )}
      </Panel>
    </div>
  );
}
