import { ipcRenderer } from "electron";
import type { ServerEvent, ClientFrame, ControlFrame, WsEventMeta, WsStatus } from "@taskboard/shared";

/** Subscribe to realtime ServerEvents relayed from the utilityProcess. */
export const onWsEvent = (cb: (e: ServerEvent, meta?: WsEventMeta) => void) => {
  // `meta.replayed` distinguishes the connect-time catch-up burst from live
  // traffic. The socket lives in the utilityProcess and the toasts fire here,
  // so the flag has to make the trip.
  const handler = (_: unknown, e: ServerEvent, meta?: WsEventMeta) => cb(e, meta);
  ipcRenderer.on("ws:event", handler);
  return () => ipcRenderer.removeListener("ws:event", handler);
};

/** Subscribe to socket lifecycle changes relayed from the utilityProcess. */
export const onWsStatus = (cb: (status: WsStatus) => void) => {
  const handler = (_: unknown, status: WsStatus) => cb(status);
  ipcRenderer.on("ws:status", handler);
  return () => ipcRenderer.removeListener("ws:status", handler);
};

/** Phase 10 WebRTC signaling, bridged to the ws-process socket: outbound
 *  frames go to main → ws-process; inbound rtc.* frames arrive on "rtc:frame". */
export const rtc = {
  sendFrame: (frame: ClientFrame) => ipcRenderer.send("rtc:send", frame),
  onControl: (cb: (f: ControlFrame) => void) => {
    const handler = (_: unknown, f: ControlFrame) => cb(f);
    ipcRenderer.on("rtc:frame", handler);
    return () => ipcRenderer.removeListener("rtc:frame", handler);
  },
};
