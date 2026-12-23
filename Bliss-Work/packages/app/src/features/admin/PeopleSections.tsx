import { useMemo, useState } from "react";
import { ChevronDown, ChevronRight, Search, UsersRound } from "lucide-react";
import { Button, Input } from "@taskboard/ui";
import type { AdminApi } from "./api";
import type { UserRow, UsersResponse, WorkspaceDetail, WorkspacesResponse } from "./types";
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
  formatDate,
  formatDateTime,
  shortId,
} from "./ui";
import { useAdminData } from "./ui";
import type { AdminFilters } from "./OverviewSection";

export function UsersSection({ api, filters }: { api: AdminApi; filters: AdminFilters }) {
  const [draft, setDraft] = useState("");
  const [q, setQ] = useState("");
  const [status, setStatus] = useState("");
  const [page, setPage] = useState(1);
  const data = useAdminData<UsersResponse>(api, "/users", {
    from: filters.from,
    to: filters.to,
    workspace: filters.workspace,
    q,
    status,
    page,
    pageSize: 25,
  });

  const applySearch = () => {
    setPage(1);
    setQ(draft.trim());
  };

  return (
    <div className="space-y-4">
      <SectionHeading
        eyebrow="Customers"
        title="Users"
        description="Platform-wide accounts. Email and display name are decrypted only for the page being returned. Search covers username and email; encrypted display names are not server-searched."
        actions={
          <ExportButton
            api={api}
            path="/export/users.csv"
            params={{ workspace: filters.workspace, q }}
          />
        }
      />

      <Panel>
        <div className="flex flex-wrap items-end gap-2">
          <div className="min-w-56 flex-1">
            <label className="mb-1 block text-[11px] font-medium text-muted" htmlFor="user-search">Search users</label>
            <div className="relative">
              <Search className="pointer-events-none absolute left-3 top-1/2 h-4 w-4 -translate-y-1/2 text-muted" />
              <Input
                id="user-search"
                className="pl-9"
                value={draft}
                placeholder="Username or exact email"
                onChange={(event) => setDraft(event.target.value)}
                onKeyDown={(event) => {
                  if (event.key === "Enter") applySearch();
                }}
              />
            </div>
          </div>
          <div>
            <label className="mb-1 block text-[11px] font-medium text-muted" htmlFor="user-status">Status</label>
            <select
              id="user-status"
              className="h-11 rounded-xl border border-border-strong bg-surface px-3 text-sm text-fg"
              value={status}
              onChange={(event) => {
                setPage(1);
                setStatus(event.target.value);
              }}
            >
              <option value="">All statuses</option>
              <option value="active">Active</option>
              <option value="suspended">Suspended</option>
              <option value="removed">Removed</option>
            </select>
          </div>
          <Button variant="secondary" onClick={applySearch}>Search</Button>
        </div>
      </Panel>

      {data.loading ? (
        <LoadingBlock label="Loading users…" />
      ) : data.error ? (
        <ErrorBlock message={data.error} onRetry={data.reload} />
      ) : !data.data || data.data.items.length === 0 ? (
        <EmptyBlock
          title={q || status ? "No users match these filters" : "No users yet"}
          hint={
            q || status
              ? "Try a different search or clear the status filter."
              : "When people create accounts, they appear here with their workspace, role and recent activity."
          }
        />
      ) : (
        <>
          <div className="flex items-center justify-between gap-2 px-1 text-xs text-muted">
            <span>{data.data.total.toLocaleString()} users</span>
            <span>Activity column is scoped to {formatDate(data.data.range.from)} → {formatDate(data.data.range.to)}</span>
          </div>
          <DataTable>
            <thead>
              <tr>
                <Th>User</Th>
                <Th>Workspace</Th>
                <Th>Role</Th>
                <Th>Status</Th>
                <Th>Last active</Th>
                <Th>Created</Th>
              </tr>
            </thead>
            <tbody>
              {data.data.items.map((user) => (
                <UserRowView key={user.id} user={user} />
              ))}
            </tbody>
          </DataTable>
          <Pagination
            page={data.data.page}
            pageSize={data.data.pageSize}
            total={data.data.total}
            onChange={setPage}
          />
        </>
      )}
    </div>
  );
}

function UserRowView({ user }: { user: UserRow }) {
  return (
    <tr className="hover:bg-surface-2/40">
      <Td>
        <div className="flex items-center gap-2">
          <span className="flex h-8 w-8 items-center justify-center rounded-full bg-accent-soft text-xs font-semibold text-accent-ink">
            {(user.displayName || user.username || "?").slice(0, 1).toUpperCase()}
          </span>
          <div className="min-w-0">
            <p className="truncate font-medium text-fg">{user.displayName || user.username}</p>
            <p className="truncate text-[11px] text-muted">{user.email ?? "Email unavailable"}</p>
          </div>
        </div>
      </Td>
      <Td>
        <p className="text-sm text-fg">{user.workspaceName}</p>
        <p className="text-[11px] text-muted">{user.plan}</p>
      </Td>
      <Td>
        <div className="flex flex-wrap gap-1">
          {user.roles.length > 0 ? user.roles.map((role) => <StatusBadge key={role} status={role} />) : <span className="text-muted">—</span>}
        </div>
      </Td>
      <Td><StatusBadge status={user.status} /></Td>
      <Td>
        {user.activity ? (
          <div className="text-xs">
            <p className="text-fg">{user.activity.lastSeenAt ? formatDateTime(user.activity.lastSeenAt) : "In range"}</p>
            <p className="text-muted">
              {user.activity.sessions} sessions · {user.activity.platforms.join(", ") || "unknown platform"}
            </p>
          </div>
        ) : (
          <span className="text-xs text-muted">No session in range</span>
        )}
      </Td>
      <Td><span className="text-xs text-muted">{formatDate(user.createdAt)}</span></Td>
    </tr>
  );
}

