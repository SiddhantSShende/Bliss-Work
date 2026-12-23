import { useMemo, useState } from "react";
import { NavLink, useLocation, useNavigate } from "react-router-dom";
import {
  Activity,
  BarChart3,
  Bell,
  BrainCircuit,
  CreditCard,
  Download,
  FileText,
  Globe2,
  LayoutDashboard,
  LogOut,
  Menu,
  Monitor,
  Plug,
  Radio,
  Settings,
  ShieldCheck,
  Signal,
  Users,
  Wallet,
  X,
} from "lucide-react";
import { Badge, Button } from "@taskboard/ui";
import type { LucideIcon } from "lucide-react";
import type { AdminApi } from "./api";
import type { AlertsResponse, WorkspacesResponse } from "./types";
import { rangeFromPreset, useAdminData } from "./ui";
import type { AdminFilters } from "./OverviewSection";
import { OverviewSection } from "./OverviewSection";
import { UsersSection, WorkspacesSection } from "./PeopleSections";
import { GeoSection, ModulesSection, PlatformsSection } from "./ProductSections";
import { CreditsSection, CurrencySection, TrialsSection } from "./RevenueSections";
import { ExemptionsSection } from "./ExemptionsSection";
import { DownloadsSection, SocialSection, VisitorsSection } from "./GrowthSections";
import { AlertsSection, AuditSection, IntegrationsSection, SettingsSection } from "./OpsSections";
import { MonitoringSection } from "./MonitoringSection";
import { FeatureControlSection } from "./FeatureControlSection";

export interface AdminPanelProps {
  api: AdminApi;
  email: string;
  onLogout: () => void;
}

type SectionKey =
  | "overview"
  | "users"
  | "workspaces"
  | "platforms"
  | "modules"
  | "geo"
  | "visitors"
  | "downloads"
  | "trials"
  | "currency"
  | "social"
  | "credits"
  | "exemptions"
  | "alerts"
  | "monitoring"
  | "audit"
  | "integrations"
  | "desktop"
  | "settings";

const SECTIONS: Array<{
  key: SectionKey;
  label: string;
  group: string;
  icon: LucideIcon;
  description: string;
}> = [
  { key: "overview", label: "Overview", group: "Overview", icon: LayoutDashboard, description: "Platform-wide health and headline metrics." },
  { key: "users", label: "Users", group: "Customers", icon: Users, description: "Accounts, roles and recent activity." },
  { key: "workspaces", label: "Workspaces", group: "Customers", icon: Globe2, description: "Tenants, membership and telemetry." },
  { key: "trials", label: "Free trials", group: "Customers", icon: BrainCircuit, description: "Trial lifecycle and conversion gaps." },
  { key: "platforms", label: "Platform analytics", group: "Product", icon: Monitor, description: "Website, desktop and mobile activity." },
  { key: "modules", label: "Modules & features", group: "Product", icon: BarChart3, description: "Surfaces and actions actually used." },
  { key: "desktop", label: "App controls", group: "Product", icon: Monitor, description: "Feature flags, kill switches and version policy for the Desktop, Android and iOS apps." },
  { key: "geo", label: "Geographic", group: "Product", icon: Globe2, description: "Coarse network prefixes; no exact location." },
  { key: "visitors", label: "Visitors & acquisition", group: "Growth", icon: Activity, description: "Public-site traffic and funnel." },
  { key: "downloads", label: "Downloads", group: "Growth", icon: Download, description: "Installer attempts and installations." },
  { key: "social", label: "Market sentiment", group: "Growth", icon: Signal, description: "Official social metrics and mentions." },
  { key: "credits", label: "Credits & revenue", group: "Revenue", icon: Wallet, description: "Credit ledger, purchases and balances." },
  { key: "currency", label: "Currency & payments", group: "Revenue", icon: CreditCard, description: "Per-currency revenue and recorded FX." },
  { key: "exemptions", label: "Exemptions", group: "Operations", icon: ShieldCheck, description: "Backend-enforced credit waivers." },
  { key: "alerts", label: "Alerts", group: "Operations", icon: Bell, description: "Measured anomaly conditions and thresholds." },
  { key: "monitoring", label: "Monitoring", group: "Operations", icon: Radio, description: "Live service health, performance and infra alerts." },
  { key: "audit", label: "Audit logs", group: "Operations", icon: FileText, description: "Hash-chained operator history." },
  { key: "integrations", label: "Integrations", group: "Operations", icon: Plug, description: "Provider connection state." },
  { key: "settings", label: "Settings", group: "Administration", icon: Settings, description: "Admin preferences and permissions." },
];

