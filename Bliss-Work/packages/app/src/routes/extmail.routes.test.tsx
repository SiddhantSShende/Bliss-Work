import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";

const h = vi.hoisted(() => ({
  api: {
    extMailAccounts: vi.fn(),
    unifiedMail: vi.fn(),
    startExtOAuth: vi.fn(),
    connectExtImap: vi.fn(),
  },
}));
vi.mock("../lib/runtime", () => ({ useRuntime: () => ({ api: h.api, config: {} }) }));
vi.mock("../store/session", () => ({ useSession: (sel: (s: { status: string }) => unknown) => sel({ status: "authed" }) }));
vi.mock("../lib/userLabel", () => ({ useUserLabels: () => ({ nameOf: (_id: unknown, fb?: string) => fb ?? "", emailOf: () => "" }) }));
vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));

import { StaticFeatureControl } from "../lib/featureControl/FeatureControlProvider";
import { ExtMailAccounts } from "./ExtMailAccounts";
import { UnifiedMailList } from "./UnifiedMailList";

// External Mail is deferred to V2 (feature.mail.external defaults OFF). These tests keep the V2 implementation
// covered, so they switch the capability on explicitly.
const EXT_ON = { features: { "feature.mail.external": true as const } };

function wrap(ui: React.ReactNode, entry = "/app/mail/all") {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <StaticFeatureControl overrides={EXT_ON}>
        <MemoryRouter initialEntries={[entry]}>{ui}</MemoryRouter>
      </StaticFeatureControl>
    </QueryClientProvider>,
  );
}

const assign = vi.fn();
beforeEach(() => {
  vi.clearAllMocks();
  localStorage.clear();
  h.api.startExtOAuth.mockResolvedValue({ url: "https://login.example/consent" });
  Object.defineProperty(window, "location", { value: { ...window.location, assign }, writable: true });
});

describe("ExtMailAccounts — what is offered follows the plan and the deployment", () => {
  it("free plan: Outlook is connectable; Gmail and IMAP say why they are not", async () => {
    h.api.extMailAccounts.mockResolvedValue({
      accounts: [],
      entitlements: { microsoft: true, gmail: false, imap: false },
      available: { microsoft: true, gmail: true, imap: true },
    });
    wrap(<ExtMailAccounts />);
    const outlook = await screen.findByRole("button", { name: /Connect Outlook/ });
    expect(outlook).toBeEnabled();
    expect(screen.getByRole("button", { name: /Connect Gmail/ })).toBeDisabled();
    expect(screen.getByRole("button", { name: /Connect another mailbox/ })).toBeDisabled();
    expect(screen.getAllByText(/Requires the Enterprise plan/).length).toBe(2);
    // The reason is on screen, not behind a failed click.
    await userEvent.click(outlook);
    await waitFor(() => expect(h.api.startExtOAuth).toHaveBeenCalledWith("microsoft", expect.objectContaining({ redirectAfter: "/app/mail/accounts" })));
    // The browser is handed to the provider's consent screen.
    await waitFor(() => expect(assign).toHaveBeenCalledWith("https://login.example/consent"));
  });

  it("enterprise plan but no Google app configured on this deployment: Gmail is disabled with that reason", async () => {
    h.api.extMailAccounts.mockResolvedValue({
      accounts: [],
      entitlements: { microsoft: true, gmail: true, imap: true },
      available: { microsoft: true, gmail: false, imap: true },
    });
    wrap(<ExtMailAccounts />);
    expect(await screen.findByRole("button", { name: /Connect Gmail/ })).toBeDisabled();
    expect(screen.getByText(/Not available on this deployment/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /Connect another mailbox/ })).toBeEnabled();
  });

  it("an account that needs the user shows a Reconnect action and the reason", async () => {
    h.api.extMailAccounts.mockResolvedValue({
      accounts: [
        {
          id: "22222222-2222-4222-8222-222222222222", provider: "microsoft", authKind: "oauth", email: "me@example.com", displayName: "",
          imapHost: "outlook.office365.com", smtpHost: "smtp.office365.com", status: "needs_reauth", statusDetail: "auth_failed",
          retentionDays: 90, syncEnabled: true, createdAt: "2026-01-01T00:00:00Z",
          capabilities: { archive: true, trash: true, send: false, reauth: true },
        },
      ],
      entitlements: { microsoft: true },
      available: { microsoft: true },
    });
    wrap(<ExtMailAccounts />);
    expect(await screen.findByText("Reconnect needed")).toBeInTheDocument();
    expect(screen.getByText(/rejected the sign-in/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: /Reconnect/ }));
    await waitFor(() => expect(h.api.startExtOAuth).toHaveBeenCalledWith("microsoft", expect.objectContaining({ accountId: "22222222-2222-4222-8222-222222222222" })));
  });

  it("disconnecting asks first and says the provider's mail is not touched", async () => {
    h.api.extMailAccounts.mockResolvedValue({
      accounts: [
        {
          id: "22222222-2222-4222-8222-222222222222", provider: "imap", authKind: "password", email: "me@example.com", displayName: "",
          imapHost: "imap.example.com", smtpHost: "smtp.example.com", status: "active",
          retentionDays: 90, syncEnabled: true, createdAt: "2026-01-01T00:00:00Z",
          capabilities: { archive: false, trash: true, send: true, reauth: true },
        },
      ],
      entitlements: { imap: true },
      available: { imap: true },
    });
    wrap(<ExtMailAccounts />);
    await userEvent.click(await screen.findByRole("button", { name: /^Disconnect$/ }));
    expect(screen.getByText(/Mail on your provider is not touched/)).toBeInTheDocument();
  });
});

