import { useNavigate } from "react-router-dom";
import { useTranslation } from "react-i18next";
import { ChevronLeft, Eye } from "lucide-react";
import { PageHeader } from "@taskboard/ui";
import { MemberTimeline } from "../features/member/MemberTimeline";
import { TrackingStatus } from "../features/member/TrackingStatus";

/**
 * A member's own activity record.
 *
 * The transparency half of the bargain: everything an admin can see about you,
 * you can see about yourself, rendered by the exact same component reading the
 * exact same endpoint. Passing the literal "me" means the server resolves the
 * subject from the caller's token — there is no way for this page to ask for
 * anyone else, and no second code path that could drift from the admin view.
 */
export function MyActivity() {
  const { t } = useTranslation("members");
  const { t: tm } = useTranslation("activityMeasurement");
  const nav = useNavigate();

  return (
    <div className="mx-auto flex h-full w-full max-w-3xl flex-col gap-5 overflow-auto p-5">
      <div>
        <button
          onClick={() => nav("/app/settings")}
          className="mb-3 inline-flex items-center gap-1 rounded-lg px-1.5 py-1 text-sm text-muted transition hover:bg-surface-2 hover:text-fg"
        >
          <ChevronLeft size={16} /> {t("myActivity.settingsBack")}
        </button>
        <PageHeader
          title={t("myActivity.title")}
          subtitle={t("myActivity.subtitle", { brand: "BlissWork" })}
        />
      </div>

      <section className="space-y-2 rounded-xl border border-border/60 p-4 text-sm text-muted">
        <h3 className="flex items-center gap-2 font-semibold text-fg">
          <Eye size={15} /> {t("myActivity.whatsRecorded")}
        </h3>
        <ul className="list-disc space-y-1 pl-5 leading-relaxed">
          <li>{t("myActivity.bullets.signInOut")}</li>
          <li>{t("myActivity.bullets.appUsage", { brand: "BlissWork" })}</li>
          <li>{tm("disclosure.input")}</li>
          <li>{t("myActivity.bullets.messagesAndTasks")}</li>
          <li>{t("myActivity.bullets.deviceAndLocation")}</li>
        </ul>
        {/* Two different windows, and conflating them would be a lie in one
            direction or the other. Seven days is what anyone can BROWSE; ninety
            is how long the detail is KEPT. Saying only "kept for 90 days" now
            reads as though all of it were on this screen; saying only "7 days"
            would imply the rest had been deleted, and it has not been. */}
        <p className="leading-relaxed">{t("myActivity.retentionNote")}</p>
      </section>

      <TrackingStatus />

      <MemberTimeline userId="me" />
    </div>
  );
}
