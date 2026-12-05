/**
 * Electron-bound IPC sender validation. Policy and logic live in
 * ipc-sender-core.ts (pure, unit-tested); this file only binds it to the real
 * `ipcMain`, `app.isPackaged`, the renderer directory and the console.
 *
 * STATUS: written source-only on the production VM. NEVER COMPILED, NEVER RUN.
 *
 * Use `trustedOn` / `trustedHandle` instead of `ipcMain.on` / `ipcMain.handle`
 * for every renderer-facing channel. The channel name is typed from the policy
 * table, so a typo or an unlisted channel is a compile error. For listeners
 * that must be removable (one-shot acks registered per quit/close), keep
 * `ipcMain.on` and call `isTrustedSender(channel, event)` first.
 */
import { app, ipcMain, type IpcMainEvent, type IpcMainInvokeEvent } from "electron";
import { DEV_URL, rendererDir } from "./window-paths";
import {
  allowedRoles,
  evaluateSender,
  isTrustedFrameUrl,
  roleOf,
  type IpcChannel,
  type SenderVerdict,
} from "./ipc-sender-core";

const deps = {
  roleOf,
  isTrustedUrl: (url: string): boolean =>
    isTrustedFrameUrl(url, { rendererDir, devUrl: DEV_URL, allowDevOrigin: !app.isPackaged }),
};

/** Evaluate without logging (callers that need the reason). */
export function checkSender(channel: IpcChannel, event: unknown): SenderVerdict {
  return evaluateSender(event, allowedRoles(channel), deps);
}

/** Evaluate against the explicit role list "main" only — for the shared `fromMainWindow` helpers. */
export function checkMainSender(event: unknown): SenderVerdict {
  return evaluateSender(event, ["main"], deps);
}

const lastLogged = new Map<string, number>();
const LOG_EVERY_MS = 1000;

function logDenied(channel: string, verdict: Extract<SenderVerdict, { ok: false }>): void {
  // Throttled per (channel, reason) so a hostile renderer cannot flood the log.
  // Channel + reason code + window role only — never payloads, URLs or tokens.
  const key = `${channel}|${verdict.reason}`;
  const now = Date.now();
  if (now - (lastLogged.get(key) ?? 0) < LOG_EVERY_MS) return;
  lastLogged.set(key, now);
  console.warn(`[security] ipc "${channel}" rejected: ${verdict.reason}${verdict.role ? ` (window=${verdict.role})` : ""}`);
}

export function isTrustedSender(channel: IpcChannel, event: unknown): boolean {
  const verdict = checkSender(channel, event);
  if (!verdict.ok) logDenied(channel, verdict);
  return verdict.ok;
}

/** Like `isTrustedSender` for helpers that already know the only allowed role is "main". */
export function isMainSender(channel: string, event: unknown): boolean {
  const verdict = checkMainSender(event);
  if (!verdict.ok) logDenied(channel, verdict);
  return verdict.ok;
}

// eslint-disable-next-line @typescript-eslint/no-explicit-any
type Listener = (event: IpcMainEvent, ...args: any[]) => void;
// eslint-disable-next-line @typescript-eslint/no-explicit-any
type Handler = (event: IpcMainInvokeEvent, ...args: any[]) => unknown;

/** `ipcMain.on` guarded by the policy table. A denied message is dropped (it never reaches `listener`). */
export function trustedOn(channel: IpcChannel, listener: Listener): void {
  ipcMain.on(channel, (event, ...args) => {
    if (!isTrustedSender(channel, event)) return;
    listener(event, ...args);
  });
}

/**
 * `ipcMain.handle` guarded by the policy table. A denied call never reaches
 * `handler`. It resolves to `denied()` when given (use it where the previous
 * behaviour for a non-permitted window was a neutral value), otherwise it
 * rejects with a generic error that carries no payload.
 */
export function trustedHandle(channel: IpcChannel, handler: Handler, denied?: () => unknown): void {
  ipcMain.handle(channel, (event, ...args) => {
    if (!isTrustedSender(channel, event)) {
      if (denied) return denied();
      throw new Error("IPC sender not permitted");
    }
    return handler(event, ...args);
  });
}