const GROUPS = ["Overview", "Customers", "Product", "Growth", "Revenue", "Operations", "Administration"];

function sectionFromPath(pathname: string): SectionKey {
  const rest = pathname.replace(/^\/admin\/dashboard\/?/, "");
  const key = rest.split("/")[0] ?? "";
  return SECTIONS.some((section) => section.key === key) ? (key as SectionKey) : "overview";
}

export function AdminPanel({ api, email, onLogout }: AdminPanelProps) {
  const location = useLocation();
  const navigate = useNavigate();
  const sectionKey = sectionFromPath(location.pathname);
  const section = SECTIONS.find((item) => item.key === sectionKey) ?? SECTIONS[0];
  const [mobileOpen, setMobileOpen] = useState(false);
  const [preset, setPreset] = useState("30d");
  const [customFrom, setCustomFrom] = useState(() => rangeFromPreset("30d", "", "").from);
  const [customTo, setCustomTo] = useState(() => rangeFromPreset("30d", "", "").to);
  const [platform, setPlatform] = useState("");
  const [workspace, setWorkspace] = useState("");
  const [currency, setCurrency] = useState("");

  const range = rangeFromPreset(preset, customFrom, customTo);
  const filters: AdminFilters = { ...range, platform, workspace, currency };
  const workspaceOptions = useAdminData<WorkspacesResponse>(api, "/workspaces", { page: 1, pageSize: 200 });
  const openAlerts = useAdminData<AlertsResponse>(api, "/alerts", { status: "open", limit: 1 });

  const crumb = useMemo(() => {
    const group = section?.group;
    return group && group !== section?.label ? `${group} / ${section?.label}` : section?.label;
  }, [section]);

  const go = (key: SectionKey) => {
    setMobileOpen(false);
    navigate(key === "overview" ? "/admin/dashboard" : `/admin/dashboard/${key}`);
  };

  const content = (() => {
    switch (sectionKey) {
      case "users": return <UsersSection api={api} filters={filters} />;
      case "workspaces": return <WorkspacesSection api={api} filters={filters} />;
      case "platforms": return <PlatformsSection api={api} filters={filters} />;
      case "modules": return <ModulesSection api={api} filters={filters} />;
      case "geo": return <GeoSection api={api} filters={filters} />;
      case "desktop": return <FeatureControlSection api={api} />;
      case "visitors": return <VisitorsSection api={api} />;
      case "downloads": return <DownloadsSection api={api} />;
      case "trials": return <TrialsSection api={api} filters={filters} />;
      case "currency": return <CurrencySection api={api} filters={filters} />;
      case "social": return <SocialSection api={api} />;
      case "credits": return <CreditsSection api={api} filters={filters} />;
      case "exemptions": return <ExemptionsSection api={api} filters={filters} />;
      case "alerts": return <AlertsSection api={api} filters={filters} />;
      case "monitoring": return <MonitoringSection api={api} />;
      case "audit": return <AuditSection api={api} filters={filters} />;
      case "integrations": return <IntegrationsSection api={api} />;
      case "settings": return <SettingsSection api={api} email={email} />;
      default: return <OverviewSection api={api} filters={filters} />;
    }
  })();

  return (
    <div className="h-screen overflow-hidden bg-bg text-fg">
      {mobileOpen && (
        <button
          type="button"
          aria-label="Close navigation"
          className="fixed inset-0 z-[390] bg-black/40 lg:hidden"
          onClick={() => setMobileOpen(false)}
        />
      )}

      <aside
        className={`fixed inset-y-0 left-0 z-[400] flex w-64 flex-col border-r border-border bg-surface transition-transform lg:translate-x-0 ${
          mobileOpen ? "translate-x-0" : "-translate-x-full"
        }`}
      >
        <div className="flex h-16 items-center justify-between gap-2 border-b border-border px-4">
          <button type="button" onClick={() => go("overview")} className="flex items-center gap-2 text-left">
            <span className="flex h-9 w-9 items-center justify-center rounded-xl bg-gradient-to-br from-brand-from via-brand-mid to-brand-to text-sm font-bold text-accent-fg">
              B
            </span>
            <span>
              <span className="block text-sm font-semibold leading-tight text-fg">BlissWork</span>
              <span className="block text-[10px] uppercase tracking-[0.18em] text-muted">Admin Panel</span>
            </span>
          </button>
          <button type="button" className="rounded-lg p-1.5 text-muted hover:bg-surface-2 lg:hidden" onClick={() => setMobileOpen(false)} aria-label="Close sidebar">
            <X className="h-4 w-4" />
          </button>
        </div>

        <nav className="min-h-0 flex-1 overflow-y-auto p-3" aria-label="Admin sections">
          {GROUPS.map((group) => {
            const items = SECTIONS.filter((item) => item.group === group);
            if (items.length === 0) return null;
            return (
              <div key={group} className="mb-4">
                <p className="mb-1 px-2 text-[10px] font-semibold uppercase tracking-[0.2em] text-muted/80">{group}</p>
                <div className="space-y-0.5">
                  {items.map((item) => {
                    const Icon = item.icon;
                    return (
                      <NavLink
                        key={item.key}
                        to={item.key === "overview" ? "/admin/dashboard" : `/admin/dashboard/${item.key}`}
                        onClick={() => setMobileOpen(false)}
                        end={item.key === "overview"}
                        className={({ isActive }) =>
                          `flex items-center gap-2.5 rounded-lg px-2.5 py-2 text-[13px] transition-colors ${
                            isActive
                              ? "bg-accent-soft font-semibold text-accent-ink"
                              : "text-muted hover:bg-surface-2 hover:text-fg"
                          }`
                        }
                      >
                        <Icon className="h-4 w-4 shrink-0" />
                        <span className="min-w-0 flex-1 truncate">{item.label}</span>
                        {item.key === "alerts" && (openAlerts.data?.count ?? 0) > 0 && (
                          <Badge tone="danger">{openAlerts.data?.count}</Badge>
                        )}
                      </NavLink>
                    );
                  })}
                </div>
              </div>
            );
          })}
        </nav>

        <div className="border-t border-border p-3">
          <div className="rounded-xl border border-border/70 bg-surface-2/50 p-2.5">
            <p className="truncate text-[11px] font-medium text-fg">Signed in as {email}</p>
            <p className="text-[10px] text-muted">Super Admin · platform-wide</p>
            <div className="mt-2 flex gap-1">
              <Button size="sm" variant="ghost" className="justify-start text-xs text-danger" onClick={onLogout}>
                <LogOut className="h-3.5 w-3.5" /> Log out
              </Button>
            </div>
          </div>
        </div>
      </aside>

      <div className="h-screen overflow-y-auto lg:pl-64">
        <header className="sticky top-0 z-[300] border-b border-border bg-surface/90 backdrop-blur">
          <div className="flex h-16 items-center gap-3 px-4 sm:px-6">
            <button
              type="button"
              className="rounded-lg p-2 text-muted hover:bg-surface-2 lg:hidden"
              onClick={() => setMobileOpen(true)}
              aria-label="Open navigation"
            >
              <Menu className="h-5 w-5" />
            </button>
            <div className="min-w-0 flex-1">
              <p className="truncate text-[11px] text-muted">Admin / {crumb}</p>
              <h1 className="truncate text-sm font-semibold text-fg sm:text-base">{section?.label}</h1>
            </div>
            <div className="hidden items-center gap-2 sm:flex">
              <button
                type="button"
                onClick={() => go("alerts")}
                className="relative rounded-lg p-2 text-muted hover:bg-surface-2 hover:text-fg"
                aria-label="Open alerts"
              >
                <Bell className="h-4 w-4" />
                {(openAlerts.data?.count ?? 0) > 0 && (
                  <span className="absolute right-1 top-1 h-2 w-2 rounded-full bg-danger" />
                )}
              </button>
            </div>
          </div>

          <div className="flex flex-wrap items-end gap-2 border-t border-border/60 px-4 py-2.5 sm:px-6">
            <div>
              <label className="block text-[10px] font-medium text-muted" htmlFor="admin-range">Date range</label>
              <select
                id="admin-range"
                className="h-8 rounded-lg border border-border-strong bg-surface px-2 text-xs text-fg"
                value={preset}
                onChange={(event) => setPreset(event.target.value)}
              >
                <option value="today">Today</option>
                <option value="7d">Last 7 days</option>
                <option value="30d">Last 30 days</option>
                <option value="90d">Last 90 days</option>
                <option value="custom">Custom</option>
              </select>
            </div>
            {preset === "custom" && (
              <>
                <div>
                  <label className="block text-[10px] font-medium text-muted" htmlFor="admin-from">From</label>
                  <input id="admin-from" type="date" className="h-8 rounded-lg border border-border-strong bg-surface px-2 text-xs text-fg" value={customFrom} onChange={(event) => setCustomFrom(event.target.value)} />
                </div>
                <div>
                  <label className="block text-[10px] font-medium text-muted" htmlFor="admin-to">To</label>
                  <input id="admin-to" type="date" className="h-8 rounded-lg border border-border-strong bg-surface px-2 text-xs text-fg" value={customTo} onChange={(event) => setCustomTo(event.target.value)} />
                </div>
              </>
            )}
            <div>
              <label className="block text-[10px] font-medium text-muted" htmlFor="admin-platform">Platform</label>
              <select id="admin-platform" className="h-8 rounded-lg border border-border-strong bg-surface px-2 text-xs text-fg" value={platform} onChange={(event) => setPlatform(event.target.value)}>
                <option value="">All platforms</option>
                <option value="website">Website</option>
                <option value="desktop">Desktop</option>
                <option value="android">Android</option>
              </select>
            </div>
            <div>
              <label className="block text-[10px] font-medium text-muted" htmlFor="admin-workspace">Workspace</label>
              <select id="admin-workspace" className="h-8 max-w-48 rounded-lg border border-border-strong bg-surface px-2 text-xs text-fg" value={workspace} onChange={(event) => setWorkspace(event.target.value)}>
                <option value="">All workspaces</option>
                {(workspaceOptions.data?.items ?? []).map((item) => (
                  <option key={item.id} value={item.id}>{item.name}</option>
                ))}
              </select>
            </div>
            <div>
              <label className="block text-[10px] font-medium text-muted" htmlFor="admin-currency">Currency</label>
              <select id="admin-currency" className="h-8 rounded-lg border border-border-strong bg-surface px-2 text-xs text-fg" value={currency} onChange={(event) => setCurrency(event.target.value)}>
                <option value="">All currencies</option>
                <option value="INR">INR</option>
                <option value="USD">USD</option>
                <option value="EUR">EUR</option>
              </select>
            </div>
            <div className="ml-auto flex items-center gap-2 text-[10px] text-muted">
              <span title="All date boundaries are UTC">{range.from} → {range.to} · UTC</span>
            </div>
          </div>
        </header>

        <main className="mx-auto max-w-[1600px] p-4 sm:p-6">{content}</main>
      </div>
    </div>
  );
}
