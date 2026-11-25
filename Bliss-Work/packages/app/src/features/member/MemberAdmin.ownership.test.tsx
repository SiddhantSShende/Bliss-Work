/**
 * Role-governance UI: nobody edits their own role from the member page, the
 * Owner's only way out is a confirmed ownership transfer, and nobody is offered
 * controls over the Owner. Everyone else — admins included — is fully manageable
 * by any admin, Owner or not. (The server enforces all of it; these pin that the
 * UI never invites a request the server must refuse, and never hides one it allows.)
 */
import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { ApiError, type MemberDTO } from "@taskboard/shared";

const h = vi.hoisted(() => ({
  api: {
    listMembers: vi.fn(),
    transferOwnership: vi.fn(),
    listMemberSessions: vi.fn(),
    changeMemberRole: vi.fn(),
    deactivateMember: vi.fn(),
    reactivateMember: vi.fn(),
    removeMember: vi.fn(),
  },
  toast: { success: vi.fn(), error: vi.fn(), info: vi.fn() },
}));
vi.mock("../../lib/runtime", () => ({ useRuntime: () => ({ api: h.api, config: {} }) }));
vi.mock("sonner", () => ({ toast: h.toast }));

import { MemberAdmin } from "./MemberAdmin";

const person = (id: string, over: Partial<MemberDTO> = {}): MemberDTO => ({
  id,
  username: id,
  displayName: `Name ${id}`,
  email: `${id}@example.com`,
  roles: ["member"],
  status: "active",
  emailVerified: true,
  createdAt: "2026-01-01T00:00:00.000Z",
  removedAt: null,
  avatarUrl: null,
  isOwner: false,
  mfaEnrolled: true,
  ...over,
});
const OWNER = person("owner", { roles: ["org_admin"], isOwner: true });
const ADMIN = person("admin", { roles: ["org_admin"] });
const MEMBER = person("member");
const SUSPENDED = person("suspended", { status: "suspended" });
const NO_MFA = person("nomfa", { mfaEnrolled: false });

function mount(member: MemberDTO, isSelf: boolean) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={qc}>
      <MemberAdmin member={member} isSelf={isSelf} onChanged={vi.fn()} />
    </QueryClientProvider>,
  );
  return { user: userEvent.setup() };
}

beforeEach(() => {
  Object.values(h.api).forEach((f) => f.mockReset());
  Object.values(h.toast).forEach((f) => f.mockReset());
  h.api.listMembers.mockResolvedValue([OWNER, ADMIN, MEMBER, SUSPENDED, NO_MFA]);
  h.api.listMemberSessions.mockResolvedValue([]);
});

describe("self", () => {
  it("an admin on their own page gets the explanation and no role control", () => {
    mount(ADMIN, true);
    expect(screen.getByText(/cannot modify or reduce their own organizational privileges/i)).toBeInTheDocument();
    // Points at ANY other admin (or the Owner), not at the Owner alone.
    expect(screen.getByText(/ask another administrator or the organization owner/i)).toBeInTheDocument();
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("the owner is offered a transfer, not a role change", () => {
    mount(OWNER, true);
    expect(screen.getByRole("button", { name: /transfer ownership/i })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /demote|make admin|suspend|remove/i })).toBeNull();
  });
});

describe("another admin looking at the owner", () => {
  it("offers no role, suspend or remove control", async () => {
    mount(OWNER, false);
    expect(screen.getByText(/can only change when they transfer ownership/i)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /demote|make admin|suspend|remove|reactivate/i })).toBeNull();
  });
});

/** Every non-Owner member is managed identically by any admin. */
const OWNER_ONLY_NOTICE = /only the organization owner can (demote|reactivate|grant)/i;

