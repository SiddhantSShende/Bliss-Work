/**
 * Bulk-invite import: TXT upload, preview classification (invalid/duplicate/
 * already-invited/existing-member), row removal, and submitting the batch.
 */
import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

const h = vi.hoisted(() => ({
  api: { parseInviteImport: vi.fn(), createInvitesBatch: vi.fn() },
  toast: { success: vi.fn(), error: vi.fn(), warning: vi.fn() },
}));
vi.mock("../lib/runtime", () => ({
  useRuntime: () => ({ api: h.api }),
}));
vi.mock("sonner", () => ({ toast: h.toast }));

import { InviteImportDialog } from "./InviteImportDialog";

function renderDialog(props: Partial<React.ComponentProps<typeof InviteImportDialog>> = {}) {
  const onClose = vi.fn();
  const onSent = vi.fn();
  render(
    <InviteImportDialog
      open
      onClose={onClose}
      existingInviteEmails={["already-invited@example.com"]}
      existingMemberEmails={["member@example.com"]}
      onSent={onSent}
      {...props}
    />,
  );
  return { onClose, onSent, user: userEvent.setup() };
}

beforeEach(() => {
  h.api.parseInviteImport.mockReset();
  h.api.createInvitesBatch.mockReset();
  Object.values(h.toast).forEach((f) => f.mockReset());
});

async function pickFile(user: ReturnType<typeof userEvent.setup>, content: string, name = "emails.txt") {
  const file = new File([content], name, { type: "text/plain" });
  const input = document.querySelector('input[type="file"]') as HTMLInputElement;
  await user.upload(input, file);
}

describe("InviteImportDialog", () => {
  it("classifies parsed addresses: valid, invalid, duplicate, already invited, existing member", async () => {
    h.api.parseInviteImport.mockResolvedValue({
      emails: [
        "new@example.com",
        "not-an-email",
        "new@example.com",
        "already-invited@example.com",
        "member@example.com",
      ],
      ambiguousColumns: null,
      totalRowsSeen: 5,
      truncated: false,
    });
    const { user } = renderDialog();

    await pickFile(user, "irrelevant, parseInviteImport is mocked");

    expect((await screen.findAllByText("new@example.com")).length).toBe(2); // the address + its duplicate
    expect(screen.getByText("Ready to invite")).toBeInTheDocument();
    expect(screen.getByText("Invalid email")).toBeInTheDocument();
    expect(screen.getByText("Duplicate in file")).toBeInTheDocument();
    expect(screen.getByText("Already invited")).toBeInTheDocument();
    expect(screen.getByText("Already a member")).toBeInTheDocument();
  });

  it("removing a row excludes it from the send count and the submitted batch", async () => {
    h.api.parseInviteImport.mockResolvedValue({
      emails: ["keep@example.com", "drop@example.com"],
      ambiguousColumns: null,
      totalRowsSeen: 2,
      truncated: false,
    });
    h.api.createInvitesBatch.mockResolvedValue({
      batchId: "b1",
      total: 1,
      invited: ["keep@example.com"],
      resentExistingInvite: [],
      skippedExistingMember: [],
      skippedDuplicateInBatch: [],
      failed: [],
    });
    const { user } = renderDialog();
    await pickFile(user, "irrelevant");

    await screen.findByText("drop@example.com");
    const removeButtons = screen.getAllByText("Remove");
    const dropRemoveButton = removeButtons[1];
    expect(dropRemoveButton).toBeDefined();
    await user.click(dropRemoveButton!); // removes drop@example.com (second row)

    expect(screen.queryByText("drop@example.com")).toBeNull();
    await user.click(screen.getByRole("button", { name: /Send invitations/ }));

    await waitFor(() =>
      expect(h.api.createInvitesBatch).toHaveBeenCalledWith(
        expect.objectContaining({ emails: ["keep@example.com"], role: "member" }),
      ),
    );
  });

  it("offers the Admin role to any admin (not only the Owner) and sends it with the batch", async () => {
    h.api.parseInviteImport.mockResolvedValue({
      emails: ["boss@example.com"],
      ambiguousColumns: null,
      totalRowsSeen: 1,
      truncated: false,
    });
    h.api.createInvitesBatch.mockResolvedValue({
      batchId: "b3",
      total: 1,
      invited: ["boss@example.com"],
      resentExistingInvite: [],
      skippedExistingMember: [],
      skippedDuplicateInBatch: [],
      failed: [],
    });
    const { user } = renderDialog();
    await pickFile(user, "irrelevant");
    await screen.findByText("boss@example.com");

    const adminOption = screen.getByRole("option", { name: "Admin" }) as HTMLOptionElement;
    expect(adminOption.disabled).toBe(false);
    await user.selectOptions(document.getElementById("import-role") as HTMLSelectElement, "org_admin");
    await user.click(screen.getByRole("button", { name: /Send invitations/ }));

    await waitFor(() =>
      expect(h.api.createInvitesBatch).toHaveBeenCalledWith(
        expect.objectContaining({ emails: ["boss@example.com"], role: "org_admin" }),
      ),
    );
  });

  it("a partial failure is shown as partial, not success", async () => {
    h.api.parseInviteImport.mockResolvedValue({
      emails: ["ok@example.com", "bad@example.com"],
      ambiguousColumns: null,
      totalRowsSeen: 2,
      truncated: false,
    });
    h.api.createInvitesBatch.mockResolvedValue({
      batchId: "b2",
      total: 2,
      invited: ["ok@example.com"],
      resentExistingInvite: [],
      skippedExistingMember: [],
      skippedDuplicateInBatch: [],
      failed: [{ email: "bad@example.com", reason: "could not process this invite" }],
    });
    const { onSent, user } = renderDialog();
    await pickFile(user, "irrelevant");

    await screen.findByText("ok@example.com");
    await user.click(screen.getByRole("button", { name: /Send invitations/ }));

    expect(await screen.findByText("Invited: 1")).toBeInTheDocument();
    expect(screen.getByText("Failed: 1")).toBeInTheDocument();
    expect(onSent).toHaveBeenCalled();
  });

  it("an ambiguous spreadsheet column asks the user to pick one, then re-parses", async () => {
    h.api.parseInviteImport
      .mockResolvedValueOnce({ emails: [], ambiguousColumns: ["Name", "Email"], totalRowsSeen: 3, truncated: false })
      .mockResolvedValueOnce({ emails: ["picked@example.com"], ambiguousColumns: null, totalRowsSeen: 3, truncated: false });
    const { user } = renderDialog();

    await pickFile(user, "irrelevant", "team.xlsx");

    await screen.findByText(/more than one column/i);
    await user.click(screen.getByRole("button", { name: "Email" }));

    expect(await screen.findByText("picked@example.com")).toBeInTheDocument();
    expect(h.api.parseInviteImport).toHaveBeenLastCalledWith(expect.anything(), "team.xlsx", 1);
  });
});
