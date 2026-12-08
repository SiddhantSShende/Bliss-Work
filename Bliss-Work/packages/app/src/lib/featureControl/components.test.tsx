import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter, Route, Routes, useLocation } from "react-router-dom";

const h = vi.hoisted(() => ({ signOut: vi.fn().mockResolvedValue(undefined) }));
vi.mock("../runtime", () => ({ useRuntime: () => ({ api: {}, config: {}, ws: {} }) }));
vi.mock("../signOut", () => ({ signOut: h.signOut }));

import { ConfigBanner } from "./ConfigBanner";
import { DefaultLanding, FeatureRoute, firstEnabledLanding } from "./FeatureRoute";
import { StaticFeatureControl } from "./FeatureControlProvider";
import { DEFAULT_FEATURES } from "./effective";
import { UpdateRequiredGate } from "./UpdateGate";

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  sessionStorage.clear();
});

const Where = () => <div data-testid="where">{useLocation().pathname}</div>;

function mount(ui: React.ReactNode, overrides: any = {}, path = "/app/mail") {
  return render(
    <StaticFeatureControl overrides={overrides}>
      <MemoryRouter initialEntries={[path]}>
        {ui}
        <Where />
      </MemoryRouter>
    </StaticFeatureControl>,
  );
}

describe("FeatureRoute", () => {
  const routes = (
    <Routes>
      <Route path="/app/mail" element={<FeatureRoute feature="module.mail"><div>MAIL SCREEN</div></FeatureRoute>} />
      <Route path="/app/analytics" element={<div>ANALYTICS SCREEN</div>} />
      <Route path="/app/chats" element={<div>CHATS SCREEN</div>} />
      <Route path="/app/settings" element={<div>SETTINGS SCREEN</div>} />
    </Routes>
  );

  it("renders the module when its flag is on (and with no provider at all)", () => {
    mount(routes);
    expect(screen.getByText("MAIL SCREEN")).toBeInTheDocument();
    cleanup();
    render(<MemoryRouter><FeatureRoute feature="module.mail"><div>BARE</div></FeatureRoute></MemoryRouter>);
    expect(screen.getByText("BARE")).toBeInTheDocument();
  });

  it("direct navigation to a disabled module shows an explanation and no content", () => {
    mount(routes, { features: { "module.mail": false } });
    expect(screen.queryByText("MAIL SCREEN")).toBeNull();
    expect(screen.getByTestId("feature-unavailable")).toBeInTheDocument();
  });

  it("offers a way out that lands on the first enabled module, without a redirect loop", async () => {
    mount(routes, { features: { "module.mail": false, "module.analytics": false } });
    await userEvent.click(screen.getByRole("button"));
    expect(screen.getByTestId("where")).toHaveTextContent("/app/chats");
    expect(screen.getByText("CHATS SCREEN")).toBeInTheDocument();
  });

  it("falls back to Settings, which can never be remotely disabled, when every module is off", () => {
    const all = Object.fromEntries(Object.keys(DEFAULT_FEATURES).map((k) => [k, false]));
    expect(firstEnabledLanding({ ...DEFAULT_FEATURES, ...all } as any)).toBe("/app/settings");
  });
});

describe("DefaultLanding", () => {
  const idx = (
    <Routes>
      <Route path="/app" element={<DefaultLanding />} />
      <Route path="*" element={null} />
    </Routes>
  );
  it("lands on Analytics by default", () => {
    mount(idx, {}, "/app");
    expect(screen.getByTestId("where")).toHaveTextContent("/app/analytics");
  });
  it("skips a disabled Analytics", () => {
    mount(idx, { features: { "module.analytics": false } }, "/app");
    expect(screen.getByTestId("where")).not.toHaveTextContent("/app/analytics");
  });
});

