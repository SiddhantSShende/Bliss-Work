/**
 * IPC sender validation — pure core (no `electron` import, so it is unit-testable).
 *
 * STATUS: written source-only on the production VM. NEVER COMPILED, NEVER RUN.
 * Tests: ipc-sender-core.test.ts — NOT RUN — NON-PRODUCTION HOST REQUIRED.
 *
 * WHY. Every `ipcMain` handler is a privileged entry point (tokens, files,
 * shell, OS settings). Until now ~half of them checked nothing about the
 * sender and the rest compared `e.sender` to the main window's webContents —
 * which says nothing about WHICH FRAME in that webContents sent the message or
 * WHERE it was loaded from. Electron's security guidance is to validate the
 * sender of every IPC message; this module is that validation, expressed as:
 *
 *   1. the sender webContents is alive and was registered with a window ROLE
 *      when we created its window (unknown webContents → reject);
 *   2. that role is allowed for THIS channel (central table below — a channel
 *      with no entry is rejected, i.e. fail closed);
 *   3. the sending frame still exists (`senderFrame` is null once a frame is
 *      destroyed/navigated away), is the TOP-LEVEL frame (no subframes), and
 *      its URL is our own packaged renderer content (file: under the renderer
 *      directory) — or the Vite dev server origin, only in unpackaged builds.
 *
 * Deliberately NOT trusted: `taskboard://` (it is the deep-link protocol, never
 * content), any other file:/http(s):/data:/blob:/about: URL, and
 * http://localhost:* in a packaged build.
 *
 * Denials never include payloads, tokens, or URLs beyond the channel name and
 * a short reason code.
 */
import { resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

/** One role per BrowserWindow kind. The value is the `label` passed to hardenWindow() at creation. */
export const WINDOW_ROLES = ["main", "meeting", "meeting-invite", "sticky", "sticky-chat"] as const;
export type WindowRole = (typeof WINDOW_ROLES)[number];

export function isWindowRole(v: unknown): v is WindowRole {
  return typeof v === "string" && (WINDOW_ROLES as readonly string[]).includes(v);
}

const roles = new WeakMap<object, WindowRole>();

/** Record which kind of window owns a webContents. Called once per window from hardenWebContents(). */
export function registerWindowRole(webContents: object, role: WindowRole): void {
  roles.set(webContents, role);
}

export function roleOf(webContents: object): WindowRole | undefined {
  return roles.get(webContents);
}

/**
 * Who may call what. Derived from the preload each window loads:
 *   - preload/index.js is loaded by the MAIN window AND by MEETING windows
 *     (meeting-window-manager.ts → preloadMain), so its channels allow both;
 *   - preload/sticky.js → "sticky"; preload/sticky-chat.js → "sticky-chat";
 *     preload/meeting-invite.js → "meeting-invite".
 * Channels that were already main-window-only stay main-only. Nothing here is
 * wider than the preload exposure; several are narrower than before.
 *
 * Adding a channel to ipcMain without adding it here makes it unreachable
 * (denied for everyone) — by design, and the inventory test enforces it.
 */
const MAIN = ["main"] as const;
const MAIN_OR_MEETING = ["main", "meeting"] as const;
const MEETING = ["meeting"] as const;
const INVITE = ["meeting-invite"] as const;
const STICKY = ["sticky"] as const;
const STICKY_CHAT = ["sticky-chat"] as const;

export const IPC_CHANNEL_ROLES = {
  // ── session / secrets / prefs (main window only, as before) ──────────────
  "auth:token": MAIN,
  "auth:refresh-token": MAIN,
  "auth:set-refresh-token": MAIN,
  "activity:drain": MAIN,
  "activity:capture": MAIN,
  "activity:os-input": MAIN,
  "notifications:get-desktop-enabled": MAIN,
  "notifications:set-desktop-enabled": MAIN,
  "screenshot-protection:get-enabled": MAIN,
  "screenshot-protection:set-enabled": MAIN,
  "locale:set": MAIN,
  "window:title-bar-theme": MAIN,
  "window:title-bar-zoom": MAIN,
  // ── files / attachments (main window only, as before) ────────────────────
  "attachment:open": MAIN,
  "filesink:open": MAIN,
  "filesink:write": MAIN,
  "filesink:finish": MAIN,
  "filesink:abort": MAIN,
  "hash:update": MAIN,
  "hash:digest": MAIN,
  // ── calls / meetings ─────────────────────────────────────────────────────
  "incoming-call:show": MAIN,
  "incoming-call:close": MAIN,
  "meeting-invite:show": MAIN,
  "meeting-invite:dismiss": MAIN,
  "meeting-invite:act": INVITE,
  "meeting-invite:ready": INVITE,
  "meeting-window:open": MAIN_OR_MEETING,
  "meeting-window:hangup": MAIN_OR_MEETING,
  "meeting-window:status": MEETING,
  "meeting-window:close-ready": MEETING,
  "app:quit-ready": MAIN_OR_MEETING,
  "rtc:send": MAIN_OR_MEETING,
  // ── shell / OS (anything that reaches the OS; payloads are also validated in the handler) ──
  "shell:open-external": MAIN_OR_MEETING,
  "billing:open-handover": MAIN_OR_MEETING,
  "app:version": MAIN_OR_MEETING,
  "app:check-updates": MAIN_OR_MEETING,
  "geo:precise": MAIN_OR_MEETING,
  "geo:open-settings": MAIN_OR_MEETING,
  "media:open-camera-settings": MAIN_OR_MEETING,
  "media:open-microphone-settings": MAIN_OR_MEETING,
  // ── pinning exposed by the main preload ──────────────────────────────────
  "task:pin": MAIN_OR_MEETING,
  "task:list-pinned": MAIN_OR_MEETING,
  "sticky:pin-chat": MAIN_OR_MEETING,
  "sticky:unpin-chat": MAIN_OR_MEETING,
  "sticky:list-pinned-chats": MAIN_OR_MEETING,
  // ── sticky note window (preload/sticky.js) ───────────────────────────────
  "task:intent": STICKY,
  "sticky:unpin": STICKY,
  "sticky:open-chat": STICKY,
  "sticky:ready": STICKY,
  "sticky:next": STICKY,
  "sticky:prev": STICKY,
  "sticky:collapse": STICKY,
  "sticky:drag-start": STICKY,
  "sticky:drag-end": STICKY,
  "sticky:bg": STICKY,
  "sticky:comments-list": STICKY,
  "sticky:comments-post": STICKY,
  "sticky:comments-replies": STICKY,
  "sticky:comments-reply-post": STICKY,
  // ── pinned chat sticky window (preload/sticky-chat.js) ───────────────────
  "sticky-chat:ready": STICKY_CHAT,
  "sticky-chat:send": STICKY_CHAT,
  "sticky-chat:unpin": STICKY_CHAT,
} as const satisfies Record<string, readonly WindowRole[]>;

export type IpcChannel = keyof typeof IPC_CHANNEL_ROLES;

export function allowedRoles(channel: string): readonly WindowRole[] {
  return Object.prototype.hasOwnProperty.call(IPC_CHANNEL_ROLES, channel)
    ? (IPC_CHANNEL_ROLES as Record<string, readonly WindowRole[]>)[channel]!
    : [];
}

// ── URL trust ──────────────────────────────────────────────────────────────

export interface TrustedUrlOptions {
  /** Absolute directory holding our packaged renderer HTML. */
  rendererDir: string;
  /** ELECTRON_RENDERER_URL, if set. Honoured ONLY when allowDevOrigin is true. */
  devUrl?: string | undefined;
  /** `!app.isPackaged`. Never true in a packaged build. */
  allowDevOrigin: boolean;
}

/** Is this the URL of a page WE loaded into a window (not "some URL we happen to be on")? */
export function isTrustedFrameUrl(url: unknown, opts: TrustedUrlOptions): boolean {
  if (typeof url !== "string" || url.length === 0) return false;
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    return false;
  }
  if (parsed.protocol === "file:") {
    let path: string;
    try {
      path = fileURLToPath(parsed); // decodes %2e%2e etc. before comparison
    } catch {
      return false;
    }
    const base = resolve(opts.rendererDir);
    const target = resolve(path);
    return target === base || target.startsWith(base + sep); // boundary, not bare prefix
  }
  if (opts.allowDevOrigin && opts.devUrl && (parsed.protocol === "http:" || parsed.protocol === "https:")) {
    try {
      return parsed.origin === new URL(opts.devUrl).origin;
    } catch {
      return false;
    }
  }
  return false; // taskboard:, data:, blob:, about:, http(s) in a packaged build, …
}

