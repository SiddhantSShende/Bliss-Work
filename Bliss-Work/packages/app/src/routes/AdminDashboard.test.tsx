import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter, Route, Routes } from "react-router-dom";

vi.mock("../lib/runtime", () => ({
  useRuntime: () => ({ config: { authBase: "http://auth.test" } }),
}));

import { AdminDashboard } from "./AdminDashboard";

const TOKEN_KEY = "blisswork.super_admin_token";

function jsonResponse(status: number, body: unknown) {
  return {
    ok: status >= 200 && status < 300,
    status,
    headers: { get: (name: string) => (name.toLowerCase() === "content-type" ? "application/json" : null) },
    json: async () => body,
    text: async () => JSON.stringify(body),
  } as unknown as Response;
}

const metric = (value: number | null, available = true, reason: string | null = null) => ({
  value,
  previous: null,
  changePct: null,
  available,
  reason,
  lifetime: false,
  unit: null,
});

const range = { from: "2026-09-23", to: "2026-10-22", days: 30, timezone: "UTC" };

const exemptionStats = {
  active: 0,
  scheduled: 0,
  expired: 0,
  revoked: 0,
  total: 0,
  usageEvents: 0,
  expiringSoon: 0,
  byStatus: {},
  byScope: {},
  mostExemptedModules: [],
  creditsSaved: null,
  creditsSavedReason: "No usage price recorded.",
  precedence: "feature > module > user > workspace",
};

function overviewFixture() {
  return {
    generatedAt: "2026-10-22T07:00:00Z",
    range,
    filters: { platform: null, workspace: null, currency: null },
    metrics: {
      totalUsers: metric(0),
      dau: metric(0),
      mau: metric(0),
      totalWorkspaces: metric(0),
      creditsPurchased: metric(null, false, "billingdb is not configured"),
      creditsConsumed: metric(null, false, "billingdb is not configured"),
      creditsOutstanding: metric(null, false, "billingdb is not configured"),
      totalRevenue: metric(null, false, "billingdb is not configured"),
      activeTrials: metric(null, false, "billingdb is not configured"),
      activeExemptions: metric(0),
      websiteVisitors: metric(null, false, "not instrumented"),
      appDownloads: metric(null, false, "not instrumented"),
    },
    newUsers: metric(0),
    newWorkspaces: metric(0),
    newActiveUsers: metric(0),
    timeseries: { users: [], workspaces: [], activity: [], purchasedCredits: [], consumedCredits: [] },
    platforms: [
      { key: "web", platform: "Website", users: 0, sessions: 0, available: true, reason: null },
      { key: "desktop", platform: "Desktop application", users: 0, sessions: 0, available: true, reason: null },
      { key: "android", platform: "Android application", users: null, sessions: null, available: false, reason: "not instrumented" },
    ],
    topModules: [],
    exemptions: exemptionStats,
    alerts: { open: 0 },
    availability: {
      auth: { available: true, database: "authdb", reason: null },
      telemetry: { available: true, database: "telemetrydb", reason: null },
      billing: { available: false, database: "billingdb", reason: "billingdb is not configured" },
    },
    notes: ["Platform is derived from telemetry source."],
  };
}

function installFetch(options: { failMeOnce?: boolean } = {}) {
  let failed = false;
  const mock = vi.fn((input: RequestInfo | URL) => {
    const url = String(input);
    if (url.includes("/auth/super-admin/me")) {
      if (options.failMeOnce && !failed) {
        failed = true;
        return Promise.reject(new TypeError("network down"));
      }
      return Promise.resolve(jsonResponse(200, { email: "superadmin@example.com" }));
    }
    if (url.includes("/admin/v1/overview")) return Promise.resolve(jsonResponse(200, overviewFixture()));
    if (url.includes("/admin/v1/alerts")) {
      return Promise.resolve(jsonResponse(200, { items: [], settings: {}, count: 0 }));
    }
    if (url.includes("/admin/v1/workspaces")) {
      return Promise.resolve(jsonResponse(200, { items: [], total: 0, page: 1, pageSize: 25, range }));
    }
    if (url.includes("/admin/v1/users")) {
      return Promise.resolve(jsonResponse(200, { items: [], total: 0, page: 1, pageSize: 25, range, searchScope: "username, email" }));
    }
    if (url.includes("/admin/v1/exemptions")) {
      return Promise.resolve(jsonResponse(200, { items: [], total: 0, page: 1, pageSize: 25, stats: exemptionStats }));
    }
    if (url.includes("/admin/v1/export/")) {
      return Promise.resolve({
        ok: true,
        status: 200,
        headers: { get: (name: string) => (name.toLowerCase() === "content-disposition" ? 'attachment; filename="users.csv"' : null) },
        blob: async () => new Blob(["id\n"]),
        json: async () => null,
      } as unknown as Response);
    }
    return Promise.resolve(jsonResponse(200, {}));
  });
  vi.stubGlobal("fetch", mock);
  return mock;
}

function renderDashboard(state?: { justLoggedIn?: boolean; email?: string }) {
  return render(
    <MemoryRouter initialEntries={[{ pathname: "/admin/dashboard", state }]}>
      <Routes>
        <Route path="/admin/dashboard/*" element={<AdminDashboard />} />
        <Route path="/admin/login" element={<div>admin login</div>} />
      </Routes>
    </MemoryRouter>,
  );
}

