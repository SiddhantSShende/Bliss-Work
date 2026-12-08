import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { ApiError } from "@taskboard/shared";

const h = vi.hoisted(() => ({
  api: {
    extMailAccounts: vi.fn(),
    downloadExtAttachment: vi.fn(),
  },
  saved: vi.fn(),
}));
vi.mock("../../lib/runtime", () => ({ useRuntime: () => ({ api: h.api, config: {} }) }));
vi.mock("../../store/session", () => ({ useSession: (sel: (s: { status: string }) => unknown) => sel({ status: "authed" }) }));
vi.mock("../../lib/download", () => ({ downloadBlob: h.saved }));

import { StaticFeatureControl } from "../../lib/featureControl/FeatureControlProvider";
import { ExtMailNav } from "./ExtMailNav";
import { SandboxedHtml } from "./SandboxedHtml";
import { ExtAttachments, refusalOf } from "./ExtAttachments";
import { SourceBadge } from "./SourceBadge";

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

const acct = {
  id: "22222222-2222-4222-8222-222222222222",
  provider: "imap",
  authKind: "password",
  email: "me@example.com",
  displayName: "",
  imapHost: "imap.example.com",
  smtpHost: "smtp.example.com",
  status: "active",
  retentionDays: 90,
  syncEnabled: true,
  createdAt: "2026-01-01T00:00:00Z",
  capabilities: { archive: true, trash: true, send: true, reauth: true },
};

beforeEach(() => {
  vi.clearAllMocks();
  localStorage.clear();
});

describe("ExtMailNav", () => {
  it("renders NOTHING when the deployment has external mail off", async () => {
    h.api.extMailAccounts.mockRejectedValue(new ApiError(400, "invalid mail id"));
    const { container } = wrap(<ExtMailNav />);
    await waitFor(() => expect(h.api.extMailAccounts).toHaveBeenCalled());
    expect(container.innerHTML).toBe("");
  });

  it("offers All / Internal / External and the mailbox list when it is on", async () => {
    h.api.extMailAccounts.mockResolvedValue({ accounts: [acct], entitlements: { imap: true }, available: {} });
    wrap(<ExtMailNav />);
    expect(await screen.findByRole("radio", { name: /All Mail/ })).toBeInTheDocument();
    expect(screen.getByRole("radio", { name: /Internal Mail/ })).toBeInTheDocument();
    expect(screen.getByRole("radio", { name: /External Mail/ })).toBeInTheDocument();
    // With a mailbox connected the default is All Mail, and the account is listed.
    expect(screen.getByRole("radio", { name: /All Mail/ })).toHaveAttribute("aria-checked", "true");
    expect(screen.getByText("me@example.com")).toBeInTheDocument();
    // Choosing Internal hides the account filter (an account is an external concept).
    await userEvent.click(screen.getByRole("radio", { name: /Internal Mail/ }));
    expect(screen.getByRole("radio", { name: /Internal Mail/ })).toHaveAttribute("aria-checked", "true");
    expect(screen.queryByText("me@example.com")).not.toBeInTheDocument();
  });

  it("defaults to Internal until a mailbox is connected, so Mail looks as it always did", async () => {
    h.api.extMailAccounts.mockResolvedValue({ accounts: [], entitlements: {}, available: {} });
    wrap(<ExtMailNav />);
    expect(await screen.findByRole("radio", { name: /Internal Mail/ })).toHaveAttribute("aria-checked", "true");
  });
});

describe("SourceBadge", () => {
  it("labels by the server's source, and names the mailbox for External", () => {
    wrap(
      <>
        <SourceBadge source="INTERNAL" />
        <SourceBadge source="EXTERNAL" account="me@example.com" />
      </>,
    );
    expect(document.querySelector('[data-source="INTERNAL"]')).toHaveTextContent("Internal");
    expect(document.querySelector('[data-source="EXTERNAL"]')).toHaveTextContent("External");
    expect(document.querySelector('[data-source="EXTERNAL"]')).toHaveTextContent("me@example.com");
  });
});

