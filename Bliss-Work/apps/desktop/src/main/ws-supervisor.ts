import { utilityProcess, type UtilityProcess } from "electron";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import type { Endpoints } from "../shared/endpoints";
import { handleWsProcessMessage, type WsBridgeDeps, type WsProcessMessage } from "./ws-bridge";

const here = fileURLToPath(new URL(".", import.meta.url));

export interface WsSupervisorDeps extends WsBridgeDeps {
  endpoints: Endpoints;
  isQuitting(): boolean;
}

let wsProc: UtilityProcess | null = null;
// ws-process crash-recovery state: exponential backoff so a persistently
// crashing child doesn't spin-restart, reset once the child is healthy again.
let wsRestarts = 0;
let wsRestartTimer: NodeJS.Timeout | null = null;

export function postToWsProcess(msg: unknown): void {
  wsProc?.postMessage(msg);
}

export function clearWsRestartTimer(): void {
  if (wsRestartTimer) {
    clearTimeout(wsRestartTimer);
    wsRestartTimer = null;
  }
}

export function startWsProcess(deps: WsSupervisorDeps): void {
  wsProc = utilityProcess.fork(join(here, "ws-process.js"));
  wsProc.postMessage({ type: "config", ...deps.endpoints });

  // Recover from a child crash: realtime events + sticky pushes flow through
  // this utility process, so a silent death would freeze the whole app's live
  // updates. Restart with capped exponential backoff and ask the renderer to
  // re-send the access token so the new child can re-authenticate.
  wsProc.on("exit", (code) => {
    if (deps.isQuitting()) return;
    console.error("[main] ws-process exited", code, "— scheduling restart");
    deps.sendToMain("ws:status", "closed");
    const delay = Math.min(30_000, 1_000 * 2 ** wsRestarts);
    wsRestarts++;
    if (wsRestartTimer) clearTimeout(wsRestartTimer);
    wsRestartTimer = setTimeout(() => {
      wsRestartTimer = null;
      startWsProcess(deps);
      // The new child has no token yet; prompt the renderer to forward it.
      deps.sendToMain("token:request");
    }, delay);
  });

  wsProc.on("message", (m: WsProcessMessage) => {
    // Any inbound message means the child is alive and talking — reset the
    // restart backoff so a later crash again starts from a short delay.
    wsRestarts = 0;
    handleWsProcessMessage(m, deps);
  });
}
