/*
 * DEFERRED FEATURE — BLISSWORK EXTERNAL MAIL V2
 *
 * Intentionally retained for future Google/Microsoft SSO email integration.
 * External Mail is temporarily disabled.
 *
 * DO NOT DELETE as dead code.
 * Preserve associated components, services, hooks, interfaces and types.
 * Reactivation requires approved External Mail V2 implementation.
 * See docs/architecture/DEFERRED_EXTERNAL_MAIL_V2.md.
 */
import { Link } from "react-router-dom";
import { Inbox, Building2, Globe2, Settings2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useExtMail } from "../../lib/extMail";
import { setMailAccount, setMailSource, useMailSource, type MailSourceFilter } from "../../lib/extMailPrefs";

const SOURCES: { key: MailSourceFilter; icon: typeof Inbox }[] = [
  { key: "all", icon: Inbox },
  { key: "internal", icon: Building2 },
  { key: "external", icon: Globe2 },
];

/**
 * The part of the folder column that external mail adds: which mail the list
 * shows (All / Internal / External), which connected mailbox, and the way into
 * managing them. Renders NOTHING when external mail is off for the deployment,
 * so the folder column is exactly what it was before.
 */
export function ExtMailNav() {
  const { t } = useTranslation("extmail");
  const ext = useExtMail();
  const { source, accountId } = useMailSource(ext.accounts.length > 0);
  if (!ext.enabled) return null;

  return (
    <section className="shrink-0 border-t border-border/60 px-2 pb-2 pt-3" aria-label={t("source.label")}>
      <div role="radiogroup" aria-label={t("source.label")} className="grid grid-cols-3 gap-1 rounded-xl bg-surface-2/70 p-1">
        {SOURCES.map(({ key, icon: Icon }) => {
          const active = key === source;
          return (
            <button
              key={key}
              type="button"
              role="radio"
              aria-checked={active}
              onClick={() => setMailSource(key)}
              title={t(`source.${key}`)}
              className={`flex min-w-0 flex-col items-center gap-0.5 rounded-lg px-1 py-1.5 text-[10.5px] font-semibold leading-tight transition-colors ${
                active ? "bg-surface text-fg shadow-sm" : "text-muted hover:text-fg"
              }`}
            >
              <Icon size={14} className={active ? "text-accent-ink" : undefined} />
              <span className="w-full truncate text-center">{t(`source.${key}`)}</span>
            </button>
          );
        })}
      </div>

      {ext.accounts.length > 0 && source !== "internal" && (
        <ul className="mt-2 space-y-0.5">
          <li>
            <AccountRow active={!accountId} label={t("nav.allAccounts")} onClick={() => setMailAccount(null)} />
          </li>
          {ext.accounts.map((a) => (
            <li key={a.id}>
              <AccountRow
                active={accountId === a.id}
                label={a.email}
                dot={a.status === "active" ? "ok" : a.status === "needs_reauth" || a.status === "error" ? "bad" : "idle"}
                onClick={() => setMailAccount(a.id)}
              />
            </li>
          ))}
        </ul>
      )}

      <Link
        to="/app/mail/accounts"
        className="mt-2 flex items-center gap-2 rounded-lg px-2 py-1.5 text-xs font-medium text-muted transition-colors hover:bg-surface-2 hover:text-fg"
      >
        <Settings2 size={13} /> {t("nav.manage")}
      </Link>
    </section>
  );
}

function AccountRow({
  active,
  label,
  dot,
  onClick,
}: {
  active: boolean;
  label: string;
  dot?: "ok" | "bad" | "idle";
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      aria-pressed={active}
      className={`flex w-full items-center gap-2 rounded-lg px-2 py-1.5 text-left text-xs transition-colors ${
        active ? "bg-accent-soft font-semibold text-fg" : "text-fg/80 hover:bg-surface-2"
      }`}
    >
      {dot && (
        <span
          aria-hidden
          className={`h-1.5 w-1.5 shrink-0 rounded-full ${dot === "ok" ? "bg-success" : dot === "bad" ? "bg-danger" : "bg-muted"}`}
        />
      )}
      <span className="min-w-0 flex-1 truncate">{label}</span>
    </button>
  );
}
