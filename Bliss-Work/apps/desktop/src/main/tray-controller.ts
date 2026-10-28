import { Menu, Tray } from "electron";
import { mainT } from "./i18n";
import { trayIcon } from "./assets";
import type { StickyManager } from "./sticky-manager";

export interface TrayControllerDeps {
  sticky: StickyManager;
  focusMain(): void;
  quitApp(): void;
}

export interface TrayController {
  create(): void;
  update(): void;
}

export function createTrayController(deps: TrayControllerDeps): TrayController {
  let tray: Tray | null = null;

  function create(): void {
    tray = new Tray(trayIcon());
    update();
    tray.on("click", deps.focusMain);
  }

  function update(): void {
    if (!tray) return;
    const n = deps.sticky.taskCount();
    tray.setToolTip(n ? mainT("tray.tooltipTasks", { count: n }) : mainT("tray.tooltipIdle"));
    tray.setContextMenu(
      Menu.buildFromTemplate([
        { label: mainT("tray.activeTasks", { count: n }), enabled: false },
        { type: "separator" },
        { label: mainT("tray.show"), click: deps.focusMain },
        { label: mainT("tray.quit"), click: deps.quitApp },
      ]),
    );
  }

  return { create, update };
}
