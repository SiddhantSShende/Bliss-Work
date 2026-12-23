/**
 * Settings -> Delete my account (MSA-10). The server owns every decision; these tests pin what the person sees and what is
 * sent: a labelled, focus-managed dialog; the blockers explained per reason (and no form while blocked); the second factor
 * only when MFA is enrolled; one error message per failure kind that leaves the dialog open and the credentials cleared;
 * and — only on success — a sign-out to the login screen.
 */
import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { ApiError, type AccountDeletionPreflight } from "@taskboard/shared";

const h = vi.hoisted(() => ({
  api: { accountDeletionPreflight: vi.fn(), deleteAccount: vi.fn() },
  signOut: vi.fn(),
  toastSuccess: vi.fn(),
  toastError: vi.fn(),
}));
vi.mock("../lib/runtime", () => ({ useRuntime: () => ({ api: h.api, config: {}, ws: {} }) }));
vi.mock("../lib/signOut", () => ({ signOut: h.signOut }));
vi.mock("sonner", () => ({ toast: { success: h.toastSuccess, error: h.toastError } }));

import { DeleteAccountSection } from "./DeleteAccountSection";

const PHRASE = "DELETE MY ACCOUNT";
const OK: AccountDeletionPreflight = { canDelete: true, mfaRequired: false, confirmationPhrase: PHRASE, blockers: [] };
const MFA: AccountDeletionPreflight = { ...OK, mfaRequired: true };
const blocked = (reason: AccountDeletionPreflight["blockers"][number]["reason"]): AccountDeletionPreflight => ({
  canDelete: false,
  mfaRequired: false,
  confirmationPhrase: PHRASE,
  blockers: [{ reason, orgId: "org-1", orgName: "Acme" }],
});

function renderSection() {
  render(
    <>
      <MemoryRouter initialEntries={["/app/settings"]}>
        <Routes>
          <Route path="/app/settings" element={<DeleteAccountSection />} />
          <Route path="/login" element={<div>LOGIN SCREEN</div>} />
          <Route path="/app/org" element={<div>ORG SETTINGS</div>} />
        </Routes>
      </MemoryRouter>
    </>,
  );
}

const trigger = () => screen.getByRole("button", { name: "Delete my account" });

async function openDialog(user: ReturnType<typeof userEvent.setup>) {
  await user.click(trigger());
  return screen.findByRole("dialog", { name: "Delete your account?" });
}

async function fill(user: ReturnType<typeof userEvent.setup>, opts: { password?: string; code?: string; phrase?: string } = {}) {
  await user.type(await screen.findByLabelText("Your password"), opts.password ?? "pw-123");
  if (opts.code) await user.type(screen.getByLabelText(/Authentication code|Backup code/), opts.code);
  await user.type(screen.getByLabelText(/To confirm, type/), opts.phrase ?? PHRASE);
}

const submit = () => screen.getByRole("button", { name: "Delete my account permanently" });

beforeEach(() => {
  h.api.accountDeletionPreflight.mockReset().mockResolvedValue(OK);
  h.api.deleteAccount.mockReset().mockResolvedValue(undefined);
  h.signOut.mockReset().mockResolvedValue(undefined);
  h.toastSuccess.mockReset();
  h.toastError.mockReset();
});