describe("ordinary members", () => {
  it("an admin can promote, suspend and remove a member, with no owner-only notice", () => {
    mount(MEMBER, false);
    expect(screen.getByRole("button", { name: /make admin/i })).toBeEnabled();
    expect(screen.getByRole("button", { name: /suspend/i })).toBeEnabled();
    expect(screen.getByRole("button", { name: /remove/i })).toBeEnabled();
    expect(screen.queryByText(OWNER_ONLY_NOTICE)).toBeNull();
  });

  it("promoting sends the org_admin role", async () => {
    h.api.changeMemberRole.mockResolvedValue({ ...MEMBER, roles: ["org_admin"] });
    const { user } = mount(MEMBER, false);
    await user.click(screen.getByRole("button", { name: /make admin/i }));
    await waitFor(() => expect(h.api.changeMemberRole).toHaveBeenCalledWith("member", "org_admin"));
  });
});

describe("admin versus admin", () => {
  it("any admin can demote, suspend and remove another admin, with no owner-only notice", () => {
    mount(ADMIN, false);
    expect(screen.getByRole("button", { name: /demote/i })).toBeEnabled();
    expect(screen.getByRole("button", { name: /suspend/i })).toBeEnabled();
    expect(screen.getByRole("button", { name: /remove/i })).toBeEnabled();
    expect(screen.queryByText(OWNER_ONLY_NOTICE)).toBeNull();
  });

  it("demoting an admin sends the member role", async () => {
    h.api.changeMemberRole.mockResolvedValue({ ...ADMIN, roles: ["member"] });
    const { user } = mount(ADMIN, false);
    await user.click(screen.getByRole("button", { name: /demote/i }));
    await waitFor(() => expect(h.api.changeMemberRole).toHaveBeenCalledWith("admin", "member"));
  });

  it("can reactivate a suspended admin and also remove them", async () => {
    const sa = person("sa", { roles: ["org_admin"], status: "suspended" });
    h.api.reactivateMember.mockResolvedValue({ ...sa, status: "active" });
    const { user } = mount(sa, false);
    expect(screen.getByRole("button", { name: /remove/i })).toBeEnabled();
    await user.click(screen.getByRole("button", { name: /reactivate/i }));
    await waitFor(() => expect(h.api.reactivateMember).toHaveBeenCalledWith("sa"));
    expect(screen.queryByText(OWNER_ONLY_NOTICE)).toBeNull();
  });

  it("a suspended admin cannot be role-changed until reactivated", () => {
    mount(person("sa", { roles: ["org_admin"], status: "suspended" }), false);
    expect(screen.getByRole("button", { name: /demote/i })).toBeDisabled();
    expect(screen.getByText(/reactivate this member before changing their role/i)).toBeInTheDocument();
  });

  it("warns that the person is an administrator before suspending or removing them", async () => {
    const { user } = mount(ADMIN, false);
    await user.click(screen.getByRole("button", { name: /suspend/i }));
    expect(await screen.findByText(/this person is an administrator/i)).toBeInTheDocument();
  });

  it("does not show the administrator warning for an ordinary member", async () => {
    const { user } = mount(MEMBER, false);
    await user.click(screen.getByRole("button", { name: /suspend/i }));
    await screen.findByText(/signed out everywhere/i);
    expect(screen.queryByText(/this person is an administrator/i)).toBeNull();
  });

  it("suspending and removing an admin each wait for confirmation before calling the server", async () => {
    h.api.deactivateMember.mockResolvedValue({ ...ADMIN, status: "suspended" });
    h.api.removeMember.mockResolvedValue({ ...ADMIN, status: "removed" });
    const { user } = mount(ADMIN, false);

    await user.click(screen.getByRole("button", { name: /suspend/i }));
    await screen.findByText(/this person is an administrator/i);
    expect(h.api.deactivateMember).not.toHaveBeenCalled(); // opening the dialog sends nothing
    const suspendButtons = screen.getAllByRole("button", { name: /^suspend$/i });
    await user.click(suspendButtons[suspendButtons.length - 1]!); // the dialog's confirm
    await waitFor(() => expect(h.api.deactivateMember).toHaveBeenCalledWith("admin"));
    await waitFor(() => expect(screen.queryByText(/this person is an administrator/i)).toBeNull());

    await user.click(screen.getByRole("button", { name: /remove/i }));
    await screen.findByText(/this person is an administrator/i);
    expect(h.api.removeMember).not.toHaveBeenCalled();
    const removeButtons = screen.getAllByRole("button", { name: /^remove$/i });
    await user.click(removeButtons[removeButtons.length - 1]!);
    await waitFor(() => expect(h.api.removeMember).toHaveBeenCalledWith("admin"));
  });
});

