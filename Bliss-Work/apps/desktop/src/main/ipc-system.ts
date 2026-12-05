import { app, shell } from "electron";
import { trustedHandle, trustedOn } from "./ipc-sender";
import { checkForUpdatesNow } from "./updater";
import { hasPreciseLocationProvider } from "./geo-key";
import { locationSettingsUrl } from "../shared/location-settings";
import { mediaSettingsUrl } from "../shared/media-settings";
import { openExternalSafely } from "./harden";
import { billingHandoverUrl, DEFAULT_AEIV_BILLING_ORIGIN } from "../shared/billing-handover";

/** IPC with no main-window/session state of its own: shell handoffs, app
 *  version/update checks, and the OS settings-page openers. */
export function registerSystemIpc(): void {
  // Open a URL in the user's DEFAULT browser — used for handoffs like the
  // WhatsApp forward link and map links, which have no business opening inside
  // the app's own renderer.
  //
  // The allowlist lives in shared/external-url.ts and is shared with the
  // window-open / navigation guards in harden.ts, so every path from renderer
  // content to the OS enforces one rule rather than three similar ones.
  trustedOn("shell:open-external", (_e, raw: unknown) => {
    openExternalSafely(raw, "ipc");
  });

  // Billing hand-over: Upgrade / Manage / Renew / Billing history send the admin to
  // AEIV Global's billing site, in the SYSTEM browser. Narrower than the generic
  // channel above on purpose: only URLs whose origin equals AEIV's configured origin
  // are opened (a compromised renderer cannot use this to reach any other site).
  trustedOn("billing:open-handover", (_e, raw: unknown) => {
    const allowed = process.env.AEIV_BILLING_ORIGIN || DEFAULT_AEIV_BILLING_ORIGIN;
    const url = billingHandoverUrl(raw, allowed);
    if (!url) {
      console.warn("[security] refused billing hand-over URL (origin is not AEIV's)");
      return;
    }
    void shell.openExternal(url);
  });

  // Which build is this? Shown in Settings → About so a stale desktop app is
  // visible rather than silently missing features the web app already has.
  trustedHandle("app:version", () => app.getVersion());

  trustedHandle("app:check-updates", () => checkForUpdatesNow());

  // Whether this build can get a PRECISE fix. False still shares a location — the
  // server's IP lookup answers — it just means the pin will be city-level, and
  // saying so up front beats letting the user watch a ten-second timeout and
  // guess. See geo-key.ts.
  trustedHandle("geo:precise", () => hasPreciseLocationProvider());

  // Open the OS page where location access for desktop apps is granted.
  //
  // Takes NO argument. That is the whole security design: `shell.openExternal`
  // hands a URL to whichever app registered the scheme, and `ms-settings:` is in
  // the same Windows family as the handlers external-url.ts refuses to open. The
  // renderer cannot influence the string — it asks to open "the location settings
  // page", main decides what that is from a fixed per-platform map, and nothing
  // crosses the boundary. Adding a url parameter here would undo that; don't.
  //
  // Returns false where the platform has no such page (Linux), though the preload
  // omits the bridge method there so the renderer never offers the button.
  trustedHandle("geo:open-settings", async () => {
    const url = locationSettingsUrl();
    if (!url) return false;
    await shell.openExternal(url);
    return true;
  });

  // Same design as geo:open-settings above, one per media kind: no argument,
  // main resolves the fixed per-platform URL itself. See shared/media-settings.
  trustedHandle("media:open-camera-settings", async () => {
    const url = mediaSettingsUrl("camera");
    if (!url) return false;
    await shell.openExternal(url);
    return true;
  });
  trustedHandle("media:open-microphone-settings", async () => {
    const url = mediaSettingsUrl("microphone");
    if (!url) return false;
    await shell.openExternal(url);
    return true;
  });
}
