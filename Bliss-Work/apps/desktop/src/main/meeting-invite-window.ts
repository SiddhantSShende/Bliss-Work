import { BrowserWindow, screen } from "electron";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { appIcon } from "./assets";
import { hardenWindow } from "./harden";
import type { MeetingInvite } from "./meeting-invite-decision";

const here = fileURLToPath(new URL(".", import.meta.url));
const DEV_URL = process.env.ELECTRON_RENDERER_URL;
const preloadMeetingInvite = join(here, "../preload/meeting-invite.js");
const rendererDir = join(here, "../renderer");

const WIDTH = 280;
const HEIGHT = 230;
const SCREEN_PAD = 16;

/**
 * Build (but do not track) the always-on-top meeting-invite popup window for
 * `invite`, positioned and loaded, ready for its caller to show it.
 *
 * Same construction pattern as createStickyWindow (./sticky-window.ts) —
 * opaque rather than transparent (see that file's own comment on why a
 * non-compositing Linux WM makes `transparent: true` paint a wrong-coloured
 * block instead of a see-through window) — except alwaysOnTop and focusable
 * are the OPPOSITE of a sticky note's, and there is no `parent` at all: this
 * window's whole point is to sit above every application, not just above
 * BlissWork's own.
 */
export function createMeetingInviteWindow(invite: MeetingInvite): BrowserWindow {
  const win = new BrowserWindow({
    width: WIDTH,
    height: HEIGHT,
    resizable: false,
    movable: true,
    frame: false,
    transparent: false,
    backgroundColor: "#ffffff",
    skipTaskbar: true,
    alwaysOnTop: true,
    focusable: true, // unlike a sticky note — the three buttons take real clicks
    hasShadow: true,
    maximizable: false,
    minimizable: false,
    fullscreenable: false,
    show: false,
    icon: appIcon(),
    webPreferences: {
      preload: preloadMeetingInvite,
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: true, // preload uses only ipcRenderer/contextBridge, both available sandboxed
    },
  });
  // "screen-saver" level on macOS/Linux (Electron's highest tier below an
  // actual screensaver) is what makes this rise above a full-screened other
  // app, not just an ordinary windowed one — an incoming call is exactly
  // the kind of interruption that level exists for.
  win.setAlwaysOnTop(true, "screen-saver");

  hardenWindow(win, "meeting-invite");
  positionMeetingInviteWindow(win);

  const query =
    `?callId=${encodeURIComponent(invite.callId)}` +
    `&title=${encodeURIComponent(invite.title)}` +
    `&organizer=${encodeURIComponent(invite.organizer)}` +
    `&adhoc=${invite.adhoc ? "1" : "0"}` +
    `&media=${encodeURIComponent(invite.media ?? "")}` +
    `&ringing=${invite.ringing ? "1" : "0"}`;
  if (DEV_URL) void win.loadURL(`${DEV_URL}/meeting-invite.html${query}`);
  else void win.loadFile(join(rendererDir, "meeting-invite.html"), { search: query });

  // showInactive, not show: an invite that grabs OS-level keyboard focus
  // the instant it appears would yank the cursor out from under whatever
  // the user is typing elsewhere. alwaysOnTop already makes it impossible
  // to miss; it does not also need to steal focus to be seen, and the
  // window is `focusable: true` so a click on it still works normally.
  win.on("ready-to-show", () => win.showInactive());

  return win;
}

/** Bottom-right of the primary display, matching where the web/in-page
 *  popup (IncomingMeetingNotice) sits — one consistent corner regardless of
 *  which platform is actually showing the invite. */
export function positionMeetingInviteWindow(win: BrowserWindow): void {
  const { workArea } = screen.getPrimaryDisplay();
  const x = workArea.x + workArea.width - WIDTH - SCREEN_PAD;
  const y = workArea.y + workArea.height - HEIGHT - SCREEN_PAD;
  win.setPosition(Math.max(workArea.x + SCREEN_PAD, x), Math.max(workArea.y + SCREEN_PAD, y));
}
