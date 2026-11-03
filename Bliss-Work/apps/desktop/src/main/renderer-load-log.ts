import { app, type WebContents } from "electron";
import { appendFile, mkdir } from "node:fs/promises";
import { join } from "node:path";

/** One line per failed main-frame load. Never includes query strings or
 *  fragments: only the error and the (local) URL path are written. */
export function formatLoadFailure(
  code: number,
  description: string,
  url: string,
  now = new Date(),
): string {
  const safeUrl = url.split(/[?#]/)[0];
  return `${now.toISOString()} did-fail-load ${description} (${code}) ${safeUrl}\n`;
}

/**
 * A failed top-level load leaves a black window with an empty DevTools console
 * (0.3.26: ERR_FILE_NOT_FOUND from a disabled file-protocol fuse). Persist it to
 * <userData>/logs/renderer-load.log so the cause is readable on the user's
 * machine without DevTools. ERR_ABORTED (-3) is a normal superseded navigation.
 */
export function logRendererLoadFailures(contents: WebContents): void {
  contents.on("did-fail-load", (_e, code, description, url, isMainFrame) => {
    if (!isMainFrame || code === -3) return;
    const line = formatLoadFailure(code, description, url);
    console.error(`[main] renderer failed to load: ${line.trim()}`);
    const dir = join(app.getPath("userData"), "logs");
    void mkdir(dir, { recursive: true })
      .then(() => appendFile(join(dir, "renderer-load.log"), line))
      .catch(() => undefined);
  });
}
