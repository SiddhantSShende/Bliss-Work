import { useTranslation } from "react-i18next";
import type { KpiTrendDTO } from "@taskboard/shared";
import { StatTile } from "@taskboard/ui";
import { KpiTrendHint } from "./WorkspaceOverviewShared";

/** The four KPI cards — headline value, a sparkline of real daily event
 *  counts, and a colored delta against the preceding period. Built on the
 *  shared StatTile/Sparkline (packages/ui) rather than TaskAnalyticsParts'
 *  plain KpiTile, since this is the one place in the app a KPI needs a trend
 *  line; ChannelAnalyticsPanel/ProjectAnalyticsPanel keep using KpiTile. */
export function OverviewKpiGrid({
  totalTasks,
  completed,
  inProgress,
  overdue,
}: {
  totalTasks: KpiTrendDTO;
  completed: KpiTrendDTO;
  inProgress: KpiTrendDTO;
  overdue: KpiTrendDTO;
}) {
  const { t } = useTranslation("tasks");
  return (
    <div className="grid grid-cols-2 gap-3 lg:grid-cols-4">
      <StatTile
        label={t("tasks:analyticsHub.overview.kpis.total")}
        value={String(totalTasks.value)}
        trend={totalTasks.sparkline}
        trendPlacement="right"
        hint={<KpiTrendHint kpi={totalTasks} goodDirection="up" />}
      />
      <StatTile
        label={t("tasks:analyticsHub.overview.kpis.completed")}
        value={String(completed.value)}
        trend={completed.sparkline}
        trendPlacement="right"
        hint={<KpiTrendHint kpi={completed} goodDirection="up" />}
      />
      <StatTile
        label={t("tasks:analyticsHub.overview.kpis.inProgress")}
        value={String(inProgress.value)}
        trend={inProgress.sparkline}
        trendPlacement="right"
        hint={<KpiTrendHint kpi={inProgress} goodDirection="up" />}
      />
      <StatTile
        label={t("tasks:analyticsHub.overview.kpis.overdue")}
        value={String(overdue.value)}
        trend={overdue.sparkline}
        trendPlacement="right"
        hint={<KpiTrendHint kpi={overdue} goodDirection="down" />}
      />
    </div>
  );
}
