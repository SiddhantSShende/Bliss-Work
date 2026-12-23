import { useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { DownloadCloud } from "lucide-react";
import { Button, EmptyState } from "@taskboard/ui";
import { useNavigate } from "react-router-dom";
import { useRuntime } from "../runtime";
import { signOut } from "../signOut";
import { useFeatureControl } from "./FeatureControlProvider";
import { pickText } from "./effective";
import { useNoticeFocus } from "../useNoticeFocus";

/**
 * Below the minimum supported version, with enforcement set to 'restrict': replace the signed-in app with update
 * instructions. Anything else (ok, update available, UNKNOWN version, no configuration, expired cache) renders the app.
 *
 * What stays possible: signing out, and re-checking after an update. What this is NOT: a security boundary. The
 * backend still serves an old client; this controls the experience of a build the operator has chosen to retire.
 * See DESKTOP_OTA_SECURITY.md "version enforcement".
 */
export function UpdateRequiredGate({ children }: { children: ReactNode }) {
  const { version } = useFeatureControl();
  if (version.state !== "update_required") return <>{children}</>;
  return <UpdateRequired />;
}

function UpdateRequired() {
  const { t, i18n } = useTranslation("featureControl");
  const { api, config, ws } = useRuntime();
  const nav = useNavigate();
  const { version, appVersion, refresh } = useFeatureControl();
  const [checking, setChecking] = useState(false);
  const [stillOld, setStillOld] = useState(false);
  const serverMessage = pickText(version.policy?.message, i18n.language);
  const storeUrl = version.policy?.storeUrl ?? null;

  const check = async () => {
    setChecking(true);
    setStillOld(false);
    try {
      await refresh();
    } finally {
      setChecking(false);
      setStillOld(true); // if the gate is still mounted after the refresh, the version is still unsupported
    }
  };

  // This notice REPLACES the app, so there is nothing else to protect: focus goes straight to the first action.
  const gateRef = useNoticeFocus(true, { always: true });

  return (
    <div ref={gateRef} className="flex h-full min-h-screen items-center justify-center bg-bg p-6" role="alertdialog" aria-labelledby="upd-title" data-testid="update-required">
      <div className="flex max-w-lg flex-col items-center gap-4 text-center">
        <EmptyState icon={<DownloadCloud size={26} />} title={t("update.requiredTitle")} hint={serverMessage ?? t("update.requiredBody")} />
        <p id="upd-title" className="sr-only">{t("update.requiredTitle")}</p>
        <p className="text-sm text-muted">{t("update.steps")}</p>
        {appVersion && <p className="text-xs text-muted">{t("update.versionLine", { version: appVersion })}</p>}
        {stillOld && !checking && <p role="status" className="text-sm text-warning">{t("update.stillRequired")}</p>}
        <div className="flex flex-wrap items-center justify-center gap-2">
          {storeUrl && (
            <Button size="sm" data-notice-primary onClick={() => window.open(storeUrl, "_blank", "noopener,noreferrer")}>
              {t("update.openStore")}
            </Button>
          )}
          <Button size="sm" variant="subtle" disabled={checking} onClick={() => void check()} data-notice-primary={storeUrl ? undefined : ""}>
            {checking ? t("update.checking") : t("update.checkAgain")}
          </Button>
          <Button
            size="sm"
            variant="subtle"
            onClick={async () => {
              await signOut(api, config, ws);
              nav("/login");
            }}
          >
            {t("update.signOut")}
          </Button>
        </div>
      </div>
    </div>
  );
}