describe("DeleteAccountSection", () => {
  it("is a labelled dialog that checks first, then puts focus in the password field", async () => {
    const user = userEvent.setup();
    renderSection();
    const dialog = await openDialog(user);
    expect(dialog).toHaveAttribute("aria-modal", "true");
    const pw = await screen.findByLabelText("Your password");
    expect(pw).toHaveAttribute("type", "password");
    expect(pw).toHaveAttribute("autocomplete", "current-password");
    await waitFor(() => expect(pw).toHaveFocus());
    expect(screen.getByLabelText(`To confirm, type ${PHRASE}`)).toBeInTheDocument();
    expect(screen.queryByLabelText("Authentication code")).toBeNull(); // no MFA, no code field
  });

  it("explains what is kept, and says plainly that desktop activity is NOT erased (no link to a page that does not exist)", async () => {
    const user = userEvent.setup();
    renderSection();
    await openDialog(user);
    expect(await screen.findByText(/shown as “Deleted user”/)).toBeInTheDocument();
    expect(screen.getByText(/Desktop activity that your workspace recorded in the Windows app is not erased/)).toBeInTheDocument();
    expect(screen.queryByRole("link", { name: /Activity & privacy/ })).toBeNull();
  });

  it("keeps the delete button disabled until the password and the exact phrase are in", async () => {
    const user = userEvent.setup();
    renderSection();
    await openDialog(user);
    await user.type(await screen.findByLabelText("Your password"), "pw-123");
    expect(submit()).toBeDisabled();
    await user.type(screen.getByLabelText(/To confirm, type/), "delete my acc");
    expect(submit()).toBeDisabled();
    await user.type(screen.getByLabelText(/To confirm, type/), "ount");
    expect(submit()).toBeEnabled(); // case and spacing are forgiven, as on the server
  });

  it("sends password + phrase, then signs out and goes to the login screen on success", async () => {
    const user = userEvent.setup();
    renderSection();
    await openDialog(user);
    await fill(user);
    await user.click(submit());

    await waitFor(() => expect(screen.getByText("LOGIN SCREEN")).toBeInTheDocument());
    expect(h.api.deleteAccount).toHaveBeenCalledOnce();
    expect(h.api.deleteAccount).toHaveBeenCalledWith({ password: "pw-123", confirmation: PHRASE });
    expect(h.signOut).toHaveBeenCalledOnce();
    expect(h.toastSuccess).toHaveBeenCalledWith("Your account has been deleted.");
  });

  it("asks for an authentication code only when MFA is enrolled, and can send a backup code instead", async () => {
    h.api.accountDeletionPreflight.mockResolvedValue(MFA);
    const user = userEvent.setup();
    renderSection();
    await openDialog(user);
    await fill(user, { code: "123456" });
    await user.click(submit());
    await waitFor(() => expect(h.api.deleteAccount).toHaveBeenCalledWith({ password: "pw-123", totpCode: "123456", confirmation: PHRASE }));
  });

  it("sends a backup code when the person switches to one", async () => {
    h.api.accountDeletionPreflight.mockResolvedValue(MFA);
    const user = userEvent.setup();
    renderSection();
    await openDialog(user);
    await user.click(await screen.findByRole("button", { name: "Use a backup code instead" }));
    await fill(user, { code: "abcde-fghij" });
    await user.click(submit());
    await waitFor(() =>
      expect(h.api.deleteAccount).toHaveBeenCalledWith({ password: "pw-123", backupCode: "abcde-fghij", confirmation: PHRASE }),
    );
  });

  it.each([
    ["owner_transfer_required", /own “Acme”.*Transfer ownership/],
    ["last_admin", /only admin of “Acme”/],
    ["sole_member", /only member of “Acme”.*Delete that workspace first/],
    ["workspace_deletion_pending", /“Acme” is already scheduled for deletion/],
  ] as const)("when blocked by %s it says why, offers the way forward, and shows no form", async (reason, message) => {
    h.api.accountDeletionPreflight.mockResolvedValue(blocked(reason));
    const user = userEvent.setup();
    renderSection();
    await openDialog(user);
    expect(await screen.findByRole("alert")).toHaveTextContent("You cannot delete your account yet");
    expect(screen.getByText(message)).toBeInTheDocument();
    expect(screen.queryByLabelText("Your password")).toBeNull();
    expect(screen.queryByRole("button", { name: "Delete my account permanently" })).toBeNull();
    await user.click(screen.getByRole("button", { name: "Open organization settings" }));
    expect(await screen.findByText("ORG SETTINGS")).toBeInTheDocument();
    expect(h.api.deleteAccount).not.toHaveBeenCalled();
  });

  it("switches to the blocked view when the server answers 409 at submit time", async () => {
    h.api.deleteAccount.mockRejectedValue(
      new ApiError(409, "blocked", {
        domainCode: "ACCOUNT_DELETION_BLOCKED",
        details: { reason: "owner_transfer_required", blockers: [{ reason: "owner_transfer_required", orgId: "org-1", orgName: "Acme" }] },
      }),
    );
    const user = userEvent.setup();
    renderSection();
    await openDialog(user);
    await fill(user);
    await user.click(submit());
    expect(await screen.findByText(/own “Acme”.*Transfer ownership/)).toBeInTheDocument();
    expect(h.signOut).not.toHaveBeenCalled();
  });

  it.each([
    ["a wrong password (401)", new ApiError(401, "current password is incorrect"), "That password is not correct."],
    ["a lockout (429)", new ApiError(429, "locked"), "Too many attempts. Wait a few minutes and try again."],
    [
      "a mistyped phrase (400)",
      new ApiError(400, "type DELETE MY ACCOUNT exactly", { domainCode: "ACCOUNT_DELETION_CONFIRMATION" }),
      "Type the confirmation phrase exactly as shown.",
    ],
    ["anything else (500)", new ApiError(500, "boom"), "Your account could not be deleted. Nothing was changed. Try again, or contact support."],
  ])("on %s it shows one announced message, keeps the dialog open, clears the password, and does not sign out", async (_name, error, text) => {
    h.api.deleteAccount.mockRejectedValue(error);
    const user = userEvent.setup();
    renderSection();
    await openDialog(user);
    await fill(user);
    await user.click(submit());

    expect(await screen.findByRole("alert")).toHaveTextContent(text);
    expect(screen.getByLabelText("Your password")).toHaveValue("");
    expect(screen.getByRole("dialog")).toBeInTheDocument();
    expect(h.signOut).not.toHaveBeenCalled();
    expect(screen.queryByText("LOGIN SCREEN")).toBeNull();
  });

  it("names the password OR the code when MFA is enrolled and the credentials are refused", async () => {
    h.api.accountDeletionPreflight.mockResolvedValue(MFA);
    h.api.deleteAccount.mockRejectedValue(new ApiError(401, "re-authentication failed"));
    const user = userEvent.setup();
    renderSection();
    await openDialog(user);
    await fill(user, { code: "000000" });
    await user.click(submit());
    expect(await screen.findByRole("alert")).toHaveTextContent("The password or code is not correct.");
  });

  it("reports a failed check and lets the person retry it", async () => {
    h.api.accountDeletionPreflight.mockRejectedValueOnce(new ApiError(503, "down")).mockResolvedValueOnce(OK);
    const user = userEvent.setup();
    renderSection();
    await openDialog(user);
    expect(await screen.findByRole("alert")).toHaveTextContent("We could not check your account.");
    await user.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByLabelText("Your password")).toBeInTheDocument();
  });

  it("closes on Escape, hands focus back to the button, and forgets what was typed", async () => {
    const user = userEvent.setup();
    renderSection();
    await openDialog(user);
    await user.type(await screen.findByLabelText("Your password"), "secret-pw");
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(trigger()).toHaveFocus();
    await user.click(trigger());
    expect(await screen.findByLabelText("Your password")).toHaveValue("");
    expect(h.api.deleteAccount).not.toHaveBeenCalled();
  });
});
