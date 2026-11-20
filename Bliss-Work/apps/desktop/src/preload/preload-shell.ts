import { ipcRenderer } from "electron";

/** Open an https URL in the system browser. Used for OAuth: Google rejects
 *  embedded webviews, so the consent screen has to leave the app. Main
 *  re-validates the scheme — never trust the renderer with a shell call. */
export const openExternal = (url: string) => ipcRenderer.send("shell:open-external", url);

/** Open an AEIV billing hand-over URL in the system browser. Main re-validates
 *  that the origin is AEIV's (shared/billing-handover.ts) — the renderer is not
 *  trusted with a shell call. */
export const openBillingHandover = (url: string) => ipcRenderer.send("billing:open-handover", url);

/** Fetch a signed attachment URL in MAIN and open the FILE with the OS's
 *  native default app (shell.openPath) — the desktop-native counterpart of
 *  a non-previewable mail attachment's `target="_blank"` "Download" link,
 *  which otherwise routes through openExternal into the system browser.
 *  Main re-validates the URL — never trust the renderer with a fetch + shell
 *  call. See main/attachment-open.ts. */
export const openAttachment = (url: string, fileName: string): Promise<{ ok: boolean; error?: string }> =>
  ipcRenderer.invoke("attachment:open", { url, fileName });