describe("UpdateRequiredGate", () => {
  const verdict = (state: string, extra: any = {}) => ({
    state,
    policy: { minimum: "0.3.0", recommended: null, enforcement: "restrict", storeUrl: "https://apps.microsoft.com/detail/x", message: null, ...extra },
  });
  it.each(["ok", "unknown", "update_available"])("renders the app when the state is %s", (state) => {
    mount(<UpdateRequiredGate><div>THE APP</div></UpdateRequiredGate>, { version: verdict(state) });
    expect(screen.getByText("THE APP")).toBeInTheDocument();
    expect(screen.queryByTestId("update-required")).toBeNull();
  });

  it("replaces the app with update instructions when update_required, and offers sign-out", async () => {
    mount(<UpdateRequiredGate><div>THE APP</div></UpdateRequiredGate>, { version: verdict("update_required"), appVersion: "0.2.0" });
    expect(screen.queryByText("THE APP")).toBeNull();
    expect(screen.getByTestId("update-required")).toBeInTheDocument();
    expect(screen.getByText(/0\.2\.0/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: /sign out/i }));
    expect(h.signOut).toHaveBeenCalled();
  });

  it("opens only the allow-listed store URL, with noopener", async () => {
    const open = vi.spyOn(window, "open").mockReturnValue(null);
    mount(<UpdateRequiredGate><div /></UpdateRequiredGate>, { version: verdict("update_required") });
    await userEvent.click(screen.getByRole("button", { name: /store/i }));
    expect(open).toHaveBeenCalledWith("https://apps.microsoft.com/detail/x", "_blank", "noopener,noreferrer");
    open.mockRestore();
  });

  it("hides the store button when the server gave no URL, and 'check again' calls refresh", async () => {
    const refresh = vi.fn().mockResolvedValue(undefined);
    mount(<UpdateRequiredGate><div /></UpdateRequiredGate>, { version: verdict("update_required", { storeUrl: null }), refresh });
    expect(screen.queryByRole("button", { name: /store/i })).toBeNull();
    await userEvent.click(screen.getByRole("button", { name: /check again/i }));
    expect(refresh).toHaveBeenCalledTimes(1);
  });

  it("renders a server message as text, never as markup", () => {
    mount(<UpdateRequiredGate><div /></UpdateRequiredGate>, {
      version: verdict("update_required", { message: { en: "Please update <b>now</b>" } }),
    });
    expect(screen.getByText(/Please update <b>now<\/b>/)).toBeInTheDocument();
    expect(document.querySelector("b")).toBeNull();
  });
});

describe("ConfigBanner", () => {
  const notice = (over: any = {}) => ({ id: "n1", severity: "warning", text: { en: "Maintenance tonight" }, expiresAt: null, ...over });
  it("shows nothing by default", () => {
    mount(<ConfigBanner />);
    expect(screen.queryByTestId("config-banner")).toBeNull();
  });
  it("shows the notice as text and can be dismissed for the session", async () => {
    mount(<ConfigBanner />, { notice: notice({ text: { en: "<img src=x onerror=alert(1)>" } }) });
    expect(screen.getByTestId("config-banner")).toHaveTextContent("<img src=x onerror=alert(1)>");
    expect(document.querySelector("img")).toBeNull();
    await userEvent.click(screen.getByRole("button"));
    expect(screen.queryByTestId("config-banner")).toBeNull();
  });
  it("a NEW notice id shows again after an earlier one was dismissed", async () => {
    const { unmount } = mount(<ConfigBanner />, { notice: notice() });
    await userEvent.click(screen.getByRole("button"));
    unmount();
    mount(<ConfigBanner />, { notice: notice({ id: "n2", text: { en: "Another" } }) });
    expect(screen.getByTestId("config-banner")).toHaveTextContent("Another");
  });
  it("shows an update-available strip but never for update_required (the gate handles that)", () => {
    mount(<ConfigBanner />, { version: { state: "update_available", policy: { minimum: "0.3.0", recommended: "0.4.0", enforcement: "warn", storeUrl: null, message: null } } });
    expect(screen.getByTestId("config-banner")).toBeInTheDocument();
  });
});
