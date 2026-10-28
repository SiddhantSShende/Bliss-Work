/**
 * Response shapes used by the admin panel.
 *
 * The backend is explicit about availability, so every metric carries
 * `available`/`reason` rather than defaulting to zero. These types keep that
 * contract visible at the point of rendering.
 */

export interface DateRangeInfo {
  from: string;
  to: string;
  days: number;
  timezone: string;
}

export interface Metric {
  value: number | null;
  previous: number | null;
  changePct: number | null;
  available: boolean;
  reason: string | null;
  lifetime: boolean;
  unit: string | null;
  currency?: string | null;
  currencies?: CurrencyRevenue[];
}

export interface AvailabilitySource {
  available: boolean;
  database: string;
  reason: string | null;
}

export interface Availability {
  auth: AvailabilitySource;
  telemetry: AvailabilitySource;
  billing: AvailabilitySource;
}

export interface PlatformRow {
  key: string;
  platform: string;
  users: number | null;
  sessions: number | null;
  avgSessionMinutes?: number | null;
  available: boolean;
  reason: string | null;
}

export interface RankedRow {
  key: string;
  name: string;
  events: number;
  uniqueUsers: number;
  uniqueWorkspaces: number;
}

export interface ExemptionStats {
  active: number;
  scheduled: number;
  exhausted: number;
  expired: number;
  revoked: number;
  total: number;
  usageEvents: number;
  expiringSoon: number;
  byStatus: Record<string, number>;
  byScope: Record<string, number>;
  mostExemptedModules: Array<{ moduleKey: string; exemptions: number; usage: number }>;
  creditsSaved: null;
  creditsSavedReason: string;
  precedence: string;
}

