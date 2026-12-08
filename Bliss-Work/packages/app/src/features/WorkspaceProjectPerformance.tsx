import { useTranslation } from "react-i18next";
import type { ProjectPerformanceDTO } from "@taskboard/shared";
import { TrendDelta } from "./WorkspaceOverviewShared";

/** Ranked list of EVERY qualifying project (the server no longer caps it) by task volume — name, closed/total, LIFECYCLE
 *  completion rate (one purple progress bar sized by the server's rate, with a completed · ignored · remaining breakdown beneath)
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
        // Same 3% sliver as the original bar so a tiny non-zero rate stays visible; a true 0% stays empty.
        const fill = p.completionRate > 0 ? Math.min(100, Math.max(3, p.completionRate)) : 0;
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
              role="progressbar"
              aria-label={p.name}
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={Math.round(p.completionRate)}
              title={breakdown}
            >
              {/* One purple fill sized by the backend's authoritative lifecycle rate
               *  ((completed + ignored) / total) — no second calculation here. */}
              <div
                className="h-full rounded-full"
                style={{ width: `${fill}%`, background: "var(--color-chart-ink)" }}
              />
            </div>
            <span className="mt-0.5 block truncate whitespace-nowrap text-[10px] text-muted" title={breakdown}>
              {breakdown}
            </span>
          </div>
          <span className="shrink-0 whitespace-nowrap text-right text-xs tabular-nums text-muted">
            {closed}/{p.totalUniqueTasks} ({Math.round(p.completionRate)}%)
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