export function WorkspacesSection({ api, filters }: { api: AdminApi; filters: AdminFilters }) {
  const [draft, setDraft] = useState("");
  const [q, setQ] = useState("");
  const [page, setPage] = useState(1);
  const [selected, setSelected] = useState<string | null>(null);
  const data = useAdminData<WorkspacesResponse>(api, "/workspaces", {
    from: filters.from,
    to: filters.to,
    q,
    page,
    pageSize: 25,
  });

  return (
    <div className="space-y-4">
      <SectionHeading
        eyebrow="Customers"
        title="Workspaces"
        description="Tenant workspaces, their membership, telemetry activity and — when billingdb is connected — credit balance. Opening a workspace shows members, module usage and exemption state."
        actions={<ExportButton api={api} path="/export/workspaces.csv" />}
      />

      <Panel>
        <div className="flex flex-wrap items-end gap-2">
          <div className="min-w-56 flex-1">
            <label className="mb-1 block text-[11px] font-medium text-muted" htmlFor="workspace-search">Search workspaces</label>
            <div className="relative">
              <Search className="pointer-events-none absolute left-3 top-1/2 h-4 w-4 -translate-y-1/2 text-muted" />
              <Input
                id="workspace-search"
                className="pl-9"
                value={draft}
                placeholder="Workspace name or slug"
                onChange={(event) => setDraft(event.target.value)}
                onKeyDown={(event) => {
                  if (event.key === "Enter") {
                    setPage(1);
                    setQ(draft.trim());
                  }
                }}
              />
            </div>
          </div>
          <Button
            variant="secondary"
            onClick={() => {
              setPage(1);
              setQ(draft.trim());
            }}
          >
            Search
          </Button>
        </div>
      </Panel>

      {data.loading ? (
        <LoadingBlock label="Loading workspaces…" />
      ) : data.error ? (
        <ErrorBlock message={data.error} onRetry={data.reload} />
      ) : !data.data || data.data.items.length === 0 ? (
        <EmptyBlock title={q ? "No workspaces match" : "No workspaces yet"} hint={q ? "Try a different name or slug." : "Workspaces appear here when the first one is created."} />
      ) : (
        <>
          <DataTable>
            <thead>
              <tr>
                <Th>Workspace</Th>
                <Th>Plan</Th>
                <Th>Members</Th>
                <Th>Active in range</Th>
                <Th>Credits</Th>
                <Th>Created</Th>
                <Th><span className="sr-only">Open</span></Th>
              </tr>
            </thead>
            <tbody>
              {data.data.items.map((workspace) => (
                <tr
                  key={workspace.id}
                  className="cursor-pointer hover:bg-surface-2/40"
                  onClick={() => setSelected(selected === workspace.id ? null : workspace.id)}
                >
                  <Td>
                    {/* The row's click is a mouse shortcut; this button is the keyboard and
                        screen-reader path to the same toggle (A-04). */}
                    <button
                      type="button"
                      aria-expanded={selected === workspace.id}
                      className="flex items-center gap-2 text-left focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent-ink"
                      onClick={(e) => {
                        e.stopPropagation();
                        setSelected(selected === workspace.id ? null : workspace.id);
                      }}
                    >
                      {selected === workspace.id ? <ChevronDown aria-hidden="true" className="h-4 w-4 text-muted" /> : <ChevronRight aria-hidden="true" className="h-4 w-4 text-muted" />}
                      <span>
                        <span className="block font-medium text-fg">{workspace.name}</span>
                        <span className="block text-[11px] text-muted">{workspace.slug}</span>
                      </span>
                    </button>
                  </Td>
                  <Td><StatusBadge status={workspace.plan} /></Td>
                  <Td>{workspace.members.toLocaleString()} <span className="text-xs text-muted">({workspace.activeMembers} active)</span></Td>
                  <Td>
                    {workspace.activity ? (
                      <span className="text-xs">{workspace.activity.activeUsers} users · {workspace.activity.sessions} sessions</span>
                    ) : (
                      <span className="text-xs text-muted">No sessions in range</span>
                    )}
                  </Td>
                  <Td>
                    {workspace.credits.available ? (
                      <span className="tabular-nums">{workspace.credits.balance?.toLocaleString() ?? "0"}</span>
                    ) : (
                      <span className="text-xs text-warning" title={workspace.credits.reason}>Unavailable</span>
                    )}
                  </Td>
                  <Td><span className="text-xs text-muted">{formatDate(workspace.createdAt)}</span></Td>
                  <Td><span className="text-[11px] text-accent-ink">{selected === workspace.id ? "Close" : "Open"}</span></Td>
                </tr>
              ))}
            </tbody>
          </DataTable>
          <Pagination page={data.data.page} pageSize={data.data.pageSize} total={data.data.total} onChange={setPage} />
        </>
      )}

      {selected && <WorkspaceDetailPanel api={api} workspaceId={selected} filters={filters} onClose={() => setSelected(null)} />}
    </div>
  );
}

