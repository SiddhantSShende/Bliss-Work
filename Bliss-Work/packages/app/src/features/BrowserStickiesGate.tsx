import { lazy, Suspense, useState } from "react";
import { useLocation } from "react-router-dom";
import { ErrorBoundary } from "./ErrorBoundary";
import { useRuntime } from "../lib/runtime";
import { useSession } from "../store/session";

/**
 * Loads the browser sticky notes (and the `framer-motion` chunk they pull in) only
 * once a signed-in web user is actually inside `/app/*`.
 *
 * ── Why a gate ───────────────────────────────────────────────────────────────
 * App.tsx mounts the stickies unconditionally above the routes so a newly
 * assigned task pops wherever the user is. Importing the component statically
 * made it part of the ENTRY chunk's closure, so the signed-out surface (login,
 * invite, password reset) downloaded and preloaded framer-motion (~114 kB raw /
 * ~38 kB gzip) for notes that cannot show before sign-in. vite.config.ts says
 * that library is for the signed-in routes only; this restores that.
 *
 * ── The gate repeats BrowserStickies' own condition, deliberately ────────────
 * `authed && !Electron && pathname.startsWith("/app")`. It is a latch: once the
 * notes have mounted they stay mounted, because their session-scoped state ("took
 * this note off screen") must not reset just because the user visited /login or
 * a call window route and came back. BrowserStickies still applies the full
 * condition itself and fetches nothing while it is false.
 *
 * ── Failure is contained ─────────────────────────────────────────────────────
 * Mounted ABOVE the routes, so a rejected chunk load (a tab left open across a deploy) would reach the
 * app-wide boundary and blank the entire app for what is an optional convenience. The local boundary
 * renders nothing instead; the notes simply do not appear.
 */
const BrowserStickies = lazy(() => import("./BrowserStickies").then((m) => ({ default: m.BrowserStickies })));

export function BrowserStickiesGate() {
  const { config } = useRuntime();
  const authed = useSession((s) => s.status === "authed");
  const { pathname } = useLocation();
  const wanted = authed && !config.pinTask && pathname.startsWith("/app");
  const [latched, setLatched] = useState(false);
  if (wanted && !latched) setLatched(true);
  if (!latched) return null;
  return (
    <ErrorBoundary fallback={() => null}>
      <Suspense fallback={null}>
        <BrowserStickies />
      </Suspense>
    </ErrorBoundary>
  );
}
