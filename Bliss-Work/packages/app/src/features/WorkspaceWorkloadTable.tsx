import { useTranslation } from "react-i18next";
import type { WorkloadBreakdownDTO } from "@taskboard/shared";

/** A real <table> — a lookup ("who's carrying what"), not a shape to read, the
 *  same reasoning OrgActivity.tsx uses for its one table.
 *
 *  Five columns: Person, Assigned, Completed, Ignored, In progress. There is
 *  deliberately no Progress column: the completion/resolution rates are still on
 *  every WorkloadBreakdownDTO row (the scatter chart plots completionRate), they
 *  just aren't drawn here. The freed width goes to the remaining columns: the
 *  table is auto-layout, so the browser shares the card's width across all five
 *  and a column only grows past its label because there is room. Headers stay on
 *  one line (they wrap at a word break, at a slightly smaller size, once the card
 *  is narrower than 22rem) and each header sits in the same box as its values.
 *  The Person column has a preferred share and truncates, so a long name can
 *  never push the numbers out or force a sideways scroll. */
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
  const numeric = "px-1 py-2 text-right";
  const numericHead = `${numeric} whitespace-nowrap font-medium @max-[22rem]:whitespace-normal @max-[22rem]:leading-tight`;
  return (
    <div className="@container overflow-x-auto rounded-xl border border-border/60">
      <table className="w-full text-sm">
        <caption className="sr-only">{t("a11y:tables.workload")}</caption>
        <thead>
          <tr className="border-b border-border/60 text-left text-xs text-muted @max-[22rem]:text-[11px]">
            <th scope="col" className="w-[30%] max-w-0 truncate px-1.5 py-2 font-medium @max-[22rem]:w-[26%]">{t("tasks:analyticsHub.overview.workloadTable.person")}</th>
            <th scope="col" className={numericHead}>{t("tasks:analyticsHub.overview.workloadTable.assigned")}</th>
            <th scope="col" className={numericHead}>{t("tasks:analyticsHub.overview.workloadTable.completed")}</th>
            <th scope="col" className={numericHead}>{t("tasks:analyticsHub.overview.workloadTable.ignored")}</th>
            <th scope="col" className={numericHead}>{t("tasks:analyticsHub.overview.workloadTable.inProgress")}</th>
          </tr>
        </thead>
        <tbody>
          {workload.map((w) => {
            const name = nameOf(w.assigneeId);
            return (
              <tr key={w.assigneeId} className="border-b border-border/40 last:border-0">
                <td className="max-w-0 truncate px-1.5 py-2 text-fg" title={name}>
                  {name}
                </td>
                <td className={`${numeric} tabular-nums text-muted`}>{w.assignedCount}</td>
                <td className={`${numeric} tabular-nums text-muted`}>{w.completedCount}</td>
                <td className={`${numeric} tabular-nums text-muted`}>{w.ignoredCount}</td>
                <td className={`${numeric} tabular-nums text-muted`}>{w.inProgressCount}</td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}
