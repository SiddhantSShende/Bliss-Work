import { ApiClient } from '@taskboard/shared';
import { isSessionDead, refreshSession } from '@taskboard/app/lib/refresh';
import { useSession } from '@taskboard/app/store/session';
import { config } from '../context/appRuntime';
import { reportChatActionResult } from './chatNotificationNative';
import { runChatAction, type ChatActionDeps, type ChatActionPayload, type SessionState } from './chatActions';

/**
 * The headless JS task behind the notification buttons (registered in index.js as
 * `ChatNotificationAction`, started by android/.../ChatActionService.kt). It runs with no
 * activity and no React tree — also in a process the OS had closed — so it builds its own
 * ApiClient from the SAME `config` (endpoints, refresh-token accessors) and the SAME session store
 * and single-flight `refreshSession` the app uses. Nothing here is a second auth path.
 */

/** Refresh a little early: the request must still be valid when it reaches the server. */
const EXPIRY_MARGIN_MS = 30_000;

let api: ApiClient | null = null;

function getApi(): ApiClient {
  if (!api) {
    api = new ApiClient({
      authBase: config.authBase,
      taskBase: config.taskBase,
      messagingBase: config.messagingBase,
      telemetryBase: config.telemetryBase,
      notificationBase: config.notificationBase,
      graphBase: config.graphBase,
      stickyBase: config.stickyBase,
      presenceBase: config.wsUrl.replace(/^ws/, 'http').replace(/\/ws\/?$/, ''),
      getToken: () => useSession.getState().accessToken,
      // 401 -> one silent refresh + retry, exactly as in the app (ApiClient.req).
      refreshToken: () => refreshSession(config.authBase, config.persistToken, config.getRefreshToken).then((s) => s?.accessToken ?? null),
      // A notification button must come back well inside the native 60s watchdog.
      timeoutMs: 15_000,
    });
  }
  return api;
}

async function ensureSession(): Promise<SessionState> {
  const s = useSession.getState();
  const usable = s.status === 'authed' && !!s.accessToken && (s.expiresAt === null || s.expiresAt - Date.now() > EXPIRY_MARGIN_MS);
  if (usable) return 'ok';
  if (isSessionDead()) return 'auth';
  // Warm process with an expired token, or a cold process with none: the same refresh-token
  // restore SessionBootstrap performs. Single-flight, so it cannot race the app's own refresh.
  if (await refreshSession(config.authBase, config.persistToken, config.getRefreshToken)) return 'ok';
  // Refresh answers null both for "refresh token is dead/absent" and for "network down".
  const stored = await config.getRefreshToken?.().catch(() => null);
  return isSessionDead() || !stored ? 'auth' : 'network';
}

const deps = (): ChatActionDeps => ({
  api: getApi(),
  ensureSession,
  report: reportChatActionResult,
  sleep: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
});

export async function chatNotificationActionTask(data: ChatActionPayload): Promise<void> {
  try {
    await runChatAction(data, deps());
  } catch {
    // runChatAction reports its own failures; this is only a belt for an unexpected throw.
    if (data?.action === 'reply' && data.clientId) reportChatActionResult({ clientId: data.clientId, ok: false, reason: 'unknown' });
  }
}
