import { BrowserWindow } from "electron";
import { join } from "node:path";
import { appIcon } from "./assets";
import { attachToDesktopLayer } from "./desktop-layer";
import { attachToMacDesktopLevel } from "./desktop-level-mac";
import { hardenWindow } from "./harden";
import { getStickyMaxSize, setNoteResizable, STICKY_MIN_SIZE } from "./sticky-resize";
import { DEV_URL, preloadSticky, rendererDir } from "./window-paths";

export function createStickyWindow(collapsed = false): BrowserWindow {
  // PINNED TASK POPUP — a persistent desktop widget. An allocated task stays on
  // screen until it is completed, ignored or the user clicks Unpin. Opening or
  // switching to another application never hides or minimises it.
  //
  // Where it sits differs by platform:
  //   • WINDOWS — on the DESKTOP layer: above the wallpaper and icons, below every
  //     normal application, so it never floats over Chrome or an editor and needs
  //     no click on the desktop to reappear. Electron cannot express that, so
  //     desktop-layer.ts places the window with a Win32 call; if that is
  //     unavailable the note is still an ordinary non-topmost window.
  //   • macOS — on the DESKTOP level, the same intent as Windows: above the
  //     wallpaper and Finder icons, below every normal window, on every Space.
  //     desktop-level-mac.ts sets the NSWindow level through Electron's
  //     setAlwaysOnTop; it is not floating, so it never covers another app.
  //   • Linux — alwaysOnTop at the "screen-saver" level (the highest Electron
  //     offers), visible on all workspaces and over fullscreen apps.
  //     `type: "desktop"` is deliberately not used: it parked the note behind
  //     every window on Linux.
  //
  // Why NOT an Electron child window (`parent`), which this briefly was: an
  // owned window is bound to its owner's lifecycle, so it follows the main
  // window into a minimize and cannot be shown while the owner is hidden. The
  // note has to outlive BlissWork's own window — minimised, or closed to the
  // tray.
  //
  //   • focusable: true → the note's Comments composer can receive keyboard
  //     input. showInactive() below still prevents the pin from taking focus
  //     merely because it was created; clicking an interactive control is the
  //     explicit point where it may receive focus. On Linux this means the
  //     window manager manages the note, so its always-on-top/workspace options
  //     below keep it visible.
  //   • skipTaskbar: true → kept out of the taskbar/alt-tab, since it is a
  //     desktop widget, not a window someone switches to directly.
  //   • showInactive() (below) surfaces it WITHOUT stealing focus.
  //
  // The StickyManager confines its position to the primary display.
  const onDesktopLayer = process.platform === "win32";
  const onMacDesktopLevel = process.platform === "darwin";
  const maxSize = getStickyMaxSize();
  const win = new BrowserWindow({
    // Wide enough for "Acknowledge" and "Ignore" to sit side by side with their
    // text labels. The note used to render those two as bare icons to fit 320px,
    // which is unusable on a window that cannot take keyboard focus and only
    // shows tooltips on hover. +20px over the old single-task width to make room
    // for the carousel's ‹ › gutters (renderer/sticky.tsx) without re-cramping
    // that row — the whole point of the width this replaced.
    width: 380,
    // Tall enough for the title, the Assigned/Due row and the Acknowledge/Ignore
    // row AND a few readable lines of description: the card is height-capped, so
    // the description is what absorbs any shortfall (see StickyWidget). At the old
    // 200px (min 140) it was squeezed to a single line, or to nothing.
    height: 340,
    minWidth: STICKY_MIN_SIZE.width,
    minHeight: STICKY_MIN_SIZE.height,
    // Keep the pin within the available primary-display workspace without an
    // arbitrary widget-sized cap. StickyManager refreshes these limits when
    // display metrics change.
    maxWidth: maxSize.width,
    maxHeight: maxSize.height,
    frame: false,
    // true everywhere EXCEPT Linux: a transparent frameless window needs GPU
    // compositing to actually render as see-through, and on a Linux session
    // without a compositing window manager (common — no WM here at all is the
    // extreme case, but plenty of real ones run without compositing too)
    // Chromium falls back to painting the FULL window rectangle opaque instead
    // — the small task card ends up sitting inside a large, wrongly-coloured
    // block that reads as "the whole background came with it". There is no
    // reliable way to detect compositor support from Electron's API, so Linux
    // keeps the old safe opaque fallback; Windows/macOS compositing is always
    // present, so the water-glass board can be genuinely transparent there.
    // `backgroundColor` below is the opaque-fallback colour, only actually
    // painted on Linux — see useSyncedTheme in ../renderer/sticky.tsx, which
    // keeps it in step with the active theme over "sticky:bg", and the
    // renderer's glass CSS, which supplies the translucent look on top.
    transparent: process.platform !== "linux",
    backgroundColor: process.platform !== "linux" ? "#00000000" : "#ffffff",
    // Resizable everywhere. On Linux the window manager never sees this window
    // (focusable:false makes it override-redirect), so the native resize border
    // is a dead cursor there and setNoteResizable swaps it for the renderer's
    // handles — see ./sticky-resize.ts.
    resizable: true,
    movable: true,
    skipTaskbar: true,
    // Topmost from the first frame on Linux only; on Windows and macOS the note is
    // NOT floating — it lives on the desktop layer (see above).
    alwaysOnTop: !onDesktopLayer && !onMacDesktopLevel,
    focusable: true,
    hasShadow: true,
    maximizable: false,
    minimizable: false, // can't be minimised — it's already an unframed widget
    fullscreenable: false,
    show: false,
    // Frameless + skipTaskbar means this icon is rarely seen, but it is what
    // alt-tab, the window switcher and any OS-level window list fall back to —
    // without it those show the stock Electron mark.
    icon: appIcon(),
    webPreferences: {
      preload: preloadSticky,
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: true, // preload uses only ipcRenderer/contextBridge, both available sandboxed
    },
  });

  hardenWindow(win, "sticky");
  setNoteResizable(win, true);

  if (onDesktopLayer) {
    attachToDesktopLayer(win);
  } else if (onMacDesktopLevel) {
    attachToMacDesktopLevel(win);
  } else {
    // Highest priority in the window stack. The constructor flag alone puts the
    // note at the ordinary "floating" level, which a fullscreen app or another
    // topmost window can sit over; "screen-saver" is the top of the stack.
    win.setAlwaysOnTop(true, "screen-saver");
    // Follow the user across workspaces and into fullscreen spaces.
    // skipTransformProcessType keeps macOS from flickering the Dock icon away.
    win.setVisibleOnAllWorkspaces(true, {
      visibleOnFullScreen: true,
      skipTransformProcessType: true,
    });
  }

  // No taskId in the query any more — this one window carries the whole
  // carousel, pushed over IPC (sticky:task*) once the renderer is ready.
  const query = collapsed ? "?collapsed=1" : "";
  if (DEV_URL) void win.loadURL(`${DEV_URL}/sticky.html${query}`);
  else void win.loadFile(join(rendererDir, "sticky.html"), { search: query });

  // Show it without grabbing keyboard focus. Unconditional: a task allocated
  // while the user is in another application is shown at once — the note does
  // not wait for the user to come back to BlissWork.
  win.on("ready-to-show", () => win.showInactive());
  return win;
}
