import { useTranslation } from "react-i18next";
import type { WorkloadBreakdownDTO } from "@taskboard/shared";

/** A real <table> — a lookup ("who's carrying what"), not a shape to read, the
 *  same reasoning OrgActivity.tsx uses for its one table. */
export function WorkloadMatrixTable({
  workload,
  nameOf,
  emptyHint,
}: {
  workload: WorkloadBreakdownDTO[];
  nameOf: (assigneeId: string) => string;
  emptyHint: string;
}) {
  const { t } = useTranslation("tasks");
  if (workload.length === 0) return <p className="py-3 text-sm text-muted">{emptyHint}</p>;
  return (
    <div className="overflow-x-auto rounded-xl border border-border/60">
      <table className="w-full text-sm">
        <thead>
          <tr className="border-b border-border/60 text-left text-xs text-muted">
            <th className="px-3 py-2 font-medium">{t("tasks:analyticsHub.overview.workloadTable.person")}</th>
            <th className="px-3 py-2 text-right font-medium">
              {t("tasks:analyticsHub.overview.workloadTable.assigned")}
            </th>
            <th className="px-3 py-2 text-right font-medium">
              {t("tasks:analyticsHub.overview.workloadTable.completed")}
            </th>
            <th className="px-3 py-2 text-right font-medium">
              {t("tasks:analyticsHub.overview.workloadTable.inProgress")}
            </th>
            <th className="px-3 py-2 font-medium">{t("tasks:analyticsHub.overview.workloadTable.progress")}</th>
          </tr>
        </thead>
        <tbody>
          {workload.map((w) => {
            const name = nameOf(w.assigneeId);
            return (
              <tr key={w.assigneeId} className="border-b border-border/40 last:border-0">
                <td className="max-w-[9rem] truncate px-3 py-2 text-fg" title={name}>
                  {name}
                </td>
                <td className="px-3 py-2 text-right tabular-nums text-muted">{w.assignedCount}</td>
                <td className="px-3 py-2 text-right tabular-nums text-muted">{w.completedCount}</td>
                <td className="px-3 py-2 text-right tabular-nums text-muted">{w.inProgressCount}</td>
                <td className="px-3 py-2">
                  <div
                    className="h-2 w-20 overflow-hidden rounded-full"
                    style={{ background: "var(--color-chart-grid)" }}
                  >
                    <div
                      className="h-full rounded-full"
                      style={{
                        width: `${Math.max(3, w.completionRate)}%`,
                        background: "var(--color-success)",
                      }}
                    />
                  </div>
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}