// ── Sender evaluation ──────────────────────────────────────────────────────

export type DenyReason =
  | "malformed-event"
  | "malformed-sender"
  | "destroyed-sender"
  | "unknown-window"
  | "role-not-allowed"
  | "no-frame"
  | "malformed-frame"
  | "subframe"
  | "untrusted-origin";

export type SenderVerdict = { ok: true; role: WindowRole } | { ok: false; reason: DenyReason; role?: WindowRole };

export interface SenderDeps {
  roleOf(webContents: object): WindowRole | undefined;
  isTrustedUrl(url: string): boolean;
}

/** Evaluate an `ipcMain` event. Never throws; anything unexpected is a denial. */
export function evaluateSender(event: unknown, allowed: readonly WindowRole[], deps: SenderDeps): SenderVerdict {
  if (!event || typeof event !== "object") return { ok: false, reason: "malformed-event" };
  const { sender, senderFrame } = event as { sender?: unknown; senderFrame?: unknown };

  if (!sender || typeof sender !== "object" || typeof (sender as { isDestroyed?: unknown }).isDestroyed !== "function") {
    return { ok: false, reason: "malformed-sender" };
  }
  try {
    if ((sender as { isDestroyed(): boolean }).isDestroyed()) return { ok: false, reason: "destroyed-sender" };
  } catch {
    return { ok: false, reason: "destroyed-sender" };
  }

  const role = deps.roleOf(sender);
  if (!role) return { ok: false, reason: "unknown-window" };
  if (!allowed.includes(role)) return { ok: false, reason: "role-not-allowed", role };

  // `senderFrame` is null when the frame was destroyed or navigated away, which
  // also covers a message that raced a navigation. Never fall back to the
  // webContents' CURRENT url: it may not be the page that sent this message.
  if (senderFrame === null || senderFrame === undefined) return { ok: false, reason: "no-frame", role };
  if (typeof senderFrame !== "object") return { ok: false, reason: "malformed-frame", role };
  let url: unknown;
  let parent: unknown;
  try {
    url = (senderFrame as { url?: unknown }).url;
    parent = (senderFrame as { parent?: unknown }).parent;
  } catch {
    return { ok: false, reason: "malformed-frame", role }; // frame disposed between checks
  }
  if (typeof url !== "string") return { ok: false, reason: "malformed-frame", role };
  if (parent !== null && parent !== undefined) return { ok: false, reason: "subframe", role };
  if (!deps.isTrustedUrl(url)) return { ok: false, reason: "untrusted-origin", role };
  return { ok: true, role };
}
