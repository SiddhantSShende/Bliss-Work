import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { AdminApiError, type AdminApi } from "./api";
import { FeatureControlSection } from "./FeatureControlSection";

vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));

const catalogue = {
  schemaVersion: 1,
  platforms: ["desktop"],
  features: [
    { id: "module.mail", kind: "module", description: "Mail", default: true, failClosed: false, parent: null, platforms: ["desktop"], wiredIn: true },
    { id: "module.tasks", kind: "module", description: "Tasks", default: true, failClosed: false, parent: null, platforms: ["desktop"], wiredIn: true },
  ],
  dashboardWidgets: ["kpis", "statusFlow"],
  limits: { ttlSeconds: [300, 86400], maxStaleSeconds: [3600, 2592000], noticeSeverities: ["info", "warning"], enforcementModes: ["notify", "restrict"] },
};

function fakeApi(over: { post?: (path: string, body: any) => any; version?: number } = {}) {
  const version = over.version ?? 4;
  const post = vi.fn(async (path: string, body: any) => {
    if (over.post) return over.post(path, body);
    if (path.endsWith("/preview")) return { changes: [{ path: "features.module.mail", old: null, new: false }], highImpact: ["module disabled: module.mail (global)"], requiresConfirmation: true, effectiveChanged: ["module.mail"] };
    if (path.endsWith("/publish")) return { version: version + 1 };
    if (path.endsWith("/rollback")) return { version: version + 1 };
    throw new Error("unexpected " + path);
  });
  const get = vi.fn(async (path: string) => {
    if (path.endsWith("/catalogue")) return catalogue;
    if (path === "/workspaces") return { items: [{ id: "11111111-1111-1111-1111-111111111111", name: "Acme" }] };
    if (path.endsWith("/overrides")) return { organizations: [] };
    if (path.endsWith("/config")) return { scope: "global", orgId: null, version, document: { schemaVersion: 1 }, updatedAt: null };
    if (path.endsWith("/history"))
      return {
        revisions: [
          { id: "r4", version, changeType: "publish", changes: [], reason: "latest", rolledBackTo: null, actor: { id: "a", email: "root@example.com" }, auditId: null, createdAt: "2026-12-01T00:00:00Z", rollbackEligible: true },
          { id: "r3", version: 3, changeType: "publish", changes: [], reason: "older", rolledBackTo: null, actor: { id: "a", email: null }, auditId: null, createdAt: "2026-11-30T00:00:00Z", rollbackEligible: true },
          { id: "r2", version: 2, changeType: "publish", changes: [], reason: "ancient", rolledBackTo: null, actor: { id: "a", email: null }, auditId: null, createdAt: "2026-11-29T00:00:00Z", rollbackEligible: false },
        ],
      };
    throw new Error("unexpected " + path);
  });
  return { api: { get, post } as unknown as AdminApi, get, post };
}

afterEach(() => cleanup());

async function open(api: AdminApi) {
  render(<FeatureControlSection api={api} />);
  await screen.findByText(/Features — global/);
}

