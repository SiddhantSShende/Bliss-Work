import type { BrowserWindow } from "electron";

/** What `shouldNotify` needs to know about the main window. */
export interface WindowState {
  exists: boolean;
  visible: boolean;
  minimized: boolean;
  focused: boolean;
}

/**
 * OS popups are for when the app is NOT in front of the user: closed to the
 * tray, minimised, or sitting behind whatever they are actually working in.
 * With the window visible and focused they are reading the app itself, and the
 * event is already on screen.
 */
export function shouldNotify(win: WindowState): boolean {
  return !(win.exists && win.visible && !win.minimized && win.focused);
}

export function windowStateOf(win: BrowserWindow | null): WindowState {
  if (!win || win.isDestroyed()) {
    return { exists: false, visible: false, minimized: false, focused: false };
  }
  return {
    exists: true,
    visible: win.isVisible(),
    minimized: win.isMinimized(),
    focused: win.isFocused(),
  };
}
