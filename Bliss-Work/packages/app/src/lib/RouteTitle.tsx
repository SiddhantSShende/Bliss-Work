import { useEffect } from "react";
import { useLocation } from "react-router-dom";
import { useTranslation } from "react-i18next";
import { useRuntime } from "./runtime";
import { composeTitle, titleKeyForPath } from "./routeTitles";

/**
 * Keeps `document.title` in step with the route. Renders nothing.
 *
 * WEB ONLY. The desktop shell uses a HashRouter inside its own windows, whose
 * titles are managed by the main process and the sticky/meeting renderers
 * (apps/desktop); changing them here would be a desktop behaviour change that
 * nothing asked for.
 *
 * Sits inside <Router> (it reads the location) and inside the language provider
 * (it re-runs when the language changes, so the tab is retitled without a
 * navigation). What may appear in a title, and why it is only ever a section
 * name, is in lib/routeTitles.
 *
 * When a route has no title this leaves the document alone, rather than
 * resetting it: /call/:id owns its tab title and restores the previous one on
 * unmount, and a reset here would race it.
 */
export function RouteTitle() {
  const { config } = useRuntime();
  const { pathname } = useLocation();
  const { t } = useTranslation();
  const web = config.kind === "web";

  useEffect(() => {
    if (!web) return;
    const ref = titleKeyForPath(pathname);
    if (!ref) {
      // Back from a titled route to an untitled one (e.g. /app/operator/* or
      // /admin): fall back to the shell's own title instead of leaving the
      // previous section's name on the tab. CallWindow is the one route that
      // sets its own title; it runs its own effect after this one.
      if (!pathname.startsWith("/call/")) document.title = "BlissWork";
      return;
    }
    document.title = composeTitle(t(`${ref.ns}:${ref.key}`));
  }, [web, pathname, t]);

  return null;
}
