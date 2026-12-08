import { useTranslation } from "react-i18next";
import type { ProjectPerformanceDTO } from "@taskboard/shared";
import { TrendDelta, pct } from "./WorkspaceOverviewShared";

/** Ranked list of EVERY qualifying project (the server no longer caps it) by task volume — name, closed/total, LIFECYCLE
 *  completion rate (a two-segment progress bar: completed work, then ignored work, which is closed but is not "done")
 *  and a trend indicator (this project's lifecycle completion rate vs the preceding period). Replaces the retired channel-wise ranking: the
 *  server now ranks real projects (tasks.projectId), never channels. */
export function ProjectPerformanceList({
  projects,
  emptyHint,
}: {
  projects: ProjectPerformanceDTO[];
  emptyHint: string;
}) {
  const { t } = useTranslation("tasks");
  if (projects.length === 0) return <p className="py-3 text-sm text-muted">{emptyHint}</p>;
  return (
    // Every qualifying project is listed; a long list scrolls inside the card
    // (overscroll-contain keeps the wheel from chaining into the page once the
    // list hits its end) instead of stretching the dashboard.
    <ul className="m-0 max-h-80 list-none space-y-3 overflow-y-auto overscroll-contain p-0 pr-1">
      {projects.map((p, i) => {
        const closed = p.completedUniqueTasks + p.ignoredUniqueTasks;
        const breakdown = t("tasks:analyticsHub.overview.projectPerformance.breakdown", {
          completed: p.completedUniqueTasks,
          ignored: p.ignoredUniqueTasks,
          remaining: p.remainingUniqueTasks,
        });
        return (
        <li key={p.projectId} className="flex items-center gap-3">
          <span className="w-4 shrink-0 text-xs tabular-nums text-muted">{i + 1}</span>
          <span className="w-24 shrink-0 truncate text-sm text-fg" title={p.name}>
            {p.name}
          </span>
          <div className="min-w-0 flex-1">
            <div
              className="h-2 w-full overflow-hidden rounded-full"
              style={{ background: "var(--color-chart-grid)" }}
            >
              <div className="flex h-full w-full" title={breakdown}>
                <div
                  className="h-full"
                  style={{
                    width: `${pct(p.completedUniqueTasks, p.totalUniqueTasks)}%`,
                    background: "var(--color-chart-ink)",
                  }}
                />
                <div
                  className="h-full"
                  style={{
                    width: `${pct(p.ignoredUniqueTasks, p.totalUniqueTasks)}%`,
                    background: "var(--color-muted)",
                  }}
                />
              </div>
            </div>
          </div>
          <span className="shrink-0 text-right text-xs tabular-nums text-muted" title={breakdown}>
            <span className="block">
              {closed}/{p.totalUniqueTasks} ({Math.round(p.completionRate)}%)
            </span>
            <span className="block text-[10px]">{breakdown}</span>
          </span>
          <span className="w-10 shrink-0 text-right text-[11px]">
            <TrendDelta deltaPct={p.trendPct} goodDirection="up" />
          </span>
        </li>
        );
      })}
    </ul>
  );
}