describe("transfer dialog", () => {
  async function stepUp(user: ReturnType<typeof userEvent.setup>, pw = "correct horse", code = "123456") {
    await user.type(screen.getByLabelText(/^password$/i), pw);
    await user.type(screen.getByLabelText(/verification code/i), code);
  }

  async function openAndPick(user: ReturnType<typeof userEvent.setup>) {
    await user.click(screen.getByRole("button", { name: /transfer ownership/i }));
    const [successor] = await screen.findAllByRole("combobox");
    return successor!;
  }

  it("lists only active members other than the owner, and cannot continue without a pick", async () => {
    const { user } = mount(OWNER, true);
    const successor = await openAndPick(user);
    const options = Array.from(successor.querySelectorAll("option")).map((o) => o.textContent);
    expect(options.join("|")).toContain("Name admin");
    expect(options.join("|")).toContain("Name member");
    expect(options.join("|")).not.toContain("Name owner");
    expect(options.join("|")).not.toContain("Name suspended");
    expect(screen.getByRole("button", { name: /^continue$/i })).toBeDisabled();
  });

  it("sends nothing until the confirmation step is accepted, then sends the chosen successor and role", async () => {
    h.api.transferOwnership.mockResolvedValue({
      operationId: "op", organizationId: "o", previousOwnerId: "owner", newOwnerId: "admin",
      formerOwnerRole: "org_admin", alreadyApplied: false,
    });
    const { user } = mount(OWNER, true);
    const successor = await openAndPick(user);
    await user.selectOptions(successor, "admin");
    await user.selectOptions(screen.getAllByRole("combobox")[1]!, "org_admin");
    await user.click(screen.getByRole("button", { name: /^continue$/i }));

    expect(screen.getByText(/cannot be reversed without authorization from the new owner/i)).toBeInTheDocument();
    expect(h.api.transferOwnership).not.toHaveBeenCalled();

    // Nothing can be sent until the Owner has supplied their password and a code.
    expect(screen.getByRole("button", { name: /^transfer ownership$/i })).toBeDisabled();
    await stepUp(user);
    await user.click(screen.getByRole("button", { name: /^transfer ownership$/i }));
    await waitFor(() => expect(h.api.transferOwnership).toHaveBeenCalledTimes(1));
    expect(h.api.transferOwnership).toHaveBeenCalledWith({
      successorUserId: "admin",
      formerOwnerRole: "org_admin",
      operationId: expect.stringMatching(/^[0-9a-f-]{36}$/),
      stepUp: { password: "correct horse", totpCode: "123456" },
    });
    await waitFor(() => expect(h.toast.success).toHaveBeenCalled());
    expect(h.toast.info).not.toHaveBeenCalled(); // role kept -> no re-login notice
  });

  it("warns that a sign-in is coming when the owner steps down to member", async () => {
    h.api.transferOwnership.mockResolvedValue({
      operationId: "op", organizationId: "o", previousOwnerId: "owner", newOwnerId: "admin",
      formerOwnerRole: "member", alreadyApplied: false,
    });
    const { user } = mount(OWNER, true);
    await user.selectOptions(await openAndPick(user), "admin");
    await user.click(screen.getByRole("button", { name: /^continue$/i }));
    await stepUp(user);
    await user.click(screen.getByRole("button", { name: /^transfer ownership$/i }));
    await waitFor(() => expect(h.toast.info).toHaveBeenCalled());
  });

  it("returns to the picker when the server rejects the successor", async () => {
    h.api.transferOwnership.mockRejectedValue(
      new ApiError(422, "x", { domainCode: "INVALID_OWNERSHIP_SUCCESSOR" }),
    );
    const { user } = mount(OWNER, true);
    await user.selectOptions(await openAndPick(user), "member");
    await user.click(screen.getByRole("button", { name: /^continue$/i }));
    await stepUp(user);
    await user.click(screen.getByRole("button", { name: /^transfer ownership$/i }));
    await waitFor(() => expect(h.toast.error).toHaveBeenCalled());
    expect(await screen.findByRole("button", { name: /^continue$/i })).toBeInTheDocument();
  });

  it("does not let the owner pick a member who has not turned on two-factor authentication", async () => {
    const { user } = mount(OWNER, true);
    const successor = await openAndPick(user);
    const option = Array.from(successor.querySelectorAll("option")).find((o) => o.value === "nomfa")!;
    expect(option.disabled).toBe(true);
    expect(option.textContent).toMatch(/no two-factor authentication/i);
    expect(screen.getByText(/new owner must have two-factor authentication turned on/i)).toBeInTheDocument();
  });

  it("sends a backup code instead when the owner chooses to", async () => {
    h.api.transferOwnership.mockResolvedValue({
      operationId: "op", organizationId: "o", previousOwnerId: "owner", newOwnerId: "admin",
      formerOwnerRole: "org_admin", alreadyApplied: false,
    });
    const { user } = mount(OWNER, true);
    await user.selectOptions(await openAndPick(user), "admin");
    await user.selectOptions(screen.getAllByRole("combobox")[1]!, "org_admin");
    await user.click(screen.getByRole("button", { name: /^continue$/i }));
    await user.click(screen.getByRole("button", { name: /use a backup code instead/i }));
    await user.type(screen.getByLabelText(/^password$/i), "pw");
    await user.type(screen.getByLabelText(/backup code/i), "ABCD-EFGH");
    await user.click(screen.getByRole("button", { name: /^transfer ownership$/i }));
    await waitFor(() => expect(h.api.transferOwnership).toHaveBeenCalled());
    expect(h.api.transferOwnership.mock.calls[0]![0].stepUp).toEqual({ password: "pw", backupCode: "ABCD-EFGH" });
  });

  it("keeps the owner on the confirm step when the password or code is refused, and clears the spent code", async () => {
    h.api.transferOwnership.mockRejectedValue(new ApiError(401, "re-authentication failed"));
    const { user } = mount(OWNER, true);
    await user.selectOptions(await openAndPick(user), "admin");
    await user.click(screen.getByRole("button", { name: /^continue$/i }));
    await stepUp(user);
    await user.click(screen.getByRole("button", { name: /^transfer ownership$/i }));
    await waitFor(() => expect(h.toast.error).toHaveBeenCalled());
    expect(screen.getByLabelText(/verification code/i)).toHaveValue("");
    expect(screen.getByLabelText(/^password$/i)).toHaveValue("correct horse");
  });

  it("sends the owner back to the picker when the server says the successor has no two-factor authentication", async () => {
    h.api.transferOwnership.mockRejectedValue(new ApiError(422, "x", { domainCode: "SUCCESSOR_MFA_REQUIRED" }));
    const { user } = mount(OWNER, true);
    await user.selectOptions(await openAndPick(user), "admin");
    await user.click(screen.getByRole("button", { name: /^continue$/i }));
    await stepUp(user);
    await user.click(screen.getByRole("button", { name: /^transfer ownership$/i }));
    await waitFor(() => expect(h.toast.error).toHaveBeenCalledWith(expect.stringMatching(/two-factor/i)));
    expect(await screen.findByRole("button", { name: /^continue$/i })).toBeInTheDocument();
  });
});
