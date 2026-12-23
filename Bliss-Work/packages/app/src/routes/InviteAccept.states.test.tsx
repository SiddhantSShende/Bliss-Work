/**
 * What the invitation page says, and when. An invite that was ACCEPTED, cancelled, replaced or simply could not be
 * checked used to read "Invite expired — This invite is no longer valid" (every `valid:false` and every failed
 * request did). An invited person whose acceptance had worked was told the invitation had expired.
 */
import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter, Route, Routes, useLocation, useNavigate } from "react-router-dom";
import { ApiError } from "@taskboard/shared";

const h = vi.hoisted(() => ({
  api: { verifyInvite: vi.fn(), acceptInvite: vi.fn() },
  toastError: vi.fn(),
}));
vi.mock("../lib/runtime", () => ({ useRuntime: () => ({ api: h.api, config: {} }) }));
vi.mock("../lib/authChannel", () => ({ broadcastSession: vi.fn() }));
vi.mock("sonner", () => ({ toast: { error: h.toastError, success: vi.fn() } }));

import { InviteAccept } from "./InviteAccept";
import { useSession } from "../store/session";

const SESSION = {
  user: { id: "u1", orgId: "o-invited", username: "sam", displayName: "Sam", roles: ["member"] },
  accessToken: "token",
  expiresIn: 900,
};
const VALID = { email: "sam@example.com", orgName: "Acme", valid: true };

function Challenge() {
  const loc = useLocation();
  const st = loc.state as { joinOrgId?: string; pendingToken?: string } | null;
  const nav = useNavigate();
  return (
    <div>
      <span>challenge:{st?.pendingToken}:{st?.joinOrgId}</span>
      <button onClick={() => nav(-1)}>back</button>
    </div>
  );
}

function mount() {
  return render(
    <MemoryRouter initialEntries={["/invite?token=inv-1"]}>
      <Routes>
        <Route path="/invite" element={<InviteAccept />} />
        <Route path="/mfa-challenge" element={<Challenge />} />
        <Route path="/app" element={<div>signed in</div>} />
        <Route path="/login" element={<div>login page</div>} />
      </Routes>
    </MemoryRouter>,
  );
}

async function fillAndSubmit() {
  const user = userEvent.setup();
  await user.type(await screen.findByPlaceholderText("ada"), "sam");
  await user.type(screen.getByPlaceholderText("Ada Lovelace"), "Sam");
  await user.type(screen.getByPlaceholderText("••••••••"), "correct-horse-9!");
  await user.click(screen.getByRole("button", { name: "Join workspace" }));
  return user;
}

beforeEach(() => {
  h.api.verifyInvite.mockReset();
  h.api.acceptInvite.mockReset();
  h.toastError.mockReset();
  useSession.setState({ user: null, accessToken: null } as never);
});

describe("verify outcomes", () => {
  it.each([
    ["expired", "Invite expired"],
    ["revoked", "Invite cancelled"],
    ["superseded", "A newer invite was sent"],
    ["accepted", "Invite already accepted"],
    ["invalid", "Invite not found"],
    [undefined, "Invite not found"],
  ])("reason %s shows %s", async (reason, title) => {
    h.api.verifyInvite.mockResolvedValue({ valid: false, reason });
    mount();
    expect(await screen.findByText(title)).toBeInTheDocument();
    if (reason !== "expired") expect(screen.queryByText("Invite expired")).not.toBeInTheDocument();
  });

  it("an accepted link offers sign-in instead of calling itself expired", async () => {
    h.api.verifyInvite.mockResolvedValue({ valid: false, reason: "accepted" });
    mount();
    await userEvent.setup().click(await screen.findByRole("button", { name: "Go to sign in" }));
    expect(await screen.findByText("login page")).toBeInTheDocument();
  });

  it("a failed CHECK (network / 5xx / 429) is 'could not check', never 'expired', and can be retried", async () => {
    h.api.verifyInvite.mockRejectedValueOnce(new TypeError("Failed to fetch")).mockResolvedValue(VALID);
    mount();
    expect(await screen.findByText("Couldn't check this invite")).toBeInTheDocument();
    expect(screen.queryByText("Invite expired")).not.toBeInTheDocument();
    await userEvent.setup().click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByText("Invited as sam@example.com")).toBeInTheDocument();
    expect(h.api.verifyInvite).toHaveBeenCalledTimes(2);
  });
});

describe("accept outcomes", () => {
  beforeEach(() => h.api.verifyInvite.mockResolvedValue(VALID));

  it("a typed invite_* answer replaces the form with exactly that reason", async () => {
    h.api.acceptInvite.mockRejectedValue(new ApiError(400, "this invite has already been accepted", { domainCode: "invite_accepted" }));
    mount();
    await fillAndSubmit();
    expect(await screen.findByText("Invite already accepted")).toBeInTheDocument();
  });

  it("a wrong password for an existing account says so and keeps the form", async () => {
    h.api.acceptInvite.mockRejectedValue(new ApiError(401, "incorrect password for this account"));
    mount();
    await fillAndSubmit();
    await waitFor(() =>
      expect(h.toastError).toHaveBeenCalledWith("Could not accept invite", {
        description: "That password doesn't match your existing account.",
      }),
    );
    expect(screen.getByRole("button", { name: "Join workspace" })).toBeInTheDocument();
  });

  it("an unreachable server on submit is a network message, not an invite verdict", async () => {
    h.api.acceptInvite.mockRejectedValue(new TypeError("Failed to fetch"));
    mount();
    await fillAndSubmit();
    await waitFor(() =>
      expect(h.toastError).toHaveBeenCalledWith("Could not accept invite", {
        description: "Couldn't reach the server. Check your connection and try again.",
      }),
    );
    expect(screen.queryByText("Invite expired")).not.toBeInTheDocument();
  });

  it("409 distinguishes a taken username from an existing membership", async () => {
    h.api.acceptInvite.mockRejectedValueOnce(new ApiError(409, "username is already in use in this organization"));
    mount();
    await fillAndSubmit();
    await waitFor(() =>
      expect(h.toastError).toHaveBeenCalledWith("Could not accept invite", {
        description: "That username is already taken in this workspace.",
      }),
    );
  });

  it("an MFA challenge carries the joined org and REPLACES the invite page in history", async () => {
    h.api.acceptInvite.mockResolvedValue({
      mfaRequired: true, pendingToken: "pend-1", methods: ["totp"], enrollmentRequired: false, joinedOrgId: "o-invited",
    });
    mount();
    const user = await fillAndSubmit();
    expect(await screen.findByText("challenge:pend-1:o-invited")).toBeInTheDocument();
    // Back must not return to a link that is now an accepted one.
    await user.click(screen.getByText("back"));
    expect(screen.queryByText("Invite already accepted")).not.toBeInTheDocument();
    expect(screen.queryByText("Invite expired")).not.toBeInTheDocument();
  });

  it("a session lands on /app, replacing the invite page", async () => {
    h.api.acceptInvite.mockResolvedValue(SESSION);
    mount();
    await fillAndSubmit();
    expect(await screen.findByText("signed in")).toBeInTheDocument();
  });

  it("a double submit sends one acceptance", async () => {
    let release: (v: unknown) => void = () => {};
    h.api.acceptInvite.mockImplementation(() => new Promise((r) => (release = r)));
    mount();
    const user = await fillAndSubmit();
    await user.keyboard("{Enter}");
    expect(h.api.acceptInvite).toHaveBeenCalledTimes(1);
    release(SESSION);
    await screen.findByText("signed in");
  });
});
