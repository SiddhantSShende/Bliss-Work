import { useEffect, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { Hourglass, WifiOff } from "lucide-react";
import { useTranslation } from "react-i18next";
import { retryConnectionFailures, useConnectionState } from "../lib/connectionHealth";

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
 */
export function ConnectionNotice() {
  const { t } = useTranslation("common");
  const client = useQueryClient();
  const state = useConnectionState();
  const [visible, setVisible] = useState(false);
  const [retrying, setRetrying] = useState(false);

  useEffect(() => {
    if (state === "ok") return setVisible(false);
    if (state === "slow") return setVisible(true);
    const id = setTimeout(() => setVisible(true), UNREACHABLE_SHOW_AFTER_MS);
    return () => clearTimeout(id);
  }, [state]);

  if (!visible || state === "ok") return null;
  const Icon = state === "slow" ? Hourglass : WifiOff;
  return (
    <div
      role="status"
      className="flex items-center justify-center gap-3 border-b border-warning/30 bg-warning/15 px-4 py-2 text-center text-[13px] text-fg"
    >
      <Icon size={15} className="shrink-0 text-warning" aria-hidden />
      <span>{t(state === "slow" ? "connection.slow" : "connection.unreachable")}</span>
      <button
        type="button"
        disabled={retrying}
        onClick={() => {
          setRetrying(true);
          void retryConnectionFailures(client).finally(() => setRetrying(false));
        }}
        className="font-semibold text-accent hover:underline disabled:opacity-60"
      >
        {t("connection.retryNow")}
      </button>
    </div>
  );
}
