import { BrowserWindow } from "electron";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { hardenWindow } from "./harden";

const here = fileURLToPath(new URL(".", import.meta.url));
const DEV_URL = process.env.ELECTRON_RENDERER_URL;
const preloadStickyChat = join(here, "../preload/sticky-chat.js");
const rendererDir = join(here, "../renderer");

/** Build (but do not track) a chat-sticky window for `threadId`, loaded and
 *  ready for its caller to position and show. */
export function createChatStickyWindow(threadId: string): BrowserWindow {
  const w = new BrowserWindow({
    width: 360,
    height: 420,
    minWidth: 280,
    minHeight: 240,
    frame: false,
    transparent: true,
    resizable: true,
    movable: true,
    skipTaskbar: true,
    alwaysOnTop: false,
    // Linux only. On macOS a type:"desktop" window "will not receive focus,
    // keyboard or mouse events" — which for a window whose entire purpose is
    // TYPING a reply means it cannot be used at all. Windows ignores the
    // option outright.
    ...(process.platform === "linux" ? { type: "desktop" } : {}),
    hasShadow: true,
    maximizable: false,
    fullscreenable: false,
    show: false,
    webPreferences: {
      preload: preloadStickyChat,
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: true, // preload uses only ipcRenderer/contextBridge, both available sandboxed
      additionalArguments: [`--thread-id=${threadId}`],
    },
  });
  w.setAlwaysOnTop(false);

  // This window renders message bodies — arbitrary text from other people.
  // A link in a message must open in the browser, never navigate this window
  // or spawn an unrestricted child one.
  hardenWindow(w, "sticky-chat");

  const query = `?threadId=${encodeURIComponent(threadId)}`;
  if (DEV_URL) void w.loadURL(`${DEV_URL}/sticky-chat.html${query}`);
  else void w.loadFile(join(rendererDir, "sticky-chat.html"), { search: query });

  w.on("ready-to-show", () => w.showInactive());
  return w;
}
