/*
 * DEFERRED FEATURE — BLISSWORK EXTERNAL MAIL V2
 *
 * Regression tests for the temporary deactivation of External Mail: with the `feature.mail.external` capability at
 * its default (OFF) nothing external renders, no external-mail request is made, and the routes show the calm
 * "unavailable" screen. The V2 behaviour itself stays covered by extmail.*.test.tsx, which switch the capability on.
 */
import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";

const h = vi.hoisted(() => ({
  api: { extMailAccounts: vi.fn(), unifiedMail: vi.fn(), startExtOAuth: vi.fn(), connectExtImap: vi.fn() },
}));
vi.mock("./runtime", () => ({ useRuntime: () => ({ api: h.api, config: {} }) }));
vi.mock("../store/session", () => ({ useSession: (sel: (s: { status: string }) => unknown) => sel({ status: "authed" }) }));
vi.mock("./userLabel", () => ({ useUserLabels: () => ({ nameOf: (_id: unknown, fb?: string) => fb ?? "", emailOf: () => "" }) }));
vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));

import { useExtMail } from "./extMail";
import { listModeFor } from "./extMailPrefs";
import { FEATURES } from "./featureControl/catalogue";
import { FeatureRoute } from "./featureControl/FeatureRoute";
import { StaticFeatureControl } from "./featureControl/FeatureControlProvider";
import { ExtMailNav } from "../features/extmail/ExtMailNav";
import { ExtMailAccounts } from "../routes/ExtMailAccounts";

const accounts = { accounts: [], entitlements: { microsoft: true }, available: { microsoft: true, gmail: true, imap: true } };
const ON = { features: { "feature.mail.external": true as const } };

function Probe() {
  const e = useExtMail();
  return <div data-testid="probe">{e.enabled ? "enabled" : "disabled"}</div>;
}

function wrap(ui: React.ReactNode, overrides?: typeof ON, entry = "/app/mail/accounts") {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const body = (
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={[entry]}>{ui}</MemoryRouter>
    </QueryClientProvider>
  );
  return render(overrides ? <StaticFeatureControl overrides={overrides}>{body}</StaticFeatureControl> : body);
}

beforeEach(() => {
  vi.clearAllMocks();
  localStorage.clear();
  h.api.extMailAccounts.mockResolvedValue(accounts);
});

describe("External Mail is deferred to V2 (feature.mail.external defaults OFF)", () => {
  it("the capability is registered but OFF by default, so no un-configured client shows it", () => {
    expect(FEATURES["feature.mail.external"]).toMatchObject({ fallback: false, parent: "module.mail" });
  });

  it("useExtMail reports disabled and never calls the external-mail API", async () => {
    wrap(<Probe />);
    expect(screen.getByTestId("probe")).toHaveTextContent("disabled");
    // Give react-query a chance to (wrongly) fire.
    await new Promise((r) => setTimeout(r, 50));
    expect(h.api.extMailAccounts).not.toHaveBeenCalled();
    expect(screen.getByTestId("probe")).toHaveTextContent("disabled");
  });

  it("the mail folder column renders no External Mail navigation or account-management link", async () => {
    const { container } = wrap(<ExtMailNav />);
    await new Promise((r) => setTimeout(r, 50));
    expect(container).toBeEmptyDOMElement();
    expect(h.api.extMailAccounts).not.toHaveBeenCalled();
  });

  it("a direct visit to /app/mail/accounts shows the 'unavailable' screen: no Google/Microsoft connect actions, no API call", async () => {
    wrap(
      <Routes>
        <Route
          path="/app/mail/accounts"
          element={
            <FeatureRoute feature="feature.mail.external">
              <ExtMailAccounts />
            </FeatureRoute>
          }
        />
      </Routes>,
    );
    expect(await screen.findByTestId("feature-unavailable")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Connect (Gmail|Outlook)/ })).toBeNull();
    expect(h.api.startExtOAuth).not.toHaveBeenCalled();
    expect(h.api.extMailAccounts).not.toHaveBeenCalled();
  });

  it("the mail list stays on the internal feed (never the unified/external one) while deferred", () => {
    expect(listModeFor(false, "all")).toBe("internal");
    expect(listModeFor(false, "external")).toBe("internal");
  });

  it("reactivation path: with the capability explicitly ON and the server answering, the feature comes back", async () => {
    wrap(<Probe />, ON);
    await waitFor(() => expect(screen.getByTestId("probe")).toHaveTextContent("enabled"));
    expect(h.api.extMailAccounts).toHaveBeenCalledTimes(1);
  });

  it("capability ON but the server has external mail off (404): still hidden", async () => {
    h.api.extMailAccounts.mockRejectedValue(new Error("not found"));
    wrap(<Probe />, ON);
    await waitFor(() => expect(h.api.extMailAccounts).toHaveBeenCalled());
    expect(screen.getByTestId("probe")).toHaveTextContent("disabled");
  });
});
