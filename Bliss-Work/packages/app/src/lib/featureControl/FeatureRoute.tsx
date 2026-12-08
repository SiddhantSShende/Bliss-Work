import type { ReactNode } from "react";
import { Navigate, useNavigate } from "react-router-dom";
import { useTranslation } from "react-i18next";
import { Ban } from "lucide-react";
import { Button, EmptyState } from "@taskboard/ui";
import { LANDING_ORDER, LANDING_PATH, type FeatureId } from "./catalogue";
import { useFeature, useFeatureControl } from "./FeatureControlProvider";

/** First landing destination that is switched on, or Settings (never remotely hideable) as the last resort. */
export function firstEnabledLanding(features: Readonly<Record<FeatureId, boolean>>): string {
  const id = LANDING_ORDER.find((f) => features[f]);
  return id ? LANDING_PATH[id]! : "/app/settings";
}

/**
 * Route guard for a remotely-controllable module or feature.
 *
 * PRESENTATION ONLY. This hides a screen; it does not and cannot stop anyone calling the module's API — the backend
 * enforces RBAC and tenant isolation on every request regardless of what this renders.
 *
 * Direct navigation (a bookmark, a notification link, a typed hash) to a disabled route lands here and gets a calm
 * explanation and a way out — never a blank page, a redirect loop or an unhandled error.
 */
export function FeatureRoute({ feature, children }: { feature: FeatureId; children: ReactNode }) {
  const on = useFeature(feature);
  return on ? <>{children}</> : <FeatureUnavailable />;
}

export function FeatureUnavailable() {
  const { t } = useTranslation("featureControl");
  const nav = useNavigate();
  const { features } = useFeatureControl();
  return (
    <div className="flex h-full flex-col items-center justify-center gap-2 p-6" data-testid="feature-unavailable">
      <EmptyState icon={<Ban size={26} />} title={t("unavailable.title")} hint={t("unavailable.hint")} className="py-6" />
      <Button variant="subtle" size="sm" onClick={() => nav(firstEnabledLanding(features), { replace: true })}>
        {t("unavailable.home")}
      </Button>
    </div>
  );
}

/** `/app` index: land on the first module that is on (Analytics, unless it has been switched off). */
export function DefaultLanding() {
  const { features } = useFeatureControl();
  return <Navigate to={firstEnabledLanding(features)} replace />;
}
