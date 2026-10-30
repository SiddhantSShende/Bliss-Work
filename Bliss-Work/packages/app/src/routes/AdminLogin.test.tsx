import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter, Route, Routes } from "react-router-dom";

vi.mock("../lib/runtime", () => ({
  useRuntime: () => ({ config: { authBase: "http://auth.test" } }),
}));

import { AdminLogin } from "./AdminLogin";

const TOKEN_KEY = "blisswork.super_admin_token";

function jsonResponse(status: number, body: unknown) {
  return {
    ok: status >= 200 && status < 300,
    status,
    json: async () => body,
  } as Response;
}

function renderAdminLogin() {
  render(
    <MemoryRouter initialEntries={["/admin/login"]}>
      <Routes>
        <Route path="/admin/login" element={<AdminLogin />} />
        <Route path="/admin/dashboard" element={<div>admin dashboard</div>} />
      </Routes>
    </MemoryRouter>,
  );
}

const emailInput = () => screen.getByLabelText("Email");
const passwordInput = () => screen.getByLabelText("Password");
const loginButton = () => screen.getByRole("button", { name: "Log in" });

async function fillCredentials(user: ReturnType<typeof userEvent.setup>) {
  await user.type(emailInput(), "superadmin@example.com");
  await user.type(passwordInput(), "correct horse battery staple");
}

beforeEach(() => {
  sessionStorage.clear();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("AdminLogin", () => {
  it("renders only the dedicated admin credential form", () => {
    renderAdminLogin();

    expect(
      screen.getByRole("heading", { level: 1, name: "BlissWork Admin Panel" }),
    ).toBeInTheDocument();
    expect(emailInput()).toBeInTheDocument();
    expect(passwordInput()).toBeInTheDocument();
    expect(loginButton()).toBeInTheDocument();

    // None of the general-purpose BlissWork sign-in furniture belongs here.
    expect(screen.queryByText(/create one/i)).not.toBeInTheDocument();
    expect(screen.queryByText(/sign up/i)).not.toBeInTheDocument();
    expect(screen.queryByText(/forgot password/i)).not.toBeInTheDocument();
    expect(screen.queryByText(/security check/i)).not.toBeInTheDocument();
    expect(screen.queryByText(/download/i)).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /language/i })).not.toBeInTheDocument();
  });

  it("renders only the requested email, password, and submit controls", () => {
    renderAdminLogin();

    expect(passwordInput()).toHaveAttribute("type", "password");
    expect(screen.getAllByRole("textbox")).toHaveLength(1);
    expect(screen.getAllByLabelText("Password")).toHaveLength(1);
    // Submit button plus the password field's own show/hide toggle.
    expect(screen.getAllByRole("button")).toHaveLength(2);
  });

  it("shows an inline error and does not navigate on invalid credentials", async () => {
    const fetchMock = vi.fn().mockResolvedValue(
      jsonResponse(401, { error: { code: "unauthorized", message: "invalid credentials" } }),
    );
    vi.stubGlobal("fetch", fetchMock);
    const user = userEvent.setup();
    renderAdminLogin();

    await fillCredentials(user);
    await user.click(loginButton());

    expect(await screen.findByRole("alert")).toHaveTextContent("Invalid email or password.");
    expect(screen.queryByText("admin dashboard")).not.toBeInTheDocument();
    expect(sessionStorage.getItem(TOKEN_KEY)).toBeNull();
    expect(fetchMock).toHaveBeenCalledWith(
      "http://auth.test/auth/super-admin/login",
      expect.objectContaining({
        method: "POST",
        body: JSON.stringify({
          email: "superadmin@example.com",
          password: "correct horse battery staple",
        }),
      }),
    );
  });

  it("stores the real server token and redirects to the admin dashboard on success", async () => {
    const fetchMock = vi.fn().mockResolvedValue(
      jsonResponse(200, {
        accessToken: "signed.jwt.token",
        expiresIn: 3600,
        email: "superadmin@example.com",
      }),
    );
    vi.stubGlobal("fetch", fetchMock);
    const user = userEvent.setup();
    renderAdminLogin();

    await fillCredentials(user);
    await user.click(loginButton());

    expect(await screen.findByText("admin dashboard")).toBeInTheDocument();
    expect(sessionStorage.getItem(TOKEN_KEY)).toBe("signed.jwt.token");
  });

  it("treats a failed token re-check as signed out, not signed in", async () => {
    sessionStorage.setItem(TOKEN_KEY, "stale.token");
    const fetchMock = vi
      .fn()
      .mockResolvedValue(jsonResponse(401, { error: { message: "expired" } }));
    vi.stubGlobal("fetch", fetchMock);
    renderAdminLogin();

    await waitFor(() => expect(fetchMock).toHaveBeenCalled());
    expect(await screen.findByRole("heading", { name: "BlissWork Admin Panel" })).toBeInTheDocument();
    expect(screen.queryByText("admin dashboard")).not.toBeInTheDocument();
  });
});