describe("UnifiedMailList", () => {
  const acct = {
    id: "22222222-2222-4222-8222-222222222222", provider: "imap", authKind: "password", email: "me@example.com", displayName: "",
    imapHost: "i", smtpHost: "s", status: "active", retentionDays: 90, syncEnabled: true, createdAt: "2026-01-01T00:00:00Z",
    capabilities: { archive: true, trash: true, send: true, reauth: true },
  };

  it("shows internal and external rows together, each labelled and linked to its own reader", async () => {
    h.api.extMailAccounts.mockResolvedValue({ accounts: [acct], entitlements: { imap: true }, available: {} });
    const now = new Date().toISOString();
    h.api.unifiedMail.mockResolvedValue({
      nextCursor: null,
      items: [
        { source: "EXTERNAL", id: "e1", folder: "inbox", subject: "From the outside", snippet: "ext snippet", from: { name: "Bob", address: "bob@example.org" }, at: now, isRead: false, isStarred: false, hasAttachments: false, accountId: acct.id, accountEmail: "me@example.com" },
        { source: "INTERNAL", id: "i1", folder: "inbox", subject: "From a colleague", snippet: "int snippet", from: { name: "jane", address: "" }, at: now, isRead: true, isStarred: false, hasAttachments: false, peerUserId: "p1" },
      ],
    });
    wrap(<UnifiedMailList />);
    const ext = await screen.findByText("From the outside");
    const int = screen.getByText("From a colleague");
    expect(ext.closest("a")).toHaveAttribute("href", expect.stringContaining("/app/mail/ext/e1"));
    expect(int.closest("a")).toHaveAttribute("href", expect.stringContaining("/app/mail/message/i1"));
    expect(document.querySelector('[data-source="EXTERNAL"]')).toBeTruthy();
    expect(document.querySelector('[data-source="INTERNAL"]')).toBeTruthy();
    // With mailboxes connected and no preference yet, the default is All Mail.
    expect(h.api.unifiedMail).toHaveBeenCalledWith(expect.objectContaining({ source: "all", folder: "inbox" }));
  });

  it("an empty folder says so; a failed load offers retry", async () => {
    h.api.extMailAccounts.mockResolvedValue({ accounts: [acct], entitlements: {}, available: {} });
    h.api.unifiedMail.mockResolvedValue({ items: [], nextCursor: null });
    wrap(<UnifiedMailList />);
    expect(await screen.findByText("Nothing here")).toBeInTheDocument();
  });

  it("surfaces a load failure instead of an empty mailbox", async () => {
    h.api.extMailAccounts.mockResolvedValue({ accounts: [acct], entitlements: {}, available: {} });
    h.api.unifiedMail.mockRejectedValue(new Error("boom"));
    wrap(<UnifiedMailList />);
    expect(await screen.findByText("Could not load mail.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Try again" })).toBeInTheDocument();
  });
});
