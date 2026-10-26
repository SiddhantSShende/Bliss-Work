import { createContext, useContext, useState, type ReactNode } from "react";
import "./adminTheme.css";

/**
 * Admin Panel's OWN light/dark preference — deliberately separate from the
 * main app's theme system (packages/ui/src/theme/ThemeProvider.tsx). The
 * Admin Panel has no org session and no account to key a preference to (see
 * superAdminAuth.ts's docstring on why it is a wholly separate credential),
 * so this is a plain per-browser localStorage flag, under its own key, never
 * touching `tb-theme` or the main ThemeProvider's DOM classes.
 */
export type AdminThemeId = "light" | "dark";

const ADMIN_THEME_KEY = "blisswork.admin_theme";

/** No stored preference (first use, private browsing, storage unavailable)
 *  resolves to light — the task's specified default — never the OS/browser
 *  dark-mode preference, same reasoning as the main theme's readStoredTheme. */
function readStoredAdminTheme(): AdminThemeId {
  try {
    return localStorage.getItem(ADMIN_THEME_KEY) === "dark" ? "dark" : "light";
  } catch {
    return "light";
  }
}

function persistAdminTheme(theme: AdminThemeId): void {
  try {
    localStorage.setItem(ADMIN_THEME_KEY, theme);
  } catch {
    // The in-memory choice still applies for this tab/session.
  }
}

const AdminThemeCtx = createContext<{
  theme: AdminThemeId;
  setTheme: (theme: AdminThemeId) => void;
  toggle: () => void;
}>({
  theme: "light",
  setTheme: () => {},
  toggle: () => {},
});

/**
 * Wraps a subtree in the Admin Panel's scoped theme: `data-admin-theme`
 * carries the `[data-admin-theme="light"|"dark"]` CSS variable overrides
 * (adminTheme.css) down to every descendant, and `.admin-theme-root` paints
 * the page background/text so even a pre-login loading/error screen is
 * themed correctly.
 *
 * Unlike the main ThemeProvider, there is no useLayoutEffect imperatively
 * mutating an external root element: `useState(readStoredAdminTheme)` reads
 * localStorage synchronously as the INITIAL render value, and the attribute
 * is set declaratively in this same render — so the very first paint is
 * already correct, with nothing to flash away from.
 */
export function AdminThemeProvider({ children }: { children: ReactNode }) {
  const [theme, setThemeState] = useState<AdminThemeId>(readStoredAdminTheme);

  const setTheme = (next: AdminThemeId) => {
    setThemeState(next);
    persistAdminTheme(next);
  };
  const toggle = () => setTheme(theme === "dark" ? "light" : "dark");

  return (
    <AdminThemeCtx.Provider value={{ theme, setTheme, toggle }}>
      <div data-admin-theme={theme} className="admin-theme-root">
        {children}
      </div>
    </AdminThemeCtx.Provider>
  );
}

export function useAdminTheme() {
  return useContext(AdminThemeCtx);
}
