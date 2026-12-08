import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Info, TriangleAlert } from "lucide-react";
import { useFeatureControl } from "./FeatureControlProvider";
import { pickText } from "./effective";

const DISMISS_PREFIX = "tb.featureControl.dismissed.";

function dismissed(key: string): boolean {
  try {
    return sessionStorage.getItem(DISMISS_PREFIX + key) === "1";
  } catch {
    return false;
  }
}

function remember(key: string): void {
  try {
    sessionStorage.setItem(DISMISS_PREFIX + key, "1");
  } catch {
    /* in-memory dismissal below still hides it for this render tree */
  }
}

/**
 * Shell strip for (1) the operator's announcement and (2) "a newer version is available". Same visual shape as
 * ConnectionNotice. Text is rendered as TEXT by React (never as markup); the server also refuses markup characters.
 * Dismissal is per browser session and keyed to the notice id / recommended version, so a NEW notice or release shows again.
 */
export function ConfigBanner() {
  const { t, i18n } = useTranslation("featureControl");
  const { notice, version } = useFeatureControl();
  const [, bump] = useState(0);

  const items: { key: string; tone: "info" | "warning"; label?: string; text: string }[] = [];
  if (notice) {
    const text = pickText(notice.text, i18n.language);
    if (text && !dismissed(`n:${notice.id}`)) {
      items.push({ key: `n:${notice.id}`, tone: notice.severity, label: t("notice.label"), text });
    }
  }
  if (version.state === "update_available" && !dismissed(`v:${version.policy?.recommended ?? version.policy?.minimum ?? ""}`)) {
    items.push({
      key: `v:${version.policy?.recommended ?? version.policy?.minimum ?? ""}`,
      tone: "info",
      text: `${pickText(version.policy?.message, i18n.language) ?? t("update.availableTitle")} ${t("update.availableHint")}`,
    });
  }
  if (items.length === 0) return null;
  return (
    <>
      {items.map((it) => {
        const Icon = it.tone === "warning" ? TriangleAlert : Info;
        return (
          <div
            key={it.key}
            role="status"
            data-testid="config-banner"
            className={`flex items-center justify-center gap-3 border-b px-4 py-2 text-center text-[13px] text-fg ${
              it.tone === "warning" ? "border-warning/30 bg-warning/15" : "border-border/60 bg-surface-2"
            }`}
          >
            <Icon size={14} aria-hidden />
            <span>
              {it.label ? <strong className="mr-1">{it.label}:</strong> : null}
              {it.text}
            </span>
            <button
              type="button"
              className="rounded-md px-2 py-0.5 text-xs underline"
              onClick={() => {
                remember(it.key);
                bump((n) => n + 1);
              }}
            >
              {t("buttons.dismiss", { ns: "common" })}
            </button>
          </div>
        );
      })}
    </>
  );
}