describe("FeatureControlSection", () => {
  it("states plainly that it is not an access-control system", async () => {
    const { api } = fakeApi();
    await open(api);
    expect(screen.getByRole("note")).toHaveTextContent(/not an access-control system/i);
  });

  it("cannot publish without a preview and a reason; a high-impact change also needs explicit confirmation", async () => {
    const { api, post } = fakeApi();
    await open(api);
    const publish = screen.getByRole("button", { name: "Publish" });
    expect(publish).toBeDisabled();
    await userEvent.selectOptions(screen.getByLabelText("Setting for module.mail"), "off");
    await userEvent.type(screen.getByLabelText("Reason"), "retire mail");
    expect(publish).toBeDisabled(); // no preview yet
    await userEvent.click(screen.getByRole("button", { name: /preview changes/i }));
    const box = await screen.findByTestId("fc-preview");
    expect(within(box).getByText(/module disabled: module.mail/)).toBeInTheDocument();
    expect(publish).toBeDisabled(); // needs confirmation
    await userEvent.click(screen.getByLabelText("I understand and confirm"));
    expect(publish).toBeEnabled();
    await userEvent.click(publish);
    await waitFor(() => expect(post).toHaveBeenCalledWith("/feature-control/publish", expect.objectContaining({
      scope: "global", baseVersion: 4, reason: "retire mail", confirmHighImpact: true,
      document: { schemaVersion: 1, features: { "module.mail": { enabled: false } } },
    })));
  });

  it("any further edit invalidates the preview and the confirmation", async () => {
    const { api } = fakeApi();
    await open(api);
    await userEvent.selectOptions(screen.getByLabelText("Setting for module.mail"), "off");
    await userEvent.type(screen.getByLabelText("Reason"), "x");
    await userEvent.click(screen.getByRole("button", { name: /preview changes/i }));
    await userEvent.click(await screen.findByLabelText("I understand and confirm"));
    await userEvent.click(screen.getByLabelText("Kill switch for module.tasks"));
    expect(screen.queryByTestId("fc-preview")).toBeNull();
    expect(screen.getByRole("button", { name: "Publish" })).toBeDisabled();
  });

  it("shows a stale-version conflict and validation paths from the server without publishing blindly", async () => {
    const { api } = fakeApi({
      post: (path) => {
        if (path.endsWith("/preview")) return { changes: [{ path: "features.module.tasks", old: null, new: true }], highImpact: [], requiresConfirmation: false, effectiveChanged: null };
        throw new AdminApiError(409, "conflict", { detail: { code: "stale_base_version", message: "the configuration changed", currentVersion: 9 } });
      },
    });
    await open(api);
    await userEvent.selectOptions(screen.getByLabelText("Setting for module.tasks"), "on");
    await userEvent.type(screen.getByLabelText("Reason"), "r");
    await userEvent.click(screen.getByRole("button", { name: /preview changes/i }));
    await screen.findByTestId("fc-preview");
    await userEvent.click(screen.getByRole("button", { name: "Publish" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(/now at version 9/);
  });

  it("shows server-side validation errors by path on preview", async () => {
    const { api } = fakeApi({
      post: () => { throw new AdminApiError(422, "x", { detail: { code: "invalid_configuration", message: "configuration rejected", errors: [{ path: "desktop.storeUrl", message: "host not allowed" }] } }); },
    });
    await open(api);
    await userEvent.click(screen.getByRole("button", { name: /preview changes/i }));
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("desktop.storeUrl");
    expect(alert).toHaveTextContent("host not allowed");
  });

  it("organisation scope hides global-only policy, and needs an organisation before loading anything", async () => {
    const { api, get } = fakeApi();
    await open(api);
    expect(screen.getByLabelText("Minimum supported version")).toBeInTheDocument();
    await userEvent.selectOptions(screen.getByLabelText("Scope"), "organization");
    expect(await screen.findByText("Choose an organisation")).toBeInTheDocument();
    expect(get.mock.calls.filter(([p]) => String(p).endsWith("/config")).length).toBe(1); // only the earlier global load
  });

  it("history: current has no rollback, ineligible revisions are disabled, rollback needs a reason", async () => {
    const { api, post } = fakeApi();
    await open(api);
    expect(screen.queryByRole("button", { name: "Roll back to v4" })).toBeNull();
    expect(screen.getByRole("button", { name: "Roll back to v2" })).toBeDisabled();
    await userEvent.click(screen.getByRole("button", { name: "Roll back to v3" }));
    const dlg = screen.getByRole("dialog");
    const go = within(dlg).getByRole("button", { name: "Roll back" });
    expect(go).toBeDisabled();
    await userEvent.type(within(dlg).getByLabelText("Rollback reason"), "bad release");
    await userEvent.click(go);
    await waitFor(() => expect(post).toHaveBeenCalledWith("/feature-control/rollback", expect.objectContaining({ targetVersion: 3, baseVersion: 4, reason: "bad release", confirmHighImpact: false })));
  });

  it("rollback surfaces the server's high-impact warning and requires confirmation before retrying", async () => {
    let first = true;
    const { api, post } = fakeApi({
      post: () => {
        if (first) { first = false; throw new AdminApiError(409, "c", { detail: { code: "confirmation_required", message: "high impact", highImpact: ["module disabled: module.mail (global)"] } }); }
        return { version: 5 };
      },
    });
    await open(api);
    await userEvent.click(screen.getByRole("button", { name: "Roll back to v3" }));
    const dlg = screen.getByRole("dialog");
    await userEvent.type(within(dlg).getByLabelText("Rollback reason"), "r");
    await userEvent.click(within(dlg).getByRole("button", { name: "Roll back" }));
    await within(dlg).findByText(/module disabled: module.mail/);
    expect(within(dlg).getByRole("button", { name: "Roll back" })).toBeDisabled();
    await userEvent.click(within(dlg).getByLabelText("Confirm rollback"));
    await userEvent.click(within(dlg).getByRole("button", { name: "Roll back" }));
    await waitFor(() => expect(post).toHaveBeenLastCalledWith("/feature-control/rollback", expect.objectContaining({ confirmHighImpact: true })));
  });
});


describe("FeatureControlSection — mobile targets", () => {
  const mobileCatalogue = {
    ...catalogue,
    platforms: ["desktop", "android", "ios"],
    features: [
      { id: "module.mail", kind: "module", description: "Mail", default: true, failClosed: false, parent: null, platforms: ["desktop", "android", "ios"], wiredIn: true, wiredInMobile: true },
      { id: "module.tasks", kind: "module", description: "Tasks", default: true, failClosed: false, parent: null, platforms: ["desktop", "android", "ios"], wiredIn: true, wiredInMobile: true },
      { id: "feature.mail.external", kind: "feature", description: "Ext", default: true, failClosed: false, parent: "module.mail", platforms: ["desktop"], wiredIn: true, wiredInMobile: false },
    ],
  };
  function mobileApi(post: (path: string, body: any) => any) {
    const base = fakeApi({ post });
    const get = vi.fn(async (path: string, params?: any) => {
      if (path.endsWith("/catalogue")) return mobileCatalogue;
      if (path.endsWith("/effective")) {
        return { served: { configVersion: 3, platform: params?.platform, features: { "module.mail": params?.platform === "android" }, killSwitches: [], version: { state: params?.version === "1.0.0" ? "update_required" : "ok", runtimeSupported: params?.runtime === "9" ? false : true } }, explain: { "module.mail": { enabled: true, reason: "global_platform" } } };
      }
      return (base.get as any)(path, params);
    });
    return { api: { get, post: base.post } as unknown as AdminApi, get, post: base.post };
  }

  it("labels what is shared, what is Android, what is iOS and what is Desktop", async () => {
    const { api } = mobileApi(() => ({}));
    await open(api);
    expect(screen.getByText(/applies to Desktop, Android and iOS|Shared: applies to Desktop, Android and iOS/)).toBeInTheDocument();
    expect(screen.getByText(/Android overrides — global/)).toBeInTheDocument();
    expect(screen.getByText(/iOS overrides — global/)).toBeInTheDocument();
    expect(screen.getByText(/Desktop version policy/)).toBeInTheDocument();
    expect(screen.getByText("Android version policy")).toBeInTheDocument();
    expect(screen.getByText("iOS version policy")).toBeInTheDocument();
  });

  it("says plainly that publishing configuration is not an EAS update or a Store release", async () => {
    const { api } = mobileApi(() => ({}));
    await open(api);
    expect(screen.getByRole("complementary", { name: /not an app release/i })).toHaveTextContent(/does not.*publish an Expo \(EAS\) update/i);
  });

  it("an Android-only change is sent as platforms.android and nothing else", async () => {
    const { api, post } = mobileApi((path) => (path.endsWith("/preview") ? { changes: [], highImpact: [], requiresConfirmation: false, effectiveChanged: null } : { version: 5 }));
    await open(api);
    await userEvent.selectOptions(screen.getByLabelText("Android setting for module.tasks"), "off");
    await userEvent.type(screen.getByLabelText("Reason"), "android only");
    await userEvent.click(screen.getByRole("button", { name: /preview changes/i }));
    await waitFor(() => expect(post).toHaveBeenCalledWith("/feature-control/preview", expect.objectContaining({
      document: { schemaVersion: 1, platforms: { android: { features: { "module.tasks": { enabled: false } } } } },
    })));
  });

  it("only offers a platform setting for features registered for that platform", async () => {
    const { api } = mobileApi(() => ({}));
    await open(api);
    expect(screen.getByLabelText("Android setting for module.mail")).toBeInTheDocument();
    expect(screen.queryByLabelText("Android setting for feature.mail.external")).toBeNull();
    expect(screen.queryByLabelText("iOS setting for feature.mail.external")).toBeNull();
  });

  it("validates runtime versions locally and sends the allow-list in the mobile policy", async () => {
    const { api, post } = mobileApi((path) => (path.endsWith("/preview") ? { changes: [], highImpact: [], requiresConfirmation: false, effectiveChanged: null } : { version: 5 }));
    await open(api);
    const field = screen.getByLabelText("Android supported runtime versions");
    await userEvent.type(field, "1, bad value!");
    expect(screen.getByRole("alert")).toHaveTextContent(/Not a valid runtime version: value!/);
    await userEvent.clear(field);
    await userEvent.type(field, "1, 2");
    await userEvent.type(screen.getByLabelText("Android minimum supported version"), "1.3.0");
    await userEvent.type(screen.getByLabelText("Reason"), "retire runtime 0");
    await userEvent.click(screen.getByRole("button", { name: /preview changes/i }));
    await waitFor(() => expect(post).toHaveBeenCalledWith("/feature-control/preview", expect.objectContaining({
      document: { schemaVersion: 1, mobile: { android: { minimumSupportedVersion: "1.3.0", supportedRuntimeVersions: ["1", "2"] } } },
    })));
  });

  it("shows the per-app effect of a change before publishing", async () => {
    const { api } = mobileApi((path) => (path.endsWith("/preview")
      ? { changes: [{ path: "platforms.ios.killSwitches", old: null, new: ["module.mail"] }], highImpact: [], requiresConfirmation: false, effectiveChanged: ["module.mail"], effectiveChangedByPlatform: { desktop: [], android: [], ios: ["module.mail"] } }
      : { version: 5 }));
    await open(api);
    await userEvent.click(screen.getByLabelText("iOS kill switch for module.mail"));
    await userEvent.click(screen.getByRole("button", { name: /preview changes/i }));
    const list = await screen.findByRole("list", { name: "Effective changes by app" });
    expect(list).toHaveTextContent("iOS: module.mail");
    expect(list).not.toHaveTextContent("Android");
  });

  it("the compatibility checker asks the server for the chosen build and shows the verdict", async () => {
    const { api, get } = mobileApi(() => ({}));
    await open(api);
    await userEvent.selectOptions(screen.getByLabelText("Scope"), "organization");
    await userEvent.selectOptions(screen.getByLabelText("Organisation"), "11111111-1111-1111-1111-111111111111");
    await userEvent.selectOptions(await screen.findByLabelText("Check platform"), "ios");
    await userEvent.type(screen.getByLabelText("Check native version"), "1.0.0");
    await userEvent.type(screen.getByLabelText("Check runtime version"), "9");
    await userEvent.click(screen.getByRole("button", { name: "Check" }));
    const box = await screen.findByTestId("fc-compat");
    expect(box).toHaveTextContent("update_required");
    expect(box).toHaveTextContent(/runtime not on the accepted list/);
    expect(get).toHaveBeenCalledWith("/feature-control/effective", expect.objectContaining({ platform: "ios", version: "1.0.0", runtime: "9" }));
  });
});
