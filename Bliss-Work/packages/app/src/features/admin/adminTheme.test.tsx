import { describe, expect, it, beforeEach } from "vitest";
import { render, screen, fireEvent, act } from "@testing-library/react";
import { AdminThemeProvider, useAdminTheme } from "./adminTheme";

const STORAGE_KEY = "blisswork.admin_theme";

function Probe() {
  const { theme, toggle } = useAdminTheme();
  return (
    <div>
      <span data-testid="theme-value">{theme}</span>
      <button onClick={toggle}>toggle</button>
    </div>
  );
}

beforeEach(() => {
  localStorage.clear();
});

describe("AdminThemeProvider", () => {
  it("defaults to light mode on first use", () => {
    render(
      <AdminThemeProvider>
        <Probe />
      </AdminThemeProvider>,
    );
    expect(screen.getByTestId("theme-value").textContent).toBe("light");
    const root = document.querySelector("[data-admin-theme]");
    expect(root?.getAttribute("data-admin-theme")).toBe("light");
  });

  it("toggling updates the DOM attribute immediately, with no reload", () => {
    render(
      <AdminThemeProvider>
        <Probe />
      </AdminThemeProvider>,
    );
    act(() => {
      fireEvent.click(screen.getByText("toggle"));
    });
    expect(screen.getByTestId("theme-value").textContent).toBe("dark");
    const root = document.querySelector("[data-admin-theme]");
    expect(root?.getAttribute("data-admin-theme")).toBe("dark");
  });

  it("persists the choice to localStorage under its own key", () => {
    render(
      <AdminThemeProvider>
        <Probe />
      </AdminThemeProvider>,
    );
    act(() => {
      fireEvent.click(screen.getByText("toggle"));
    });
    expect(localStorage.getItem(STORAGE_KEY)).toBe("dark");
  });

  it("restores a saved choice on a fresh mount instead of resetting to light", () => {
    localStorage.setItem(STORAGE_KEY, "dark");
    render(
      <AdminThemeProvider>
        <Probe />
      </AdminThemeProvider>,
    );
    expect(screen.getByTestId("theme-value").textContent).toBe("dark");
  });

  it("never writes to the main app's theme key", () => {
    render(
      <AdminThemeProvider>
        <Probe />
      </AdminThemeProvider>,
    );
    act(() => {
      fireEvent.click(screen.getByText("toggle"));
    });
    expect(localStorage.getItem("tb-theme")).toBeNull();
  });
});
