import { ipcRenderer } from "electron";
import type { PinResult } from "@taskboard/shared";

/** Pin an acknowledged task to the desktop as a locked sticky note. Resolves
 *  with the authoritative pinned set and any refusal reason so the renderer
 *  never optimistically lies about pin state. */
export const pinTask = (taskId: string): Promise<PinResult> => ipcRenderer.invoke("task:pin", taskId);

/** Task ids currently pinned to the desktop (source of truth = main process
 *  sticky-state.json). The renderer hydrates the Pin button from this. */
export const listPinned = (): Promise<string[]> => ipcRenderer.invoke("task:list-pinned");
