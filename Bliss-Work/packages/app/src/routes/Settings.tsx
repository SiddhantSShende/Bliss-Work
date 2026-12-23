/**
 * Settings page — preferences that aren't part of the user's public identity.
 *
 * Today this is small: theme + a couple of notification toggles + an "about"
 * footer that exposes the build version for support. As we add features
 * (notification cadence, language, time zone, default thread sort) they land
 * here — Profile.tsx stays focused on "how teammates see you".
 *
 * Notification preferences are stored client-side in localStorage for now;
 * when the backend gains a `user_settings` table they should move there so
 * they sync across devices.
 */
import { useEffect, useState } from "react";
import { Bell, BellOff, CreditCard, Eye, EyeOff, Info, Mail, MonitorSmartphone, Palette, RefreshCw, Scale, ShieldCheck } from "lucide-react";
import { toast } from "sonner";
import { useTranslation } from "react-i18next";
import { Button, PageHeader, useTheme, themeName } from "@taskboard/ui";
import { Link } from "react-router-dom";
import { BUILD_SHA } from "../lib/buildInfo";
import { useRuntime } from "../lib/runtime";
import { useSession } from "../store/session";
import { useGoBack } from "../lib/useGoBack";
import { loadDesktopNotifs, saveDesktopNotifs } from "../lib/notificationPrefs";
import { SettingsSupport } from "../features/SettingsSupport";
import { DeleteAccountSection } from "../features/DeleteAccountSection";
import { LegalLinks } from "../features/LegalLinks";
import { SUPPORT_EMAIL, SUPPORT_MAILTO } from "@taskboard/shared";
import { ThemeMenu } from "./SettingsTheme";

const CONTACT_EMAIL = SUPPORT_MAILTO;

