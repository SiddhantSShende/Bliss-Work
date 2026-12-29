/**
 * MSA-14 / Store policy 10.5.1: the Privacy Policy and Terms of Service must be
 * reachable from inside the product, without signing in.
 *
 * Runs the real auth screens (Login, Onboarding, InviteAccept — all of which
 * render through AuthLayout), the real Settings page and the real i18n
 * catalogs; only the network-facing runtime is stubbed. Nothing in the session
 * store is set, so every auth-screen case is the signed-out state.
 */
import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, within } from "@testing-library/react";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { ThemeProvider } from "@taskboard/ui";
import { LEGAL_URLS } from "@taskboard/shared";

const h = vi.hoisted(() => ({
  api: {
    getCaptcha: vi.fn(),
    verifyInvite: vi.fn(),
  },
}));
vi.mock("../lib/runtime", () => ({ useRuntime: () => ({ api: h.api, config: {} }) }));
vi.mock("../lib/authChannel", () => ({ broadcastSession: vi.fn() }));
vi.mock("sonner", () => ({ toast: { error: vi.fn(), success: vi.fn() } }));
vi.mock("../features/SettingsSupport", () => ({ SettingsSupport: () => null }));

import { Login } from "../routes/Login";
import { Onboarding } from "../routes/Onboarding";
import { InviteAccept } from "../routes/InviteAccept";
import { Settings } from "../routes/Settings";
import { LegalLinks, SignupLegalNotice } from "./LegalLinks";

beforeEach(() => {
  h.api.getCaptcha.mockReset();
  h.api.getCaptcha.mockResolvedValue({ captchaId: "cap-1", captchaImage: "data:image/png;base64,AAAA", expiresIn: 300 });
  h.api.verifyInvite.mockReset();
  h.api.verifyInvite.mockResolvedValue({ email: "sam@example.com", orgName: "Acme", valid: true });
});

/** Both documents as real links: right href, external, no opener, descriptive name. */
function expectLegalLinks(scope: ReturnType<typeof within>) {
  const privacy = scope.getByRole("link", { name: /Privacy Policy/ });
  const terms = scope.getByRole("link", { name: /Terms of Service/ });
  expect(privacy).toHaveAttribute("href", LEGAL_URLS.privacyPolicy);
  expect(terms).toHaveAttribute("href", LEGAL_URLS.termsOfService);
  for (const a of [privacy, terms]) {
    expect(a).toHaveAttribute("target", "_blank");
    expect(a.getAttribute("rel")).toContain("noopener");
  }
  // Screen-reader users are told the link leaves the app.
  expect(privacy).toHaveAccessibleName("Privacy Policy (opens in your browser)");
}

describe("public legal URLs", () => {
  it("are https (the desktop allow-list opens nothing else) and unchanged from the published pages", () => {
    expect(LEGAL_URLS.privacyPolicy).toBe("https://app.blissworknetwork.com/privacy");
    expect(LEGAL_URLS.termsOfService).toBe("https://app.blissworknetwork.com/terms");
    for (const url of Object.values(LEGAL_URLS)) expect(new URL(url).protocol).toBe("https:");
  });
});

describe("LegalLinks", () => {
  it("is a labelled navigation landmark with both documents", () => {
    render(<LegalLinks />);
    expectLegalLinks(within(screen.getByRole("navigation", { name: "Legal" })));
  });
});

describe("SignupLegalNotice", () => {
  it("links the Terms and the Privacy Policy inside the sentence", () => {
    render(<SignupLegalNotice />);
    expectLegalLinks(within(screen.getByText(/By continuing you agree to the/)));
  });
});

describe("signed-out screens", () => {
  it("Login shows the links", () => {
    render(
      <MemoryRouter initialEntries={["/login"]}>
        <Login />
      </MemoryRouter>,
    );
    expectLegalLinks(within(screen.getByRole("navigation", { name: "Legal" })));
  });

  it("Onboarding (registration) shows the links and the agreement sentence", () => {
    render(
      <MemoryRouter initialEntries={["/onboarding"]}>
        <Onboarding />
      </MemoryRouter>,
    );
    expectLegalLinks(within(screen.getByRole("navigation", { name: "Legal" })));
    expectLegalLinks(within(screen.getByText(/By continuing you agree to the/)));
  });

  it("InviteAccept shows the links and the agreement sentence", async () => {
    render(
      <MemoryRouter initialEntries={["/invite?token=inv-1"]}>
        <Routes>
          <Route path="/invite" element={<InviteAccept />} />
        </Routes>
      </MemoryRouter>,
    );
    await screen.findByText("Invited as sam@example.com");
    expectLegalLinks(within(screen.getByRole("navigation", { name: "Legal" })));
    expectLegalLinks(within(screen.getByText(/By continuing you agree to the/)));
  });
});

describe("Settings", () => {
  it("has a Legal card with both documents and the unchanged support contact", () => {
    render(
      <MemoryRouter>
        <ThemeProvider authenticated>
          <Settings />
        </ThemeProvider>
      </MemoryRouter>,
    );
    expect(screen.getByText("Legal", { selector: "div" })).toBeInTheDocument();
    expectLegalLinks(within(screen.getByRole("navigation", { name: "Legal" })));
    expect(screen.getByRole("link", { name: "siddhant.shende@consultrnr.com" })).toHaveAttribute(
      "href",
      "mailto:siddhant.shende@consultrnr.com",
    );
  });
});