describe("SandboxedHtml", () => {
  it("is sandboxed WITHOUT scripts, forms or top navigation, with a CSP and no referrer", () => {
    h.api.downloadExtAttachment.mockRejectedValue(new Error("none"));
    wrap(<SandboxedHtml messageId="m" html="<p>hi</p>" attachments={[]} />);
    const frame = screen.getByTitle("message") as HTMLIFrameElement;
    const sb = frame.getAttribute("sandbox") ?? "";
    for (const forbidden of ["allow-scripts", "allow-forms", "allow-top-navigation", "allow-modals", "allow-downloads"]) {
      expect(sb).not.toContain(forbidden);
    }
    expect(frame.getAttribute("referrerpolicy")).toBe("no-referrer");
    const doc = frame.getAttribute("srcdoc") ?? "";
    expect(doc).toContain("<p>hi</p>");
    expect(doc).toContain("default-src 'none'");
  });

  it("fetches inline images through the gated endpoint and tolerates a refusal", async () => {
    h.api.downloadExtAttachment.mockRejectedValue(new ApiError(422, "blocked", { domainCode: "attachment_infected" }));
    wrap(
      <SandboxedHtml
        messageId="m"
        html='<img src="cid:logo@x">'
        attachments={[{ id: "a1", filename: "l.png", contentType: "image/png", contentId: "logo@x", size: 1, inline: true, verdict: "unscanned" }]}
      />,
    );
    await waitFor(() => expect(h.api.downloadExtAttachment).toHaveBeenCalledWith("m", "a1", true));
    // The refused image is simply not resolved — the cid: reference stays inert.
    expect((screen.getByTitle("message") as HTMLIFrameElement).getAttribute("srcdoc")).toContain("cid:logo@x");
  });
});

describe("SandboxedHtml inline images are fetched politely", () => {
  it("never more than a few at a time and never more than the cap, however many the message has", async () => {
    let live = 0;
    let peak = 0;
    let calls = 0;
    h.api.downloadExtAttachment.mockImplementation(async () => {
      calls++;
      live++;
      peak = Math.max(peak, live);
      await new Promise((r) => setTimeout(r, 5));
      live--;
      return new Blob(["x"]);
    });
    URL.createObjectURL = vi.fn(() => "blob:x");
    URL.revokeObjectURL = vi.fn();
    const many = Array.from({ length: 100 }, (_, i) => ({ id: `a${i}`, filename: `i${i}.png`, contentType: "image/png", contentId: `c${i}`, size: 1, inline: true, verdict: "unscanned" as const }));
    wrap(<SandboxedHtml messageId="m" html="<p>x</p>" attachments={many as never} />);
    await waitFor(() => expect(calls).toBe(20));
    expect(peak).toBeLessThanOrEqual(2);
  });
});

describe("ExtAttachments", () => {
  const att = (over = {}) => ({ id: "a1", filename: "report.pdf", contentType: "application/pdf", size: 2048, inline: false, verdict: "unscanned", ...over });

  it("never claims an unscanned file is safe", () => {
    wrap(<ExtAttachments messageId="m" attachments={[att() as never]} />);
    expect(screen.getByText(/Scanned when downloaded/)).toBeInTheDocument();
    expect(screen.queryByText(/clean/i)).not.toBeInTheDocument();
  });

  it("saves the file only when the server returns bytes", async () => {
    const blob = new Blob(["%PDF"]);
    h.api.downloadExtAttachment.mockResolvedValue(blob);
    wrap(<ExtAttachments messageId="m" attachments={[att() as never]} />);
    await userEvent.click(screen.getByRole("button", { name: /Download/ }));
    await waitFor(() => expect(h.saved).toHaveBeenCalledWith(blob, "report.pdf"));
  });

  it("shows the refusal and disables the button when the server refuses", async () => {
    h.api.downloadExtAttachment.mockRejectedValue(new ApiError(422, "malware", { domainCode: "attachment_infected" }));
    wrap(<ExtAttachments messageId="m" attachments={[att() as never]} />);
    await userEvent.click(screen.getByRole("button", { name: /Download/ }));
    expect(await screen.findByText(/malware detected/)).toBeInTheDocument();
    expect(h.saved).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: /Download/ })).toBeDisabled();
  });

  it("an already-blocked attachment is shown as blocked and cannot be fetched", () => {
    wrap(<ExtAttachments messageId="m" attachments={[att({ verdict: "blocked_type", filename: "setup.exe" }) as never]} />);
    expect(screen.getByText(/unsafe file type/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /Download/ })).toBeDisabled();
  });

  it("inline images are not listed as downloads", () => {
    wrap(<ExtAttachments messageId="m" attachments={[att({ inline: true, contentId: "x", contentType: "image/png" }) as never]} />);
    expect(screen.queryByRole("button", { name: /Download/ })).not.toBeInTheDocument();
  });
});

describe("refusalOf", () => {
  it("recognises the server's attachment codes and nothing else", () => {
    expect(refusalOf(new ApiError(422, "x", { domainCode: "attachment_infected" }))).toBe("infected");
    expect(refusalOf(new ApiError(503, "x", { domainCode: "attachment_scan_unavailable" }))).toBe("scan_unavailable");
    expect(refusalOf(new ApiError(404, "x"))).toBeNull();
    expect(refusalOf(new ApiError(422, "x", { domainCode: "attachment_bogus" }))).toBeNull();
    expect(refusalOf(new Error("x"))).toBeNull();
  });
});
