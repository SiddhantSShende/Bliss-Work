import React from "react";
import { createRoot } from "react-dom/client";
import { App, installChunkReloadRecovery, type PlatformConfig } from "@taskboard/app";
import "@taskboard/ui/styles.css";
import "./index.css";
import { resolveHttpBase, resolveWsUrl } from "./resolveBase";

// Self-heal: drop any stale Service Worker / cache that a previous project on
// this localhost port may have registered (they survive hard-refresh and would
// otherwise keep serving an old bundle).
if ("serviceWorker" in navigator)
  navigator.serviceWorker
    .getRegistrations()
    .then((rs) => rs.forEach((r) => r.unregister()))
    .catch(() => {});
if (typeof caches !== "undefined")
  caches
    .keys()
    .then((ks) => ks.forEach((k) => caches.delete(k)))
    .catch(() => {});

// Stale-chunk recovery, shared with the desktop entry so both platforms
// recover identically (see packages/app/src/lib/chunkReloadRecovery.ts).
installChunkReloadRecovery();

const env = import.meta.env;

// In a PRODUCTION build the service URLs MUST be supplied at build time — the
// localhost fallbacks below are dev-only. Silently shipping a prod bundle that
// points at localhost is a broken deploy that looks fine until first request, so
// fail fast with an actionable error instead.
const REQUIRED_ENV = [
  "VITE_AUTH_BASE",
  "VITE_TASK_BASE",
  "VITE_NOTIFICATION_BASE",
  "VITE_MESSAGING_BASE",
  "VITE_TELEMETRY_BASE",
  "VITE_WS_URL",
] as const;
if (env.PROD) {
  const missing = REQUIRED_ENV.filter((k) => !env[k]);
  if (missing.length > 0) {
    throw new Error(
      `Missing required build-time env vars: ${missing.join(", ")}. ` +
        "Set them before `npm run build` so the app targets your services, not localhost.",
    );
  }
}

// A base that starts with "/" ("/api/auth", "/ws") is resolved against the origin
// this page was served from, so the same bundle works on every domain that
// fronts the stack. Absolute values (dev localhost, split hosts) pass through.
const http = (v: string | undefined) => resolveHttpBase(v, window.location);

const config: PlatformConfig = {
  kind: "web",
  webBaseUrl: window.location.origin,
  authBase: http(env.VITE_AUTH_BASE) ?? "http://localhost:8001",
  taskBase: http(env.VITE_TASK_BASE) ?? "http://localhost:8002",
  notificationBase: http(env.VITE_NOTIFICATION_BASE) ?? "http://localhost:8003",
  messagingBase: http(env.VITE_MESSAGING_BASE) ?? "http://localhost:8004",
  telemetryBase: http(env.VITE_TELEMETRY_BASE) ?? "http://localhost:8006",
  // Deliberately absent from REQUIRED_ENV, same reasoning as graphBase below:
  // the desktop notes work without it, so making it mandatory would turn an
  // additive durability layer into a deploy blocker.
  stickyBase: http(env.VITE_STICKY_BASE),
  // Deliberately absent from REQUIRED_ENV: the GraphQL gateway fronts a few
  // read paths, and a build without it simply takes the REST path on those
  // screens. Making it mandatory would turn an optional optimisation into a
  // deploy blocker.
  graphBase: http(env.VITE_GRAPH_BASE),
  // Deliberately absent from REQUIRED_ENV: Settings > Microsoft 365 is
  // enterprise-plan-gated already, so most deployments never reach it, and
  // an unset base simply means that one Settings card can't load — not a
  // reason to fail the whole build.
  integrationsBase: http(env.VITE_INTEGRATIONS_BASE) ?? "http://localhost:8005",
  // Deliberately absent from REQUIRED_ENV: billing-svc has no checkout flow
  // yet, so an unset base simply means Settings > Credits & Billing (and the
  // operator pricing surface) can't load — not a reason to fail the build.
  billingBase: http(env.VITE_BILLING_BASE) ?? "http://localhost:8010",
  wsUrl: resolveWsUrl(env.VITE_WS_URL, window.location) ?? "ws://localhost:8090/ws",
  router: "browser",
};

createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <App config={config} />
  </React.StrictMode>,
);