beforeEach(() => {
  sessionStorage.clear();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("AdminDashboard", () => {
  it("shows the loading state and then the panel once the session check succeeds", async () => {
    sessionStorage.setItem(TOKEN_KEY, "valid.token");
    let resolveFetch!: (value: Response) => void;
    vi.stubGlobal(
      "fetch",
      vi.fn(
        () =>
          new Promise<Response>((resolve) => {
            resolveFetch = resolve;
          }),
      ),
    );

    renderDashboard();
    expect(screen.getByRole("status", { name: "Checking admin session" })).toBeInTheDocument();

    resolveFetch(jsonResponse(200, { email: "superadmin@example.com" }));

    expect(await screen.findByText("Admin Panel")).toBeInTheDocument();
    expect(screen.getByText("Signed in as superadmin@example.com")).toBeInTheDocument();
  });

  it("renders immediately after a fresh login without waiting for /me", () => {
    sessionStorage.setItem(TOKEN_KEY, "fresh.token");
    // A backend that never answers the redundant re-check must not block the
    // just-issued session.
    vi.stubGlobal("fetch", vi.fn(() => new Promise<Response>(() => {})));

    renderDashboard({ justLoggedIn: true, email: "superadmin@example.com" });

    expect(screen.getByText("Admin Panel")).toBeInTheDocument();
    expect(screen.getByText("Signed in as superadmin@example.com")).toBeInTheDocument();
    expect(screen.queryByRole("status", { name: "Checking admin session" })).not.toBeInTheDocument();
  });

  it("redirects to the login page when there is no token", async () => {
    const fetchMock = vi.fn();
    vi.stubGlobal("fetch", fetchMock);

    renderDashboard();

    expect(await screen.findByText("admin login")).toBeInTheDocument();
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it("clears the token and redirects on a definitive 401", async () => {
    sessionStorage.setItem(TOKEN_KEY, "expired.token");
    vi.stubGlobal(
      "fetch",
      vi.fn().mockResolvedValue(jsonResponse(401, { error: { message: "expired" } })),
    );

    renderDashboard();

    expect(await screen.findByText("admin login")).toBeInTheDocument();
    expect(sessionStorage.getItem(TOKEN_KEY)).toBeNull();
  });

  it("shows a retryable error instead of loading forever when /me fails", async () => {
    sessionStorage.setItem(TOKEN_KEY, "valid.token");
    installFetch({ failMeOnce: true });
    const user = userEvent.setup();

    renderDashboard();

    expect(
      await screen.findByRole("heading", { name: /Couldn't load the Admin Panel/i }),
    ).toBeInTheDocument();
    expect(screen.getByText(/Unable to reach the admin service/i)).toBeInTheDocument();
    // A transport failure is not a logout.
    expect(sessionStorage.getItem(TOKEN_KEY)).toBe("valid.token");

    await user.click(screen.getByRole("button", { name: "Try again" }));

    expect(await screen.findByText("Admin Panel")).toBeInTheDocument();
    expect(screen.getByText("Signed in as superadmin@example.com")).toBeInTheDocument();
  });

  it("treats a 200 with no email as an error, not a valid session", async () => {
    sessionStorage.setItem(TOKEN_KEY, "valid.token");
    vi.stubGlobal("fetch", vi.fn().mockResolvedValue(jsonResponse(200, {})));

    renderDashboard();

    expect(
      await screen.findByRole("heading", { name: /Couldn't load the Admin Panel/i }),
    ).toBeInTheDocument();
    expect(screen.getByText(/incomplete response/i)).toBeInTheDocument();
    expect(sessionStorage.getItem(TOKEN_KEY)).toBe("valid.token");
  });

  it("navigates to a section and renders its empty state", async () => {
    sessionStorage.setItem(TOKEN_KEY, "valid.token");
    installFetch();
    const user = userEvent.setup();

    renderDashboard();
    expect(await screen.findByText("Platform overview")).toBeInTheDocument();

    await user.click(screen.getByRole("link", { name: "Users" }));

    expect(await screen.findByRole("heading", { name: "Users", level: 2 })).toBeInTheDocument();
    expect(await screen.findByText(/No users yet/i)).toBeInTheDocument();
  });

  it("opens the exemption form and requires explicit confirmation for a permanent grant", async () => {
    sessionStorage.setItem(TOKEN_KEY, "valid.token");
    installFetch();
    const user = userEvent.setup();

    renderDashboard();
    expect(await screen.findByText("Platform overview")).toBeInTheDocument();

    await user.click(screen.getByRole("link", { name: "Exemptions" }));
    expect(await screen.findByRole("heading", { name: "Exemptions", level: 2 })).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: /New exemption/i }));
    expect(screen.getByText("New exemption")).toBeInTheDocument();

    await user.type(screen.getByLabelText("Module key"), "tasks");
    await user.type(screen.getByLabelText("Reason"), "Support exception for launch week");
    await user.click(screen.getByRole("button", { name: /Create exemption/i }));
    expect(await screen.findByText(/must be explicitly confirmed/i)).toBeInTheDocument();
  });

  it("downloads a CSV through the authenticated export endpoint", async () => {
    sessionStorage.setItem(TOKEN_KEY, "valid.token");
    const fetchMock = installFetch();
    const user = userEvent.setup();
    Object.defineProperty(URL, "createObjectURL", { configurable: true, value: vi.fn(() => "blob:test") });
    Object.defineProperty(URL, "revokeObjectURL", { configurable: true, value: vi.fn() });
    vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});

    renderDashboard();
    expect(await screen.findByText("Platform overview")).toBeInTheDocument();

    await user.click(screen.getByRole("link", { name: "Users" }));
    await screen.findByRole("heading", { name: "Users", level: 2 });
    await user.click(screen.getByRole("button", { name: /Export CSV/i }));

    await waitFor(() => {
      expect(fetchMock.mock.calls.some(([url]) => String(url).includes("/admin/v1/export/users.csv"))).toBe(true);
    });
    expect(URL.createObjectURL).toHaveBeenCalled();
  });
});