function WorkspaceDetailPanel({
  api,
  workspaceId,
  filters,
  onClose,
}: {
  api: AdminApi;
  workspaceId: string;
  filters: AdminFilters;
  onClose: () => void;
}) {
  const detail = useAdminData<WorkspaceDetail>(api, `/workspaces/${workspaceId}`, {
    from: filters.from,
    to: filters.to,
  });

  return (
    <Panel
      title="Workspace detail"
      description={`${shortId(workspaceId)} · ${formatDate(filters.from)} → ${formatDate(filters.to)}`}
      actions={<Button size="sm" variant="ghost" onClick={onClose}>Close</Button>}
    >
      {detail.loading ? (
        <LoadingBlock label="Loading workspace…" />
      ) : detail.error ? (
        <ErrorBlock message={detail.error} onRetry={detail.reload} />
      ) : !detail.data ? null : (
        <div className="space-y-4">
          <div className="grid gap-3 sm:grid-cols-4">
            <DetailStat label="Plan" value={detail.data.workspace.plan} />
            <DetailStat label="Members" value={detail.data.members.total.toLocaleString()} />
            <DetailStat label="Active users" value={detail.data.activity.activeUsers?.toLocaleString() ?? "0"} />
            <DetailStat
              label="Credit balance"
              value={detail.data.credits.available ? (detail.data.credits.purchasedCredits ?? 0).toLocaleString() : "Unavailable"}
            />
          </div>
          <div className="grid gap-4 lg:grid-cols-2">
            <div>
              <h4 className="mb-2 text-xs font-semibold uppercase tracking-wide text-muted">Members</h4>
              <div className="max-h-64 space-y-1.5 overflow-auto pr-1">
                {detail.data.members.items.slice(0, 50).map((member) => (
                  <div key={member.id} className="flex items-center justify-between gap-2 rounded-lg border border-border/50 px-2.5 py-1.5 text-xs">
                    <div className="min-w-0">
                      <p className="truncate font-medium text-fg">{member.displayName || member.username}</p>
                      <p className="truncate text-[11px] text-muted">{member.email ?? "Email unavailable"}</p>
                    </div>
                    <StatusBadge status={member.status} />
                  </div>
                ))}
                {detail.data.members.items.length === 0 && <p className="text-xs text-muted">No members.</p>}
              </div>
            </div>
            <div>
              <h4 className="mb-2 text-xs font-semibold uppercase tracking-wide text-muted">Top surfaces</h4>
              {detail.data.modules.surfaces.length === 0 ? (
                <p className="text-xs text-muted">No module activity recorded in this range.</p>
              ) : (
                <div className="space-y-1.5">
                  {detail.data.modules.surfaces.slice(0, 8).map((row) => (
                    <div key={row.key} className="flex items-center justify-between gap-2 text-xs">
                      <span className="truncate text-fg">{row.name}</span>
                      <span className="tabular-nums text-muted">{row.events.toLocaleString()}</span>
                    </div>
                  ))}
                </div>
              )}
              <div className="mt-3 rounded-lg bg-surface-2/60 p-2 text-[11px] text-muted">
                <UsersRound className="mr-1 inline h-3 w-3" />
                {detail.data.activity.sessions ?? 0} sessions · {detail.data.activity.avgSessionMinutes ?? 0} min average
              </div>
            </div>
          </div>
          {detail.data.exemptions.length > 0 && (
            <div>
              <h4 className="mb-2 text-xs font-semibold uppercase tracking-wide text-muted">Exemptions covering this workspace</h4>
              <div className="space-y-1.5">
                {detail.data.exemptions.map((exemption) => (
                  <div key={exemption.id} className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-border/50 px-2.5 py-1.5 text-xs">
                    <div>
                      <span className="font-medium text-fg">{exemption.scope}</span>
                      <span className="text-muted"> · {exemption.target ?? "—"}</span>
                    </div>
                    <div className="flex items-center gap-2">
                      <span className="text-muted">{exemption.usageCount}{exemption.usageLimit ? `/${exemption.usageLimit}` : ""} uses</span>
                      <StatusBadge status={exemption.status} />
                    </div>
                  </div>
                ))}
              </div>
            </div>
          )}
        </div>
      )}
    </Panel>
  );
}

function DetailStat({ label, value }: { label: string; value: string }) {
  return (
    <div className="rounded-xl border border-border/60 p-3">
      <p className="text-[11px] text-muted">{label}</p>
      <p className="mt-1 text-lg font-semibold capitalize text-fg">{value}</p>
    </div>
  );
}
