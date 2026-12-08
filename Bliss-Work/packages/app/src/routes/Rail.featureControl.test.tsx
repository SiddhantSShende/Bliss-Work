import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";

const h = vi.hoisted(() => ({ subscriptionStatus: vi.fn().mockResolvedValue({ status: "ACTIVE", access: true, isAdmin: true, planType: "monthly" }), navigate: vi.fn() }));
vi.mock("../lib/runtime", () => ({ useRuntime: () => ({ api: h, config: {} }) }));
vi.mock("../lib/navPending", () => ({ useTrackedNavigate: () => h.navigate }));
vi.mock("../features/ProfileMenu", () => ({ ProfileMenu: () => null }));
vi.mock("../store/session", () => ({
  useSession: (sel: (s: { user: { roles: string[] } }) => unknown) => sel({ user: { roles: ["org_admin"] } }),
}));

import { Rail } from "./Rail";
import { StaticFeatureControl } from "../lib/featureControl/FeatureControlProvider";

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

function renderRail(features: Record<string, boolean> | null, variant: "side" | "drawer" | "bottom" = "side") {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const rail = (
    <MemoryRouter initialEntries={["/app/settings"]}>
      <Rail section="settings" variant={variant} />
    </MemoryRouter>
  );
  return render(
    <QueryClientProvider client={qc}>
      {features ? <StaticFeatureControl overrides={{ features }}>{rail}</StaticFeatureControl> : rail}
    </QueryClientProvider>,
  );
}
const names = () => screen.getAllByRole("button").map((b) => (b.getAttribute("aria-label") ?? b.textContent ?? "").trim());

describe("Rail honours remote feature flags", () => {
  it("without a provider (or with everything on) shows the same items as before", () => {
    renderRail(null);
    const before = names();
    cleanup();
    renderRail({});
    expect(names()).toEqual(before);
    expect(before.some((n) => /mail/i.test(n))).toBe(true);
  });

  it("a disabled module's entry disappears; the others stay", () => {
    renderRail(null);
    const all = names();
    cleanup();
    renderRail({ "module.mail": false });
    const after = names();
    expect(after.some((n) => /^mail/i.test(n))).toBe(false);
    expect(after.length).toBe(all.length - 1);
  });

  it("Settings can never be removed remotely", () => {
    const off = { "module.analytics": false, "module.mail": false, "module.meetings": false, "module.chats": false, "module.tasks": false, "module.channels": false, "module.members": false };
    renderRail(off);
    expect(names().some((n) => /^settings$/i.test(n))).toBe(true);
  });

  it("applies in the bottom (mobile) variant too", () => {
    renderRail(null, "bottom");
    const all = names();
    cleanup();
    renderRail({ "module.tasks": false, "module.chats": false, "module.mail": false, "module.meetings": false, "module.analytics": false, "module.channels": false, "module.members": false }, "bottom");
    expect(names().length).toBeLessThan(all.length);
  });
});