export interface Exemption {
  id: string;
  scope: "user" | "workspace" | "module" | "feature";
  target: string | null;
  userId: string | null;
  workspaceId: string | null;
  moduleKey: string | null;
  featureKey: string | null;
  startsAt: string | null;
  expiresAt: string | null;
  usageLimit: number | null;
  usageCount: number;
  reason: string;
  status: "active" | "scheduled" | "exhausted" | "expired" | "revoked";
  createdBy: string;
  createdByEmail: string | null;
  approvedBy: string;
  approvedByEmail: string | null;
  approvedAt: string | null;
  revokedBy: string | null;
  revokedAt: string | null;
  revokeReason: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface AlertRow {
  id: string;
  type: string;
  severity: "info" | "warning" | "critical" | string;
  title: string;
  detail: string;
  status: "open" | "acknowledged" | "resolved" | string;
  occurrences: number;
  firstSeenAt: string;
  lastSeenAt: string;
  acknowledgedBy: string | null;
  acknowledgedAt: string | null;
  resolvedBy: string | null;
  resolvedAt: string | null;
  meta: Record<string, unknown>;
}

export interface AuditRow {
  id: string;
  actorId: string;
  actorEmail: string | null;
  action: string;
  targetType: string | null;
  targetId: string | null;
  outcome: string;
  meta: Record<string, unknown>;
  entryHash?: string | null;
  at: string;
}

export interface OverviewResponse {
  generatedAt: string;
  range: DateRangeInfo;
  filters: { platform: string | null; workspace: string | null; currency: string | null };
  metrics: Record<string, Metric>;
  newUsers: Metric;
  newWorkspaces: Metric;
  newActiveUsers: Metric;
  timeseries: {
    users: Array<{ date: string; newUsers: number }>;
    workspaces: Array<{ date: string; newWorkspaces: number }>;
    activity: Array<{ date: string; activeUsers: number; events: number; activeMinutes: number }>;
    purchasedCredits: Array<{ date: string; credits: number; amountCents: number; currency: string }>;
    consumedCredits: Array<{ date: string; credits: number }>;
  };
  platforms: PlatformRow[];
  topModules: RankedRow[];
  activityUnavailableReason: string | null;
  topModulesUnavailableReason: string | null;
  exemptions: ExemptionStats;
  alerts: { open: number };
  availability: Availability;
  notes: string[];
}

export interface UserRow {
  id: string;
  workspaceId: string;
  workspaceName: string;
  username: string;
  displayName: string;
  email: string | null;
  roles: string[];
  status: string;
  emailVerified: boolean;
  plan: string;
  createdAt: string;
  activity?: {
    lastSeenAt: string | null;
    sessions: number;
    platforms: string[];
    maxSessionMinutes: number;
  } | null;
}

export interface UsersResponse {
  items: UserRow[];
  total: number;
  page: number;
  pageSize: number;
  range: DateRangeInfo;
  searchScope: string;
}

export interface WorkspaceRow {
  id: string;
  name: string;
  slug: string;
  plan: string;
  members: number;
  activeMembers: number;
  ownerId: string | null;
  createdAt: string;
  activity?: {
    activeUsers: number;
    sessions: number;
    avgSessionMinutes: number;
  } | null;
  platforms: Record<string, number>;
  credits: { available: boolean; balance: number | null; reason?: string };
}

export interface WorkspacesResponse {
  items: WorkspaceRow[];
  total: number;
  page: number;
  pageSize: number;
  range: DateRangeInfo;
  availability: Availability;
}

export interface WorkspaceDetail {
  workspace: {
    id: string;
    name: string;
    slug: string;
    plan: string;
    createdAt: string;
    ownerId: string | null;
  };
  members: { items: UserRow[]; total: number };
  activity: { activeUsers?: number; sessions?: number; avgSessionMinutes?: number };
  modules: { actions: RankedRow[]; surfaces: RankedRow[] };
  credits: { available: boolean; reason?: string; purchasedCredits?: number; consumedCredits?: number };
  exemptions: Exemption[];
  range: DateRangeInfo;
}

export interface PlatformsResponse {
  available: boolean;
  reason: string | null;
  range: DateRangeInfo;
  platforms: PlatformRow[];
  browsers: Array<{ browser: string; sessions: number; users: number }>;
  operatingSystems: Record<string, Array<{ os: string; sessions: number }>>;
  series: Array<{ date: string; activeUsers: number; events: number; activeMinutes: number }>;
  seriesAvailable?: boolean;
  seriesReason?: string | null;
  browsersAvailable?: boolean;
  browsersReason?: string | null;
  operatingSystemsAvailable?: boolean;
  operatingSystemsReason?: string | null;
  creditsByPlatform?: { available: boolean; reason: string };
  downloadsByPlatform?: { available: boolean; reason: string };
}

export interface CreditSummary {
  purchasedCredits: number;
  prevPurchasedCredits: number;
  consumedCredits: number;
  prevConsumedCredits: number;
  grantedFreeCredits: number;
  outstandingCredits: number;
  purchaseChangePct: number | null;
  consumptionChangePct: number | null;
  dailyPurchased: Array<{ date: string; credits: number }>;
  dailyConsumed: Array<{ date: string; credits: number }>;
  byWorkspace: Array<{
    workspaceId: string;
    granted: number;
    consumed: number;
    balanceAfter: number;
  }>;
  byReference: Array<{ referenceType: string; referenceId: string; consumed: number }>;
}

export interface CreditsResponse {
  available: boolean;
  reason: string | null;
  range: DateRangeInfo;
  summary: CreditSummary | Record<string, number | null>;
  exemptions: ExemptionStats;
  byWorkspace?: CreditSummary["byWorkspace"];
  byReference?: CreditSummary["byReference"];
  notes: string[];
}

export interface LedgerRow {
  id: string;
  workspaceId: string;
  delta: number;
  balanceAfter: number;
  reason: string;
  referenceType: string | null;
  referenceId: string | null;
  idempotencyKey: string | null;
  createdAt: string;
  userId: null;
  currency: null;
  amountCents: null;
}

export interface LedgerResponse {
  available: boolean;
  reason: string | null;
  items: LedgerRow[];
  total: number;
  page: number;
  pageSize: number;
  range: DateRangeInfo;
}

export interface ExemptionsResponse {
  items: Exemption[];
  total: number;
  page: number;
  pageSize: number;
  stats: ExemptionStats;
}

export interface ModulesResponse {
  available: boolean;
  reason: string | null;
  range: DateRangeInfo;
  rankBy: string;
  rankingLabel?: string;
  actions: RankedRow[];
  surfaces: RankedRow[];
  unavailableMetrics: Array<{ metric: string; reason: string }>;
}

export interface GeoResponse {
  available: boolean;
  reason: string;
  approx: boolean;
  geoip: {
    status: string;
    lastSyncAt: string | null;
    lastSyncError: string | null;
    setupHint: string | null;
  };
  countries: unknown[];
  cities: unknown[];
  regions: unknown[];
  prefixes: Array<{ prefix: string; sessions: number; users: number }>;
  fullIpAccess: { available: boolean; reason: string };
  range: DateRangeInfo;
}

export interface UnavailableMetricResponse {
  available: boolean;
  reason: string;
  instrumentationNeeded?: string[];
  metrics?: Record<string, Metric>;
  platforms?: Array<{
    platform: string;
    downloads: number | null;
    installations: number | null;
    available: boolean;
  }>;
  referrers?: unknown[];
  landingPages?: unknown[];
  trafficSources?: unknown[];
  countries?: unknown[];
}

export interface TrialsResponse {
  available: boolean;
  reason: string | null;
  range: DateRangeInfo;
  metrics: Record<string, Metric>;
  trials: Array<{
    workspaceId: string;
    userId: string;
    startedAt: string | null;
    endsAt: string | null;
    status: string;
    monthlyCredits: number;
    nextRenewalAt: string | null;
  }>;
  conversionAvailable?: boolean;
  conversionReason?: string;
}

export interface CurrencyRevenue {
  currency: string;
  purchases: number;
  amountCents: number;
  averageAmountCents: number;
  credits: number;
}

export interface CurrencyResponse {
  available: boolean;
  reason: string | null;
  range: DateRangeInfo;
  byCurrency: CurrencyRevenue[];
  canTotal?: boolean;
  totalAmountCents?: number | null;
  totalCurrency?: string | null;
  previousByCurrency?: Record<string, number>;
  reasonIfNotTotalled?: string | null;
  statusCounts: Record<string, number>;
  providers: Array<{ provider: string; purchases: number; amountCents: number }>;
  fxRecords: Array<{
    currency: string;
    rate: number | null;
    source: string | null;
    quotedAt: string | null;
    baseInrCents: number | null;
    totalPayableInrCents: number | null;
    count: number;
  }>;
}

export interface SocialAccount {
  provider: string;
  status: string;
  accountLabel: string | null;
  lastSyncAt: string | null;
  lastSyncError: string | null;
  setupHint: string | null;
  metrics: null;
}

export interface SocialResponse {
  available: boolean;
  reason: string;
  methodology: null;
  sampleSize: null;
  confidence: null;
  accounts: SocialAccount[];
  sentiment: {
    available: boolean;
    reason: string;
    positive: null;
    neutral: null;
    negative: null;
  };
}

export interface AlertsResponse {
  items: AlertRow[];
  settings: Record<string, number>;
  count: number;
}

export interface AuditResponse {
  items: AuditRow[];
  total: number;
  page: number;
  pageSize: number;
  range: DateRangeInfo;
}

export interface AuditVerifyResponse {
  valid: boolean;
  checked: number;
  truncated: boolean;
  brokenAt: string | null;
  reason: string | null;
}

export interface IntegrationRow {
  provider: string;
  category: string;
  status: string;
  accountLabel: string | null;
  lastSyncAt: string | null;
  lastSyncError: string | null;
  setupHint: string | null;
  updatedAt: string;
}

export interface IntegrationsResponse {
  items: IntegrationRow[];
  note: string;
}

export interface AdminSettingsResponse {
  settings: Record<string, unknown>;
  alertSettings: Record<string, number>;
  updated: Array<{ key: string; updatedBy: string | null; updatedAt: string }>;
}
