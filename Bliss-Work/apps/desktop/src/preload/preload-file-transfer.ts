import { ipcRenderer } from "electron";

/** Phase 10 disk-backed receiver sink — streams WebRTC chunks to a file in
 *  main (Downloads) instead of buffering a Blob in renderer memory. */
export const fileSink = {
  open: (transferId: string, fileName: string, size: number): Promise<void> =>
    ipcRenderer.invoke("filesink:open", { id: transferId, fileName, size }),
  write: (transferId: string, data: ArrayBuffer): Promise<void> =>
    ipcRenderer.invoke("filesink:write", { id: transferId, data }),
  finish: (transferId: string, expectedSha256: string): Promise<boolean> =>
    ipcRenderer.invoke("filesink:finish", { id: transferId, expectedSha256 }),
  abort: (transferId: string) => ipcRenderer.send("filesink:abort", { id: transferId }),
};

/** Phase 10 sender-side streaming sha256 — the renderer feeds file slices and
 *  main hashes them incrementally so a huge file isn't loaded into memory. */
export const hash = {
  update: (id: string, data: ArrayBuffer): Promise<void> => ipcRenderer.invoke("hash:update", { id, data }),
  digest: (id: string): Promise<string> => ipcRenderer.invoke("hash:digest", { id }),
};
