import { useEffect, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { Hourglass, ServerCrash, WifiOff } from "lucide-react";
import { useTranslation } from "react-i18next";
import { retryConnectionFailures, useConnectionState } from "../lib/connectionHealth";
import { useAuthPhase } from "../lib/authPhase";
import { refreshSession, resetRefreshCooldown } from "../lib/refresh";
import { useRuntimeOptional } from "../lib/runtime";

/** A single dropped request is a blip the retry already covers; only a connection
 *  failure that is still there after this is worth a banner. (Timeouts need no
 *  grace: by the time one is reported the user has already waited 30 s.) */
const UNREACHABLE_SHOW_AFTER_MS = 1_200;

/**
 * "Can't reach the server" / "The server is slow to respond" strip with a
 * Retry-now button, for every module at once. Same shape as the verify-email
 * banner beside it, so it reads as part of the shell rather than as one screen's
 * problem. Which sentence it shows is decided by lib/connectionHealth: it only
 * says "can't reach" when requests really got no response, never for a lone
 * timeout.
 *
 * It also carries the one mid-session "the auth service is not answering (503)"
 * state. That is deliberately a notice and nothing more: the session is intact,
 * the route is unchanged, and nobody is sent to sign in (see lib/authPhase).
 */
export function ConnectionNotice() {
  const { t } = useTranslation("common");
  const client = useQueryClient();
  const config = useRuntimeOptional()?.config;
  const state = useConnectionState();
  const authUnavailable = useAuthPhase() === "TEMPORARILY_UNAVAILABLE";
  const [visible, setVisible] = useState(false);
  const [retrying, setRetrying] = useState(false);

  useEffect(() => {
    if (state === "ok") return setVisible(false);
    if (state === "slow") return setVisible(true);
    const id = setTimeout(() => setVisible(true), UNREACHABLE_SHOW_AFTER_MS);
    return () => clearTimeout(id);
  }, [state]);

  // A dropped connection or slow server is the more fundamental message, so it wins
  // when both hold; the auth notice stands alone otherwise.
  const showAuth = authUnavailable && (!visible || state === "ok");
  if (!showAuth && (!visible || state === "ok")) return null;
  const Icon = showAuth ? ServerCrash : state === "slow" ? Hourglass : WifiOff;
  const message = showAuth ? "connection.unavailableTitle" : state === "slow" ? "connection.slow" : "connection.unreachable";
  return (
    <div
      role="status"
      className="flex items-center justify-center gap-3 border-b border-warning/30 bg-warning/15 px-4 py-2 text-center text-[13px] text-fg"
    >
      <Icon size={15} className="shrink-0 text-warning" aria-hidden />
      <span>{t(message)}</span>
      <button
        type="button"
        disabled={retrying}
        onClick={() => {
          setRetrying(true);
          // A decision to ask again now: do not let the outage backoff answer for us.
          if (showAuth) {
            resetRefreshCooldown();
            if (config) void refreshSession(config.authBase, config.persistToken, config.getRefreshToken);
          }
          void retryConnectionFailures(client).finally(() => setRetrying(false));
        }}
        className="font-semibold text-accent-ink hover:underline disabled:opacity-60"
      >
        {t("connection.retryNow")}
      </button>
    </div>
  );
}
