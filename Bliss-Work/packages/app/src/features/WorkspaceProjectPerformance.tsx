import type { ProjectPerformanceDTO } from "@taskboard/shared";
import { TrendDelta } from "./WorkspaceOverviewShared";

/** Ranked list of EVERY qualifying project (the server no longer caps it) by task volume — name, completed/total, completion
 *  rate (progress bar) and a trend indicator (this project's completion rate
 *  vs the preceding period). Replaces the retired channel-wise ranking: the
 *  server now ranks real projects (tasks.projectId), never channels. */
export function ProjectPerformanceList({
  projects,
  emptyHint,
}: {
  projects: ProjectPerformanceDTO[];
  emptyHint: string;
}) {
  if (projects.length === 0) return <p className="py-3 text-sm text-muted">{emptyHint}</p>;
  return (
    // Every qualifying project is listed; a long list scrolls inside the card
    // (overscroll-contain keeps the wheel from chaining into the page once the
    // list hits its end) instead of stretching the dashboard.
    <ul className="m-0 max-h-80 list-none space-y-3 overflow-y-auto overscroll-contain p-0 pr-1">
      {projects.map((p, i) => (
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
              <div
                className="h-full rounded-full"
                style={{
                  width: `${Math.max(3, p.completionRate)}%`,
                  background: "var(--color-chart-ink)",
                }}
              />
            </div>
          </div>
          <span className="shrink-0 text-xs tabular-nums text-muted">
            {p.completedUniqueTasks}/{p.totalUniqueTasks} ({Math.round(p.completionRate)}%)
          </span>
          <span className="w-10 shrink-0 text-right text-[11px]">
            <TrendDelta deltaPct={p.trendPct} goodDirection="up" />
          </span>
        </li>
      ))}
    </ul>
  );
}
