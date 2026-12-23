import { useState } from "react";
import { ShieldCheck } from "lucide-react";
import { toast } from "sonner";
import { Button, Input } from "@taskboard/ui";
import type { AdminApi } from "./api";
import type { AuditResponse, AuditVerifyResponse } from "./types";
import {
  DataTable,
  EmptyBlock,
  ErrorBlock,
  ExportButton,
  LoadingBlock,
  Pagination,
  Panel,
  SectionHeading,
  StatusBadge,
  Td,
  Th,
  formatDateTime,
  shortId,
} from "./ui";
import { useAdminData } from "./ui";
import type { AdminFilters } from "./OverviewSection";

export function AuditSection({ api, filters }: { api: AdminApi; filters: AdminFilters }) {
  const [action, setAction] = useState("");
  const [outcome, setOutcome] = useState("");
  const [q, setQ] = useState("");
  const [page, setPage] = useState(1);
  const [verify, setVerify] = useState<AuditVerifyResponse | null>(null);
  const [verifying, setVerifying] = useState(false);
  const data = useAdminData<AuditResponse>(api, "/audit", {
    from: filters.from,
    to: filters.to,
    action,
    outcome,
    q,
    page,
    pageSize: 50,
  });

  const runVerify = async () => {
    setVerifying(true);
    try {
      setVerify(await api.get<AuditVerifyResponse>("/audit/verify"));
    } catch (err) {
      toast.error(err instanceof Error ? err.message : "Chain verification failed.");
    } finally {
      setVerifying(false);
    }
  };

  return (
    <div className="space-y-4">
      <SectionHeading
        eyebrow="Operations"
        title="Audit logs"
        description="Who changed what, from where, and with what outcome. Entries are append-only and hash-chained; verification recomputes the chain instead of trusting a flag."
        actions={
          <>
            <ExportButton
              api={api}
              path="/export/audit.csv"
              label="Export audit"
              params={{ from: filters.from, to: filters.to }}
            />
            <Button size="sm" onClick={() => void runVerify()} loading={verifying}>
              <ShieldCheck className="h-3.5 w-3.5" /> Verify chain
            </Button>
          </>
        }
      />

      {verify && (
        <div className={`rounded-xl border p-3 text-sm ${verify.valid ? "border-success/40 bg-success/10 text-fg" : "border-danger/40 bg-danger/10 text-fg"}`}>
          <p className="font-semibold">{verify.valid ? "Chain valid" : "Chain broken"}</p>
          <p className="mt-1 text-xs text-muted">
            {verify.checked.toLocaleString()} entries checked
            {verify.truncated ? " (verification truncated at the safety limit)" : ""}
            {verify.brokenAt ? ` · first break at ${verify.brokenAt}` : ""}
            {verify.reason ? ` · ${verify.reason}` : ""}
          </p>
        </div>
      )}

      <Panel>
        <div className="grid gap-2 sm:grid-cols-3">
          <label className="text-xs font-medium text-muted">
            Action
            <Input className="mt-1" value={action} placeholder="exemption.created" onChange={(event) => { setPage(1); setAction(event.target.value); }} />
          </label>
          <label className="text-xs font-medium text-muted">
            Outcome
            <select
              className="mt-1 h-11 w-full rounded-xl border border-border-strong bg-surface px-3 text-sm text-fg"
              value={outcome}
              onChange={(event) => { setPage(1); setOutcome(event.target.value); }}
            >
              <option value="">All outcomes</option>
              <option value="success">Success</option>
              <option value="failure">Failure</option>
            </select>
          </label>
          <label className="text-xs font-medium text-muted">
            Search
            <Input className="mt-1" value={q} placeholder="Actor, action or target id" onChange={(event) => { setPage(1); setQ(event.target.value); }} />
          </label>
        </div>
      </Panel>

      {data.loading ? (
        <LoadingBlock label="Loading audit log…" />
      ) : data.error ? (
        <ErrorBlock message={data.error} onRetry={data.reload} />
      ) : !data.data || data.data.items.length === 0 ? (
        <EmptyBlock title="No audit entries" hint="Sensitive admin actions such as grants, revocations and exports appear here." />
      ) : (
        <>
          <DataTable>
            <thead>
              <tr>
                <Th>When</Th>
                <Th>Actor</Th>
                <Th>Action</Th>
                <Th>Target</Th>
                <Th>Outcome</Th>
                <Th>Hash</Th>
              </tr>
            </thead>
            <tbody>
              {data.data.items.map((entry) => (
                <tr key={entry.id}>
                  <Td><span className="text-xs text-muted">{formatDateTime(entry.at)}</span></Td>
                  <Td><span className="text-xs">{entry.actorEmail ?? entry.actorId}</span></Td>
                  <Td><span className="font-mono text-xs">{entry.action}</span></Td>
                  <Td>
                    <span className="text-xs">{entry.targetType ?? "—"}</span>
                    <p className="font-mono text-[11px] text-muted">{shortId(entry.targetId, 16)}</p>
                  </Td>
                  <Td><StatusBadge status={entry.outcome} /></Td>
                  <Td><span className="font-mono text-[11px] text-muted" title={entry.entryHash ?? undefined}>{shortId(entry.entryHash, 10)}</span></Td>
                </tr>
              ))}
            </tbody>
          </DataTable>
          <Pagination page={data.data.page} pageSize={data.data.pageSize} total={data.data.total} onChange={setPage} />
        </>
      )}
    </div>
  );
}
