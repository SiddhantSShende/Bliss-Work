/**
 * A-14 / WCAG 3.3.1: a failed sign-in is reported in the form itself (role="alert", linked from the inputs with
 * aria-describedby, aria-invalid) — not only in a toast that disappears and that a screen-reader user may never reach.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { ApiError } from "@taskboard/shared";
import { UA } from "../test/userAgents";

const h = vi.hoisted(() => ({ api: { getCaptcha: vi.fn(), login: vi.fn() }, toastError: vi.fn() }));
vi.mock("../lib/runtime", () => ({ useRuntime: () => ({ api: h.api, config: {} }) }));
vi.mock("../lib/authChannel", () => ({ broadcastSession: vi.fn() }));
vi.mock("sonner", () => ({ toast: { error: h.toastError, success: vi.fn() } }));

import { Login } from "./Login";

beforeEach(() => {
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue(UA.macBrowser); // no CAPTCHA: keeps the case focused
  h.api.login.mockReset().mockRejectedValue(new ApiError(401, "bad credentials"));
  h.toastError.mockReset();
});
afterEach(() => vi.restoreAllMocks());

describe("Login error is in the form", () => {
  it("shows the failure as a role=alert linked to both fields, and marks them invalid", async () => {
    const user = userEvent.setup();
    render(
      <MemoryRouter initialEntries={["/login"]}>
        <Routes>
          <Route path="/login" element={<Login />} />
        </Routes>
      </MemoryRouter>,
    );
    expect(screen.queryByRole("alert")).toBeNull();
    const email = screen.getByPlaceholderText("you@acme.com");
    const password = screen.getByPlaceholderText("••••••••");
    expect(email).not.toHaveAttribute("aria-invalid", "true");

    await user.type(email, "sam@example.com");
    await user.type(password, "wrong-password");
    await user.click(screen.getByRole("button", { name: "Sign in" }));

    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("Invalid email or password");
    await waitFor(() => expect(email).toHaveAttribute("aria-invalid", "true"));
    for (const input of [email, password]) {
      expect(input).toHaveAttribute("aria-invalid", "true");
      expect(input.getAttribute("aria-describedby")).toContain(alert.id);
    }
  });
});
