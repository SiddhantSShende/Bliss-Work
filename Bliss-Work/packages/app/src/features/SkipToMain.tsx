import { useTranslation } from "react-i18next";

/** The id the skip link jumps to; AppShell's <main> carries it. */
export const MAIN_LANDMARK_ID = "main";

/**
 * "Skip to main content" (WCAG 2.4.1 / A-14): the first Tab stop in the signed-in shell, visible only while it
 * has focus. A button rather than `<a href="#main">`: the desktop app routes with a HashRouter, so a fragment
 * link would navigate to a route called "main". Focus moves to the <main> landmark (tabIndex -1), so the next
 * Tab starts inside the content instead of back in the rail.
 */
export function SkipToMain() {
  const { t } = useTranslation("a11y");
  return (
    <button
      type="button"
      onClick={() => {
        const main = document.getElementById(MAIN_LANDMARK_ID);
        main?.focus();
        main?.scrollIntoView?.({ block: "start" });
      }}
      className="sr-only focus-visible:not-sr-only focus-visible:absolute focus-visible:left-3 focus-visible:top-3 focus-visible:z-[var(--z-notification)] focus-visible:rounded-lg focus-visible:bg-surface focus-visible:px-4 focus-visible:py-2 focus-visible:text-sm focus-visible:font-semibold focus-visible:text-fg focus-visible:shadow-card focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent-ink"
    >
      {t("skipToMain")}
    </button>
  );
}