export function Settings() {
  const { t } = useTranslation(["settings", "common", "subscription", "legal"]);
  const { theme, customThemeActive } = useTheme();
  const { api, config } = useRuntime();
  const isOrgAdmin = Boolean(useSession((s) => s.user)?.roles.includes("org_admin"));
  const goBack = useGoBack();
  const [desktopNotifs, setDesktopNotifs] = useState(loadDesktopNotifs);

  // The Electron main process raises OS popups for messages/tasks/calls on its
  // own (apps/desktop/src/main/notifier.ts) and has no access to this
  // renderer's localStorage, so the preference is mirrored to it explicitly:
  // once on mount, to cover a value set before this bridge existed, and again
  // on every toggle below.
  useEffect(() => {
    void config.notificationPrefs?.setDesktopEnabled(desktopNotifs);
    // Mount-time sync only — toggleNotifs below handles every later change.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const toggleNotifs = () => {
    const next = !desktopNotifs;
    setDesktopNotifs(next);
    saveDesktopNotifs(next);
    void config.notificationPrefs?.setDesktopEnabled(next);
  };

  // Screenshot/screen-sharing protection — the value lives in the Electron
  // main process (apps/desktop/src/main/screenshot-protection-prefs.ts), not
  // localStorage, so it has to be fetched rather than read synchronously.
  // Defaults to true until that fetch resolves, matching the main process's
  // own "missing preference = enabled" default.
  const [screenshotProtection, setScreenshotProtection] = useState(true);
  useEffect(() => {
    let active = true;
    void config.screenshotProtection?.getEnabled().then((value) => {
      if (active) setScreenshotProtection(value);
    });
    return () => {
      active = false;
    };
  }, [config.screenshotProtection]);

  const toggleScreenshotProtection = () => {
    const next = !screenshotProtection;
    setScreenshotProtection(next);
    void config.screenshotProtection?.setEnabled(next);
  };

  return (
    <div className="flex h-full flex-col">
      <PageHeader
        title={t("settings:header.title")}
        subtitle={t("settings:header.subtitle")}
        onBack={goBack}
      />
      <div className="min-h-0 flex-1 overflow-auto p-6">
        <div className="mx-auto grid max-w-4xl grid-cols-1 gap-4 lg:grid-cols-2">
          <SettingsSupport api={api} />

          <SettingRow
            icon={<Mail size={18} />}
            title={t("settings:contact.title")}
            action={null}
            description={
              <a
                href={CONTACT_EMAIL}
                className="break-all text-accent-ink hover:underline"
              >
                {SUPPORT_EMAIL}
              </a>
            }
          />

          {/* Privacy Policy + Terms of Service (public pages, open in the browser). */}
          <SettingRow
            icon={<Scale size={18} />}
            title={t("legal:settings.title")}
            description={
              <>
                <span className="block">{t("legal:settings.description")}</span>
                <LegalLinks className="mt-1.5 [&_ul]:justify-start" />
              </>
            }
            action={null}
          />

          <SettingRow
            icon={<Palette size={18} />}
            title={t("settings:theme.title")}
            description={t("settings:theme.description", { theme: customThemeActive ? t("settings:theme.custom.label") : themeName(theme) })}
            action={<ThemeMenu />}
          />

          <SettingRow
            icon={<ShieldCheck size={18} />}
            title={t("settings:twoFactor.title")}
            description={t("settings:twoFactor.description")}
            action={
              <Link to="/app/settings/security">
                <Button variant="subtle" size="sm">{t("common:buttons.manage")}</Button>
              </Link>
            }
          />

          <SettingRow
            icon={<MonitorSmartphone size={18} />}
            title={t("settings:activeSessions.title")}
            description={t("settings:activeSessions.description")}
            action={
              <Link to="/app/settings/sessions">
                <Button variant="subtle" size="sm">{t("common:buttons.view")}</Button>
              </Link>
            }
          />

          {/* Permanently discoverable, unlike the dismissible banner: a member
              must always be able to find what is recorded about them. */}
          <SettingRow
            icon={<Eye size={18} />}
            title={t("settings:activity.title")}
            description={t("settings:activity.description", { brand: "BlissWork" })}
            action={
              <Link to="/app/settings/activity">
                <Button variant="subtle" size="sm">{t("common:buttons.view")}</Button>
              </Link>
            }
          />

          <SettingRow
            icon={desktopNotifs ? <Bell size={18} /> : <BellOff size={18} />}
            title={t("settings:desktopNotifications.title")}
            description={
              desktopNotifs
                ? t("settings:desktopNotifications.onDescription")
                : t("settings:desktopNotifications.offDescription")
            }
            action={
              <Button variant="subtle" size="sm" onClick={toggleNotifs}>
                {desktopNotifs ? t("settings:desktopNotifications.turnOff") : t("settings:desktopNotifications.turnOn")}
              </Button>
            }
          />

          {isOrgAdmin && (
            <SettingRow
              icon={<CreditCard size={18} />}
              title={t("subscription:title")}
              description={t("subscription:subtitle")}
              action={
                <Link to="/app/settings/billing">
                  <Button variant="subtle" size="sm">{t("common:buttons.view")}</Button>
                </Link>
              }
            />
          )}

          {config.screenshotProtection && (
            <SettingRow
              icon={screenshotProtection ? <ShieldCheck size={18} /> : <EyeOff size={18} />}
              title={t("settings:screenshotProtection.title")}
              description={
                screenshotProtection
                  ? t("settings:screenshotProtection.onDescription")
                  : t("settings:screenshotProtection.offDescription")
              }
              action={
                <Button variant="subtle" size="sm" onClick={toggleScreenshotProtection}>
                  {screenshotProtection
                    ? t("settings:screenshotProtection.turnOff")
                    : t("settings:screenshotProtection.turnOn")}
                </Button>
              }
            />
          )}

          {/* Self-service account deletion (MSA-10): the privacy policy promises it, so it lives where an account is managed. */}
          <DeleteAccountSection />

          <AboutRow />
        </div>
      </div>
    </div>
  );
}

/**
 * About — which build is this, and is it current?
 *
 * Both halves earned their place. On desktop, an installed app can sit weeks
 * behind the web app with nothing on screen to say so; that is precisely how
 * "the desktop app is missing features" happens, and neither the user nor
 * support could previously tell which build was running. On web, the deployed
 * commit distinguishes "the fix isn't live" from "my browser cached the old
 * bundle" — which look identical otherwise.
 */
function AboutRow() {
  const { t } = useTranslation("settings");
  const { config } = useRuntime();
  const [version, setVersion] = useState<string | null>(null);
  const [checking, setChecking] = useState(false);

  useEffect(() => {
    if (!config.appVersion) return;
    let alive = true;
    config
      .appVersion()
      .then((v) => alive && setVersion(v))
      // A missing version is cosmetic — never let it break the page.
      .catch(() => alive && setVersion(null));
    return () => {
      alive = false;
    };
  }, [config]);

  // The "downloading" toast below promises a restart prompt "when it's
  // ready" — that promise already resolved by the time a background download
  // failure could happen, so this is the only way that failure still reaches
  // the user instead of the download looking silently stuck forever.
  useEffect(() => {
    if (!config.onUpdateCheckFailed) return;
    return config.onUpdateCheckFailed((message) => {
      toast.error(t("settings:about.toasts.updateDownloadFailed"), { description: message });
    });
  }, [config, t]);

  const check = async () => {
    if (!config.checkForUpdates) return;
    setChecking(true);
    try {
      const r = await config.checkForUpdates();
      if (r.status === "downloading" || r.status === "available") {
        toast.success(t("settings:about.toasts.updateDownloading", { version: r.version }), {
          description: t("settings:about.toasts.updateDownloadingDescription"),
        });
      } else if (r.status === "up-to-date") {
        toast.success(t("settings:about.toasts.upToDate"), {
          description: t("settings:about.toasts.upToDateDescription", { version: r.version }),
        });
      } else {
        // 'unsupported' (dev run / Store build) and 'error' both carry a
        // specific message — show it rather than a generic failure.
        toast(r.message ?? t("settings:about.toasts.checkFailedFallback"));
      }
    } finally {
      setChecking(false);
    }
  };

  const description = version
    ? t("settings:about.versionDesktop", { brand: "BlissWork", version })
    : t("settings:about.versionBuild", { brand: "BlissWork", sha: BUILD_SHA });

  return (
    <SettingRow
      icon={<Info size={18} />}
      title={t("settings:about.title")}
      description={description}
      action={
        config.checkForUpdates ? (
          <Button variant="subtle" size="sm" onClick={check} disabled={checking}>
            <RefreshCw size={14} className={checking ? "animate-spin" : undefined} />
            {checking ? t("settings:about.checking") : t("settings:about.checkForUpdates")}
          </Button>
        ) : null
      }
    />
  );
}

function SettingRow({
  icon,
  title,
  description,
  action,
}: {
  icon: React.ReactNode;
  title: string;
  description: React.ReactNode;
  action: React.ReactNode;
}) {
  return (
    <div className="glass flex h-full items-center gap-4 rounded-2xl p-4">
      <div className="flex h-10 w-10 shrink-0 items-center justify-center rounded-xl bg-gradient-to-br from-brand-from/15 to-brand-to/15 text-accent-ink">
        {icon}
      </div>
      <div className="min-w-0 flex-1">
        <div className="text-sm font-semibold text-fg">{title}</div>
        <div className="mt-0.5 text-xs text-muted">{description}</div>
      </div>
      {action}
    </div>
  );
}
