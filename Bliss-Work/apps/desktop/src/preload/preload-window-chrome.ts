import { ipcRenderer } from "electron";

/** Which edge of the main window the native window controls sit on: the OS
 *  draws them over the app's top bar (see MAIN_TITLE_BAR_HEIGHT in main/windows.ts),
 *  at the right on Windows/Linux and the left (traffic lights) on macOS. */
export const windowControlsSide = process.platform === "darwin" ? "left" : "right";

/** Tell main the top bar's resolved colours so the native window-control
 *  overlay matches the active theme. Main ignores it from any window but the
 *  main one and on macOS. */
export const setTitleBarTheme = (theme: { color: string; symbolColor: string }) =>
  ipcRenderer.send("window:title-bar-theme", theme);

/** The page zoom changed: main re-fits the native window controls' height to
 *  the (zoom-scaled) top bar. Carries no value — main reads the factor itself. */
export const syncTitleBarZoom = () => ipcRenderer.send("window:title-bar-zoom");
