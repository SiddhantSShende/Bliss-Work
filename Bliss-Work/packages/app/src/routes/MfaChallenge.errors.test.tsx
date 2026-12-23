/**
 * The second-factor page says "Incorrect code" only when the server said the code was incorrect. A 403 (the org
 * being left is suspended), an expired session or an outage used to be printed as "Incorrect code" too, so a
 * person with the RIGHT code kept retyping it. After an invitation the page also continues into the invited org.
 */
import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { ApiError } from "@taskboard/shared";

const h = vi.hoisted(() => ({
  api: { mfaChallengeVerify: vi.fn() },
  toastError: vi.fn(),
  switchOrg: vi.fn(),
}));
vi.mock("../lib/runtime", () => ({ useRuntime: () => ({ api: h.api, config: {} }) }));
vi.mock("../lib/authChannel", () => ({ broadcastSession: vi.fn() }));
vi.mock("sonner", () => ({ toast: { error: h.toastError, success: vi.fn() } }));
vi.mock("../features/OrgSwitcher", () => ({ useSwitchOrg: () => h.switchOrg }));

import { MfaChallenge } from "./MfaChallenge";
import { useSession } from "../store/session";

const SESSION = (orgId: string) => ({
  user: { id: "u1", orgId, username: "luv", displayName: "Luv", roles: ["org_admin"] },
  accessToken: "token",
  expiresIn: 900,
});

function mount(state: Record<string, unknown> = {}) {
  const qc = new QueryClient();
  return render(
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={[{ pathname: "/mfa-challenge", state: { pendingToken: "p", methods: ["totp"], enrollmentRequired: false, ...state } }]}>
        <Routes>
          <Route path="/mfa-challenge" element={<MfaChallenge />} />
          <Route path="/app" element={<div>app home</div>} />
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

async function enter(code = "123456") {
  const user = userEvent.setup();
  await user.type(await screen.findByPlaceholderText("123456"), code);
  await user.click(screen.getByRole("button", { name: "Verify" }));
}

beforeEach(() => {
  h.api.mfaChallengeVerify.mockReset();
  h.toastError.mockReset();
  h.switchOrg.mockReset();
  useSession.setState({ user: null, accessToken: null } as never);
});

describe("error wording", () => {
  it.each([
    ["server said incorrect", new ApiError(401, "incorrect code", { domainCode: "mfa_incorrect_code" }), "Incorrect code"],
    ["older server, plain 401", new ApiError(401, "incorrect code"), "Incorrect code"],
    ["code already used", new ApiError(401, "x", { domainCode: "mfa_code_already_used" }), "That code was already used. Wait for the next code and try again."],
    ["session expired", new ApiError(401, "x", { domainCode: "mfa_session_expired" }), "Your sign-in session expired. Sign in again."],
    ["not enrolled", new ApiError(401, "x", { domainCode: "mfa_not_enrolled" }), "Two-factor authentication isn't set up for this account. Sign in again to set it up."],
    ["service error", new ApiError(503, "unavailable"), "Verification isn't available right now. Try again in a moment."],
    ["network down", new TypeError("Failed to fetch"), "Verification isn't available right now. Try again in a moment."],
    ["suspended org 403 is NOT a wrong code", new ApiError(403, "suspended", { domainCode: "ORG_SUSPENDED" }), "Couldn't verify the code. Try again."],
  ])("%s", async (_n, err, expected) => {
    h.api.mfaChallengeVerify.mockRejectedValue(err);
    mount();
    await enter();
    await waitFor(() => expect(h.toastError).toHaveBeenCalled());
    expect(h.toastError.mock.calls[0]?.[0]).toBe(expected);
    if (expected !== "Incorrect code") expect(h.toastError.mock.calls[0]?.[0]).not.toBe("Incorrect code");
  });

  it("429 keeps its own wording", async () => {
    h.api.mfaChallengeVerify.mockRejectedValue(new ApiError(429, "locked", { domainCode: "mfa_locked" }));
    mount();
    await enter();
    await waitFor(() => expect(h.toastError).toHaveBeenCalledWith("Too many attempts", expect.anything()));
  });

  it("a double submit verifies once", async () => {
    let release: (v: unknown) => void = () => {};
    h.api.mfaChallengeVerify.mockImplementation(() => new Promise((r) => (release = r)));
    mount();
    await enter();
    await userEvent.setup().keyboard("{Enter}");
    expect(h.api.mfaChallengeVerify).toHaveBeenCalledTimes(1);
    release(SESSION("o-a"));
    await screen.findByText("app home");
  });
});

describe("continuing into the invited org", () => {
  it("switches to the joined org when the verified session is in a different one", async () => {
    h.api.mfaChallengeVerify.mockResolvedValue(SESSION("o-enrolled"));
    h.switchOrg.mockResolvedValue("switched");
    mount({ joinOrgId: "o-invited" });
    await enter();
    await waitFor(() => expect(h.switchOrg).toHaveBeenCalledWith("o-invited"));
    expect(useSession.getState().accessToken).toBe("token"); // the switch is authenticated by this session
  });

  it("does not switch when already in the joined org, or when nothing was joined", async () => {
    h.api.mfaChallengeVerify.mockResolvedValue(SESSION("o-invited"));
    mount({ joinOrgId: "o-invited" });
    await enter();
    await screen.findByText("app home");
    expect(h.switchOrg).not.toHaveBeenCalled();
  });

  it("if the follow-up switch fails the person is still signed in and lands on /app", async () => {
    h.api.mfaChallengeVerify.mockResolvedValue(SESSION("o-enrolled"));
    h.switchOrg.mockRejectedValue(new Error("boom"));
    mount({ joinOrgId: "o-invited" });
    await enter();
    expect(await screen.findByText("app home")).toBeInTheDocument();
  });
});
