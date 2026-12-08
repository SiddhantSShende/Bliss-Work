import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { ApiError } from "@taskboard/shared";

const ACC = "22222222-2222-4222-8222-222222222222";
const h = vi.hoisted(() => ({
  api: {
    extMailAccounts: vi.fn(),
    uploadExtAttachment: vi.fn(),
    deleteExtAttachment: vi.fn(),
    sendExtMail: vi.fn(),
    extOutgoing: vi.fn(),
    resolveExtSend: vi.fn(),
  },
}));
vi.mock("../lib/runtime", () => ({ useRuntime: () => ({ api: h.api, config: {} }) }));
vi.mock("../store/session", () => ({ useSession: (sel: (s: { status: string }) => unknown) => sel({ status: "authed" }) }));
vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));

import { StaticFeatureControl } from "../lib/featureControl/FeatureControlProvider";
import { ExtMailCompose } from "./ExtMailCompose";
import { ExtMailAccounts } from "./ExtMailAccounts";

const account = (over: Record<string, unknown> = {}) => ({
  id: ACC, provider: "imap", authKind: "password", email: "me@example.com", displayName: "",
  imapHost: "imap.example.com", smtpHost: "smtp.example.com", status: "active",
  retentionDays: 90, syncEnabled: true, createdAt: "2026-01-01T00:00:00Z",
  capabilities: { archive: false, trash: true, send: true, reauth: true }, ...over,
});

// External Mail is deferred to V2 (feature.mail.external defaults OFF). These tests keep the V2 implementation
// covered, so they switch the capability on explicitly.
const EXT_ON = { features: { "feature.mail.external": true as const } };

function wrap(ui: React.ReactNode) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <StaticFeatureControl overrides={EXT_ON}>
        <MemoryRouter>{ui}</MemoryRouter>
      </StaticFeatureControl>
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  vi.clearAllMocks();
  h.api.extMailAccounts.mockResolvedValue({ accounts: [account()], entitlements: { imap: true }, available: { imap: true } });
  h.api.deleteExtAttachment.mockResolvedValue(undefined);
});

const refused = (code: string) => new ApiError(413, "refused", { code } as never);

async function fillAndAttach(name = "report.pdf") {
  wrap(<ExtMailCompose />);
  await userEvent.type(await screen.findByLabelText("To"), "you@example.com");
  const file = new File(["%PDF-1.4"], name, { type: "application/pdf" });
  await userEvent.upload(document.querySelector('input[type="file"]') as HTMLInputElement, file);
}

describe("ExtMailCompose attachments", () => {
  it("an accepted file is listed and its id is what gets sent", async () => {
    h.api.uploadExtAttachment.mockResolvedValue({ id: "a1", accountId: ACC, filename: "report.pdf", contentType: "application/pdf", size: 4096 });
    h.api.sendExtMail.mockResolvedValue({ outgoingId: "o1" });
    h.api.extOutgoing.mockResolvedValue({ status: "queued" });
    await fillAndAttach();
    expect(await screen.findByText("report.pdf")).toBeInTheDocument();
    expect(h.api.uploadExtAttachment).toHaveBeenCalledWith(ACC, expect.any(File));
    await userEvent.click(screen.getByRole("button", { name: /^Send$/ }));
    await waitFor(() => expect(h.api.sendExtMail).toHaveBeenCalled());
    expect(h.api.sendExtMail.mock.calls[0]?.[0]).toMatchObject({ attachmentIds: ["a1"] });
  });

  it("a refused file never appears and the reason is shown", async () => {
    h.api.uploadExtAttachment.mockRejectedValue(refused("attachment_infected"));
    await fillAndAttach("evil.pdf");
    expect(await screen.findByText(/evil\.pdf was blocked: malware detected/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Remove evil\.pdf/ })).toBeNull();
  });

  it("an unavailable scanner is reported as such, not as a bad file", async () => {
    h.api.uploadExtAttachment.mockRejectedValue(refused("attachment_scan_unavailable"));
    await fillAndAttach();
    expect(await screen.findByText(/malware scan is unavailable/)).toBeInTheDocument();
  });

  it("removing a file deletes the staged copy on the server", async () => {
    h.api.uploadExtAttachment.mockResolvedValue({ id: "a1", accountId: ACC, filename: "report.pdf", contentType: "application/pdf", size: 10 });
    await fillAndAttach();
    await userEvent.click(await screen.findByRole("button", { name: /Remove report\.pdf/ }));
    expect(h.api.deleteExtAttachment).toHaveBeenCalledWith("a1");
    expect(screen.queryByText("report.pdf")).toBeNull();
  });
});

describe("ExtMailCompose delivery states", () => {
  async function sendAndReach(status: string) {
    h.api.sendExtMail.mockResolvedValue({ outgoingId: "o1" });
    h.api.extOutgoing.mockResolvedValue({ status });
    wrap(<ExtMailCompose />);
    await userEvent.type(await screen.findByLabelText("To"), "you@example.com");
    await userEvent.click(screen.getByRole("button", { name: /^Send$/ }));
  }

  it("an unconfirmed send offers Send again / Don't send again, and never retries on its own", async () => {
    await sendAndReach("ambiguous");
    expect(await screen.findByText(/could not confirm whether this message was delivered/i, {}, { timeout: 4000 })).toBeInTheDocument();
    h.api.resolveExtSend.mockResolvedValue({});
    await userEvent.click(screen.getByRole("button", { name: "Don't send again" }));
    expect(h.api.resolveExtSend).toHaveBeenCalledWith("o1", "discard");
    expect(await screen.findByText(/Nothing more will be sent/)).toBeInTheDocument();
  });

  it("a held send says it will go out when sending resumes", async () => {
    await sendAndReach("held");
    expect(await screen.findByText(/This message will go out automatically/, {}, { timeout: 4000 })).toBeInTheDocument();
  });
});

describe("ExtMailAccounts lifecycle display", () => {
  it("shows why a mailbox is paused, and its stored size", async () => {
    h.api.extMailAccounts.mockResolvedValue({
      accounts: [account({ pausedReason: "plan_required", storedBytes: 5 * 1024 * 1024 })],
      entitlements: { imap: true }, available: { imap: true },
    });
    wrap(<ExtMailAccounts />);
    expect(await screen.findByText(/not included in your organization's current plan/)).toBeInTheDocument();
    expect(screen.getByText("5.0 MB stored")).toBeInTheDocument();
  });

  it("explains a quota stop instead of showing a raw code", async () => {
    h.api.extMailAccounts.mockResolvedValue({
      accounts: [account({ status: "error", statusDetail: "org_quota_exceeded" })],
      entitlements: { imap: true }, available: { imap: true },
    });
    wrap(<ExtMailAccounts />);
    expect(await screen.findByText(/storage limit is reached/)).toBeInTheDocument();
    expect(screen.queryByText("org_quota_exceeded")).toBeNull();
  });
});
