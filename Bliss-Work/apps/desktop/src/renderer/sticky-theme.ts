import { useEffect, useState } from "react";
import {
  applyTheme,
  isCustomThemeActive,
  isThemeId,
  readStoredCustomTheme,
  defaultThemeFor,
} from "@taskboard/ui";
import "./sticky-window-types";

/** `getComputedStyle` always resolves to `rgb(...)`/`rgba(...)`, regardless
 *  of how the colour was authored (oklch/hex/named) — but `setBackgroundColor`
 *  is only documented to accept hex, so convert rather than pass the resolved
 *  form straight through. Falls back to white on a shape it doesn't
 *  recognise; a wrong-but-valid colour is a cosmetic corner, never worth
 *  more than that. */
function toHex(resolved: string): string {
  const m = /^rgba?\((\d+),\s*(\d+),\s*(\d+)/.exec(resolved);
  if (!m) return "#ffffff";
  const [, r, g, b] = m;
  const hex = (n: string) => Number(n).toString(16).padStart(2, "0");
  return `#${hex(r!)}${hex(g!)}${hex(b!)}`;
}

/** The board's water-glass surface, independent of accent colour: a faint
 *  tint (white in light mode, near-black in dark mode) plus a blur, so the
 *  real desktop behind the window reads through while staying readable
 *  whatever wallpaper sits behind it. Picked off `themeId` alone — never the
 *  accent family/custom theme — so switching the accent colour never changes
 *  the board, only light/dark does. */
export const GLASS_SURFACE = {
  light: {
    background: "linear-gradient(155deg, rgba(255,255,255,0.30), rgba(255,255,255,0.12))",
    border: "1px solid rgba(255,255,255,0.45)",
  },
  dark: {
    background: "linear-gradient(155deg, rgba(20,20,26,0.38), rgba(20,20,26,0.20))",
    border: "1px solid rgba(255,255,255,0.10)",
  },
} as const;

/** Apply the persisted theme on the sticky window's <html> so the note's
 *  surface/fg/border colours match the main app rather than being stuck on
 *  one preset. localStorage is shared across same-origin BrowserWindows in
 *  Electron (both windows load from the same dev server / file scheme), so
 *  the main app's ThemeProvider writes to "tb-theme" and the sticky reads it
 *  here. The `storage` event fires when the main window toggles theme, so a
 *  user clicking "Dark mode" in the menu instantly recolours every floating
 *  note without any IPC plumbing.
 *
 *  Returns which glass surface (light/dark) the board should paint, Layer 1
 *  in the two-layer model — Layer 2 is the card itself (StickyWidget), which
 *  keeps following light/dark normally via the classes this applies to
 *  <html>, completely independently of the board. */
export function useSyncedTheme(): "light" | "dark" {
  const [mode, setMode] = useState<"light" | "dark">("light");
  useEffect(() => {
    const apply = () => {
      const stored = localStorage.getItem("tb-theme");
      const themeId = stored && isThemeId(stored) ? stored : defaultThemeFor(false);
      const custom = readStoredCustomTheme();
      const activeCustom = custom && isCustomThemeActive() ? custom : null;
      applyTheme(document.documentElement, themeId, activeCustom);
      setMode(themeId.endsWith("-dark") ? "dark" : "light");

      // Only Linux keeps an opaque native window (see windows.ts) — its
      // native background is a fixed colour main doesn't otherwise know, so
      // it has to be told. This paints it with the plain page background
      // (never the accent token), read off a throwaway probe so it works for
      // every theme family without hardcoding any of their values here. On
      // Windows/macOS the window is natively transparent, so this is skipped
      // entirely — there is no native fallback colour to keep in sync.
      if (!window.sticky.nativeTransparency) {
        const probe = document.createElement("div");
        probe.style.cssText = "position:fixed;width:0;height:0;overflow:hidden;pointer-events:none;";
        document.body.appendChild(probe);
        probe.classList.add("bg-bg");
        const pageBgHex = toHex(getComputedStyle(probe).backgroundColor);
        document.body.removeChild(probe);
        window.sticky.setBackgroundColor(pageBgHex);
      }
    };
    apply();
    window.addEventListener("storage", apply);
    return () => window.removeEventListener("storage", apply);
  }, []);
  return mode;
}
