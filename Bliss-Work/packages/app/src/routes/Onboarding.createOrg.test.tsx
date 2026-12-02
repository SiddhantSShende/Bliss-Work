/**
 * Onboarding through the REAL ApiClient (only `fetch` is stubbed), so the shape
 * the server sends is what gets parsed — Onboarding.mfa.test.tsx mocks
 * `api.createOrg` itself and therefore could never see a response the client
 * refuses to parse.
 *
 * Regression: an existing identity with MFA enrolled in another workspace
 * creates a new one. auth-svc creates the org and answers 201 with an
 * MfaPendingDTO. The client used to parse that as a bare SessionDTO, threw
 * "invalid response from server" (502, local), and the UI reported a failed
 * creation for a workspace that existed.
 *
 * Also pins how each rejection is explained: only a CAPTCHA rejection is
 * called a security-check failure.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter, Route, Routes, useLocation } from "react-router-dom";
import { ApiClient } from "@taskboard/shared";

const h = vi.hoisted(() => ({ toastError: vi.fn(), broadcast: vi.fn(), api: null as unknown }));
vi.mock("../lib/runtime", () => ({ useRuntime: () => ({ api: h.api, config: {} }) }));
vi.mock("../lib/authChannel", () => ({ broadcastSession: h.broadcast }));
vi.mock("sonner", () => ({ toast: { error: h.toastError, success: vi.fn() } }));

import { Onboarding } from "./Onboarding";
import { useSession } from "../store/session";

const UUID_U = "11111111-1111-4111-8111-111111111111";
const UUID_O = "22222222-2222-4222-8222-222222222222";
const SESSION = {
  accessToken: "token",
  expiresIn: 900,
  user: { id: UUID_U, orgId: UUID_O, username: "sam", displayName: "Sam", email: "sam@example.com", roles: ["org_admin"] },
};
const PENDING = { mfaRequired: true, pendingToken: "pend-1", methods: ["totp"], enrollmentRequired: false };
const CAPTCHA = { captchaId: "cap-1", captchaImage: "data:image/png;base64,AAAA", expiresIn: 300 };

const json = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
const err = (status: number, code: string, message: string, details?: unknown) =>
  json(status, { error: { code, message, requestId: "req-1", ...(details ? { details } : {}) } });

/** captcha GETs succeed; the POST /auth/orgs answer is the one under test. */
function serverAnswers(orgs: () => Response) {
  const fetchStub = vi.fn(async (url: string) => (String(url).includes("/auth/captcha") ? json(200, CAPTCHA) : orgs()));
  vi.stubGlobal("fetch", fetchStub);
  return fetchStub;
}

function Challenge() {
  const state = useLocation().state as { pendingToken?: string } | null;
  return <div>challenge:{state?.pendingToken}</div>;
}

async function submit() {
  const user = userEvent.setup();
  render(
    <MemoryRouter initialEntries={["/onboarding"]}>
      <Routes>
        <Route path="/onboarding" element={<Onboarding />} />
        <Route path="/mfa-challenge" element={<Challenge />} />
        <Route path="/app" element={<div>signed in</div>} />
      </Routes>
    </MemoryRouter>,
  );
  await user.type(screen.getByPlaceholderText("Acme Inc."), "Acme");
  await user.type(screen.getByPlaceholderText("Ada Lovelace"), "Sam");
  await user.type(screen.getByPlaceholderText("you@acme.com"), "sam@example.com");
  await user.type(screen.getByPlaceholderText("••••••••"), "correct-horse-9!");
  await user.type(await screen.findByLabelText("CAPTCHA answer"), "AbCdEf");
  await user.click(screen.getByRole("button", { name: "Create organization" }));
}

beforeEach(() => {
  h.api = new ApiClient({ authBase: "http://auth.test", getToken: async () => null } as never);
  h.toastError.mockReset();
  h.broadcast.mockReset();
  useSession.setState({ user: null, accessToken: null } as never);
});
afterEach(() => vi.unstubAllGlobals());

describe("Onboarding → real ApiClient → POST /auth/orgs", () => {
  it("hands an MFA-enrolled identity's 201 challenge to /mfa-challenge instead of reporting a failure", async () => {
    const fetchStub = serverAnswers(() => json(201, PENDING));

    await submit();

    expect(await screen.findByText("challenge:pend-1")).toBeInTheDocument();
    expect(h.toastError).not.toHaveBeenCalled();
    expect(useSession.getState().accessToken).toBeNull();
    const post = fetchStub.mock.calls.find(([u]) => String(u).endsWith("/auth/orgs"));
    expect(post).toBeDefined();
  });

  it("signs a plain 201 session in and lands on /app", async () => {
    serverAnswers(() => json(201, SESSION));

    await submit();

    expect(await screen.findByText("signed in")).toBeInTheDocument();
    expect(h.toastError).not.toHaveBeenCalled();
  });

  it("calls a CAPTCHA_INVALID 400 an incorrect security check, and fetches a fresh challenge", async () => {
    const fetchStub = serverAnswers(() => err(400, "CAPTCHA_INVALID", "invalid or expired captcha"));

    await submit();

    await vi.waitFor(() => expect(h.toastError).toHaveBeenCalledWith("Incorrect security check", { description: "Please try again." }));
    // initial challenge + the replacement fetched after the failure
    expect(fetchStub.mock.calls.filter(([u]) => String(u).includes("/auth/captcha")).length).toBe(2);
  });

  it("does NOT call an unrelated 400 a security-check failure", async () => {
    serverAnswers(() => err(400, "bad_request", "invalid request"));

    await submit();

    await vi.waitFor(() => expect(h.toastError).toHaveBeenCalledWith("Could not create organization", { description: "invalid request" }));
  });

  it("shows the server's per-field validation messages on a 422", async () => {
    serverAnswers(() =>
      err(422, "validation_error", "request validation failed", {
        fields: [
          { type: "value_error", loc: ["body", "email"], msg: "value is not a valid email address" },
          { type: "value_error", loc: ["body", "orgName"], msg: "Value error, must not contain control characters" },
        ],
      }),
    );

    await submit();

    await vi.waitFor(() =>
      expect(h.toastError).toHaveBeenCalledWith("Please check your details", {
        description: "Email: value is not a valid email address\nOrganization name: must not contain control characters",
      }),
    );
  });

  it("explains a 409 name conflict", async () => {
    serverAnswers(() => err(409, "conflict", "organization name is unavailable; try another name"));

    await submit();

    await vi.waitFor(() =>
      expect(h.toastError).toHaveBeenCalledWith("That organization name is unavailable. Try another.", undefined),
    );
  });
});
