/**
 * Mounts the cursor-primary activity engine for the signed-in user.
 *
 * Sits beside TelemetryBridge and does NOT replace it: the legacy beacon keeps
 * flowing (presence, sessions, navigation events) and the server reconciles the
 * two, with cursor intervals taking precedence wherever both describe the same
 * moment (telemetry-svc/app/reconcile.py). Everything about *how* a moment is
 * classified lives in the shared engine; this component only wires it to React,
 * the org's setting, the network and the page lifecycle.
 *
 * Inert unless authenticated, and inert if the org has switched tracking off.
 */
import { useEffect } from "react";
import { ApiError, DEFAULT_TRACKING_SETTINGS, type ActivityPlatform, type TrackingSettings } from "@taskboard/shared";
import { useRuntime } from "./runtime";
import { canSendAuthedNow, ensureFreshSession } from "./refresh";
import { useSession } from "../store/session";
import { getActivityDeviceId } from "./activityDevice";
import { IntervalOutbox } from "./intervalOutbox";
import { IntervalUploader } from "./intervalUploader";
import { CursorActivity } from "./cursorActivity";

const FLUSH_MS = 30_000;
/** How often the org's switch and threshold are re-read. A change applies within this. */
const SETTINGS_REFRESH_MS = 15 * 60_000;
/** Don't hold the engine's start hostage to a slow settings request. */
const SETTINGS_WAIT_MS = 3_000;

interface Live {
  activity: CursorActivity;
  uploader: IntervalUploader;
  outbox: IntervalOutbox;
}
let live: Live | null = null;

/**
 * Close the open interval and deliver the backlog NOW. Call BEFORE the session is
 * cleared (see signOut.ts) — afterwards there is no bearer to send it with. Never
 * throws; whatever cannot be sent is deleted with the outbox, because it belongs
 * to a user who is leaving.
 */
export async function endCursorActivity(): Promise<void> {
  const current = live;
  if (!current) return;
  live = null;
  try {
    current.activity.stop();
    await current.uploader.flush({ final: true });
  } catch {
    /* a sign-out is never blocked by telemetry */
  } finally {
    await current.outbox.detach();
  }
}

export function CursorActivityBridge() {
  const { api, config } = useRuntime();
  const status = useSession((s) => s.status);
  const userId = useSession((s) => s.user?.id ?? null);
  useEffect(() => {
    if (status !== "authed" || !userId) return;
    let cancelled = false;
    const platform: ActivityPlatform = config.activityPlatform ?? "web";

    const outbox = new IntervalOutbox();
    outbox.attach(userId);
    const activity = new CursorActivity({
      outbox,
      config: {},
      readOsInput: config.readOsInput,
    });
    const uploader = new IntervalUploader({
      outbox,
      deviceId: getActivityDeviceId,
      platform,
      // The server attributes a batch to whoever's token sends it. The uploader reads storage
      // asynchronously, so a flush started for THIS user can reach the network after the session has
      // moved on to somebody else; sending then would credit the first person's time to the second.
      // Refuse unless the signed-in user still owns this outbox (401 = "not now": the data stays
      // until its owner is back, or is deleted when the next user attaches).
      send: (batch) => {
        if (useSession.getState().user?.id !== userId) throw new ApiError(401, "session changed");
        return api.sendIntervals(batch);
      },
      isReady: () => ensureFreshSession(config.authBase, config.persistToken, config.getRefreshToken),
    });
    live = { activity, uploader, outbox };

    let settings: TrackingSettings = { ...DEFAULT_TRACKING_SETTINGS };
    const apply = (next: TrackingSettings) => {
      const changed = next.enabled !== settings.enabled || next.idleThresholdSeconds !== settings.idleThresholdSeconds;
      settings = next;
      if (!changed && activity.running === next.enabled) return;
      activity.stop();
      if (!next.enabled || cancelled) return;
      activity.reconfigure({ idleThresholdMs: next.idleThresholdSeconds * 1000 });
      activity.start();
    };
    const refreshSettings = async () => {
      try {
        const next = await api.trackingSettings();
        if (!cancelled) apply(next);
      } catch {
        // Keep whatever we last knew (the defaults on a first load): an
        // unreachable server must not stop measuring.
        if (!cancelled) apply(settings);
      }
    };

    // Wait for the org's setting, but not past SETTINGS_WAIT_MS: measuring on the
    // defaults beats not measuring, and the real setting corrects it on arrival.
    const startTimer = window.setTimeout(() => !cancelled && !activity.running && apply(settings), SETTINGS_WAIT_MS);
    void refreshSettings();
    const settingsTimer = window.setInterval(() => void refreshSettings(), SETTINGS_REFRESH_MS);

    const flushTimer = window.setInterval(() => void uploader.flush(), FLUSH_MS);
    const onOnline = () => {
      uploader.clearBackoff();
      void uploader.flush();
    };
    // `pagehide`, not `beforeunload`: it fires on mobile Safari and discarded tabs.
    const onPageHide = () => {
      activity.stop();
      // `final` skips the readiness gate, so with an expired token this would be a
      // guaranteed 401 that cannot be refreshed before the page goes. The outbox is
      // durable: leaving the intervals there loses nothing — the next mount sends them.
      if (canSendAuthedNow()) void uploader.flush({ final: true });
    };
    // Restored from the back/forward cache: the page is live again.
    const onPageShow = (e: PageTransitionEvent) => {
      if (e.persisted && settings.enabled) activity.start();
    };
    window.addEventListener("online", onOnline);
    window.addEventListener("pagehide", onPageHide);
    window.addEventListener("pageshow", onPageShow);
    void uploader.flush(); // anything a previous run could not deliver

    return () => {
      cancelled = true;
      window.clearTimeout(startTimer);
      window.clearInterval(settingsTimer);
      window.clearInterval(flushTimer);
      window.removeEventListener("online", onOnline);
      window.removeEventListener("pagehide", onPageHide);
      window.removeEventListener("pageshow", onPageShow);
      // Unmount without a sign-out (a reload, a route swap): keep the backlog on
      // disk for the next mount. A sign-out went through endCursorActivity first.
      if (live?.activity === activity) {
        activity.stop();
        live = null;
        void uploader.flush({ final: true });
      }
    };
    // Rebuilt only when auth or the user changes — `api` is stable for the runtime's life.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [status, userId]);

  return null;
}
