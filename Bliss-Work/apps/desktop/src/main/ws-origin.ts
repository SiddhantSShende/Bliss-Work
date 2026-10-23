import { WebSocket as NodeWebSocket } from "ws";

/**
 * The Origin the desktop utilityProcess presents when it dials the gateway.
 *
 * ws-gateway refuses a handshake with no Origin (fail closed — see
 * services/ws-gateway/internal/server/server.go isAllowedOrigin), and Node's
 * `ws` client sends none unless told to. A browser/Chromium page always has one;
 * this process is not a page, so it has to say who it is.
 *
 * `file://` is what the packaged renderer itself presents (it is loaded from
 * disk, see windows.ts), and it is one of the three literal desktop forms the
 * gateway's policy already allows in every environment (file://*, app://*,
 * null). Using the renderer's own scheme means no gateway change and no new
 * allowlist entry. The connection is still authenticated by the caller's JWT
 * regardless of Origin, exactly as for the renderer.
 *
 * Do not change this without changing the gateway's allowlist and its
 * origin_test.go in the same release.
 */
export const DESKTOP_WS_ORIGIN = "file://";

/**
 * `ws`'s WebSocket with the desktop Origin always set.
 *
 * WsClient constructs sockets as `new Impl(url)` (the browser signature), so the
 * Origin has to be baked into the class rather than passed per call. A caller
 * cannot override it through `options`: a desktop socket that claims another
 * Origin would just be rejected by the gateway, which is the right outcome.
 */
export class DesktopWebSocket extends NodeWebSocket {
  constructor(address: string | URL, protocols?: string | string[]) {
    super(address, protocols, { origin: DESKTOP_WS_ORIGIN });
  }
}
