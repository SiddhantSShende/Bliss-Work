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
import { useState } from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { AlertTriangle, CheckCircle2, Globe2, Loader2, Mail, PauseCircle, Plug, RefreshCw, Trash2 } from "lucide-react";
import { toast } from "sonner";
import { useTranslation } from "react-i18next";
import type { ExtAccountDTO } from "@taskboard/shared";
import { Button } from "@taskboard/ui";
import { useRuntime } from "../lib/runtime";
import { domainCodeOf, extKeys, useExtMail } from "../lib/extMail";
import { relTime } from "../features/ListPane";

const FIELD =
  "w-full rounded-lg border border-border bg-surface px-2.5 py-1.5 text-sm text-fg placeholder:text-muted focus:outline-none focus:ring-2 focus:ring-accent-ink";

function bytesLabel(n: number): string {
  if (n < 1024 * 1024) return `${Math.max(1, Math.round(n / 1024))} KB`;
  if (n < 1024 * 1024 * 1024) return `${(n / 1024 / 1024).toFixed(1)} MB`;
  return `${(n / 1024 / 1024 / 1024).toFixed(2)} GB`;
}

const codeOf = domainCodeOf;

/** The catalog key for a failed request's machine code; `generic` when there is none. */
const errKey = (code: string, known: readonly string[]) => (known.includes(code) ? `accounts.errors.${code}` : "accounts.errors.generic");
const DETAILS = ["auth_failed", "tls_failed", "blocked_host", "unreachable", "token_unavailable", "timeout", "interrupted", "decrypt_failed", "internal_error", "folder_failed", "quota_exceeded", "host_busy", "org_quota_exceeded", "account_quota_exceeded", "entitlement_check_failed"];
const PAUSED = ["plan_required", "org_suspended", "owner_inactive", "entitlement_unverified"];
const ERR_CODES = ["auth_failed", "tls_failed", "blocked_host", "unreachable", "plan_required", "already_connected", "limit_reached", "rate_limited", "not_configured"] as const;

/**
 * Mailboxes — connect, reconnect and disconnect the accounts whose mail shows up
 * in the unified mailbox. Lives in the reading pane of /app/mail, not a separate
 * app. What is offered follows the org's plan and what the deployment has set up;
 * an option that cannot work is shown disabled WITH the reason, never hidden and
 * never left to fail after a click.
 */
export function ExtMailAccounts() {
  const { t } = useTranslation("extmail");
  const { api } = useRuntime();
  const qc = useQueryClient();
  const ext = useExtMail();
  const [showImap, setShowImap] = useState(false);
  const refresh = () => void qc.invalidateQueries({ queryKey: extKeys.accounts });

  const oauth = useMutation({
    mutationFn: ({ provider, accountId }: { provider: "gmail" | "microsoft"; accountId?: string }) =>
      api.startExtOAuth(provider, { accountId, redirectAfter: "/app/mail/accounts" }),
    // Hand the browser to the provider; it comes back through the server's callback.
    onSuccess: (r) => window.location.assign(r.url),
    onError: (e) => toast.error(t(errKey(codeOf(e), ERR_CODES))),
  });

  if (!ext.enabled) return null;

  const offer = (provider: "gmail" | "microsoft", label: string) => {
    const entitled = ext.entitlements[provider];
    const available = ext.available[provider];
    const note = !entitled ? t("accounts.planRequired") : !available ? t("accounts.notAvailable") : null;
    return (
      <div className="flex flex-col items-start gap-1">
        <Button size="sm" variant="secondary" disabled={!!note || oauth.isPending} loading={oauth.isPending && oauth.variables?.provider === provider} onClick={() => oauth.mutate({ provider })}>
          <Globe2 size={14} /> {label}
        </Button>
        {note && <span className="text-[11px] text-muted">{note}</span>}
      </div>
    );
  };

  return (
    <div className="h-full overflow-auto">
      <div className="mx-auto w-full max-w-2xl px-4 py-5 sm:px-6">
        <h1 className="text-lg font-semibold tracking-tight text-fg">{t("accounts.title")}</h1>
        <p className="mt-1 text-sm text-muted">{t("accounts.intro")}</p>

        <div className="mt-4 flex flex-wrap items-start gap-3">
          {offer("microsoft", t("accounts.connectOutlook"))}
          {offer("gmail", t("accounts.connectGmail"))}
          <div className="flex flex-col items-start gap-1">
            <Button size="sm" variant="secondary" disabled={!ext.entitlements.imap} onClick={() => setShowImap((v) => !v)}>
              <Plug size={14} /> {t("accounts.connectImap")}
            </Button>
            {!ext.entitlements.imap && <span className="text-[11px] text-muted">{t("accounts.planRequired")}</span>}
          </div>
        </div>

        {showImap && ext.entitlements.imap && (
          <ImapForm
            onDone={() => {
              setShowImap(false);
              refresh();
            }}
          />
        )}

        <ul className="mt-6 space-y-3">
          {ext.accounts.length === 0 && <li className="text-sm text-muted">{t("accounts.empty")}</li>}
          {ext.accounts.map((a) => (
            <AccountCard key={a.id} account={a} onChanged={refresh} onOAuth={(p) => oauth.mutate({ provider: p, accountId: a.id })} />
          ))}
        </ul>
      </div>
    </div>
  );
}

function AccountCard({ account: a, onChanged, onOAuth }: { account: ExtAccountDTO; onChanged: () => void; onOAuth: (p: "gmail" | "microsoft") => void }) {
  const { t } = useTranslation("extmail");
  const { api } = useRuntime();
  const [pw, setPw] = useState("");
  const [days, setDays] = useState(String(a.retentionDays));
  const [confirming, setConfirming] = useState(false);

  const ok = a.status === "active";
  const needs = a.status === "needs_reauth" || a.status === "error";
  const fail = (e: unknown) => toast.error(t(errKey(codeOf(e), ERR_CODES)));

  const del = useMutation({
    mutationFn: () => api.disconnectExtAccount(a.id),
    onSuccess: () => {
      toast.success(t("accounts.toast.disconnected"));
      onChanged();
    },
    onError: fail,
  });
  const patch = useMutation({
    mutationFn: (p: { retentionDays?: number; syncEnabled?: boolean }) => api.updateExtAccount(a.id, p),
    onSuccess: () => {
      toast.success(t("accounts.toast.saved"));
      onChanged();
    },
    onError: fail,
  });
  const repass = useMutation({
    mutationFn: () => api.reconnectExtPassword(a.id, pw),
    onSuccess: () => {
      setPw("");
      toast.success(t("accounts.toast.connected"));
      onChanged();
    },
    onError: fail,
  });

  const d = Number(days);
  const dayOk = Number.isInteger(d) && d >= 1 && d <= 3650;

  return (
    <li className="rounded-2xl border border-border/60 bg-surface p-4">
      <div className="flex items-start gap-3">
        <div className="flex h-10 w-10 shrink-0 items-center justify-center rounded-full bg-surface-2 text-muted">
          <Mail size={18} />
        </div>
        <div className="min-w-0 flex-1">
          <div className="truncate text-sm font-semibold text-fg">{a.email}</div>
          <div className="mt-0.5 flex flex-wrap items-center gap-x-2 text-xs text-muted">
            <span className={`inline-flex items-center gap-1 font-medium ${ok ? "text-success" : needs ? "text-danger" : "text-muted"}`}>
              {ok ? <CheckCircle2 size={12} /> : needs ? <AlertTriangle size={12} /> : <PauseCircle size={12} />}
              {t(`accounts.status.${a.status}`)}
            </span>
            <span>{a.provider === "microsoft" ? "Outlook" : a.provider === "gmail" ? "Gmail" : a.imapHost}</span>
            {a.storedBytes ? <span>{t("accounts.storage", { size: bytesLabel(a.storedBytes) })}</span> : null}
            <span>{a.lastSuccessAt ? t("accounts.lastSync", { when: relTime(a.lastSuccessAt) }) : t("accounts.neverSynced")}</span>
          </div>
          {a.pausedReason && PAUSED.includes(a.pausedReason) && (
            <p role="status" className="mt-1 text-xs text-warning">{t(`accounts.paused.${a.pausedReason}`)}</p>
          )}
          {a.statusDetail && (
            <p className="mt-1 text-xs text-muted">{DETAILS.includes(a.statusDetail) ? t(`accounts.detail.${a.statusDetail}`) : ""}</p>
          )}
        </div>
      </div>

      {needs && a.authKind === "oauth" && (
        <div className="mt-3">
          <Button size="sm" onClick={() => onOAuth(a.provider === "gmail" ? "gmail" : "microsoft")}>
            <RefreshCw size={14} /> {t("accounts.reconnect")}
          </Button>
        </div>
      )}
      {needs && a.authKind === "password" && (
        <form
          className="mt-3 flex flex-wrap items-center gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            if (pw) repass.mutate();
          }}
        >
          <input type="password" autoComplete="new-password" value={pw} onChange={(e) => setPw(e.target.value)} placeholder={t("accounts.newPassword")} aria-label={t("accounts.newPassword")} className={`${FIELD} max-w-xs`} />
          <Button size="sm" type="submit" loading={repass.isPending} disabled={!pw}>
            {t("accounts.reconnect")}
          </Button>
        </form>
      )}

      <div className="mt-3 flex flex-wrap items-center gap-3 border-t border-border/50 pt-3 text-xs text-muted">
        <label className="inline-flex items-center gap-1.5">
          {t("accounts.retention")}
          <input
            type="number"
            min={1}
            max={3650}
            value={days}
            onChange={(e) => setDays(e.target.value)}
            onBlur={() => dayOk && d !== a.retentionDays && patch.mutate({ retentionDays: d })}
            aria-invalid={!dayOk}
            className="h-7 w-16 rounded-md border border-border-strong bg-surface px-1.5 text-xs text-fg"
          />
          {t("accounts.days")}
        </label>
        <button type="button" className="font-medium text-fg/80 hover:text-fg" onClick={() => patch.mutate({ syncEnabled: !a.syncEnabled })}>
          {a.syncEnabled ? t("accounts.pauseSync") : t("accounts.resumeSync")}
        </button>
        <span className="flex-1" />
        {confirming ? (
          <span className="inline-flex flex-wrap items-center gap-2 text-fg">
            <span className="max-w-md">{t("accounts.disconnectConfirm", { email: a.email })}</span>
            <Button size="sm" variant="danger" loading={del.isPending} onClick={() => del.mutate()}>
              <Trash2 size={13} /> {t("accounts.disconnect")}
            </Button>
            <Button size="sm" variant="ghost" onClick={() => setConfirming(false)}>
              {t("accounts.cancel")}
            </Button>
          </span>
        ) : (
          <button type="button" className="inline-flex items-center gap-1 font-medium text-danger hover:underline" onClick={() => setConfirming(true)}>
            <Trash2 size={13} /> {t("accounts.disconnect")}
          </button>
        )}
      </div>
    </li>
  );
}

function ImapForm({ onDone }: { onDone: () => void }) {
  const { t } = useTranslation("extmail");
  const { api } = useRuntime();
  const [f, setF] = useState({
    email: "",
    displayName: "",
    username: "",
    password: "",
    imapHost: "",
    imapPort: "993",
    imapSecurity: "tls" as "tls" | "starttls",
    smtpHost: "",
    smtpPort: "465",
    smtpSecurity: "tls" as "tls" | "starttls",
  });
  const set = <K extends keyof typeof f>(k: K, v: (typeof f)[K]) => setF((p) => ({ ...p, [k]: v }));
  const connect = useMutation({
    mutationFn: () =>
      api.connectExtImap({
        email: f.email.trim(),
        displayName: f.displayName.trim() || undefined,
        username: (f.username || f.email).trim(),
        password: f.password,
        imapHost: f.imapHost.trim(),
        imapPort: Number(f.imapPort),
        imapSecurity: f.imapSecurity,
        smtpHost: f.smtpHost.trim(),
        smtpPort: Number(f.smtpPort),
        smtpSecurity: f.smtpSecurity,
      }),
    onSuccess: () => {
      toast.success(t("accounts.toast.connected"));
      onDone();
    },
    onError: (e) => toast.error(t(errKey(codeOf(e), ERR_CODES))),
  });
  const ready = f.email && f.password && f.imapHost && f.smtpHost && Number(f.imapPort) > 0 && Number(f.smtpPort) > 0;

  const sec = (k: "imapSecurity" | "smtpSecurity", port: "imapPort" | "smtpPort") => (
    <select
      value={f[k]}
      aria-label={t("accounts.imap.security")}
      onChange={(e) => {
        const v = e.target.value as "tls" | "starttls";
        set(k, v);
        // The conventional port for the chosen mode; the user can still change it.
        set(port, port === "imapPort" ? (v === "tls" ? "993" : "143") : v === "tls" ? "465" : "587");
      }}
      className={FIELD}
    >
      <option value="tls">{t("accounts.imap.tls")}</option>
      <option value="starttls">{t("accounts.imap.starttls")}</option>
    </select>
  );

  return (
    <form
      className="mt-4 space-y-3 rounded-2xl border border-border/60 bg-surface p-4"
      onSubmit={(e) => {
        e.preventDefault();
        if (ready) connect.mutate();
      }}
    >
      <h2 className="text-sm font-semibold text-fg">{t("accounts.imap.title")}</h2>
      <div className="grid gap-3 sm:grid-cols-2">
        <L label={t("accounts.imap.email")}>
          <input type="email" value={f.email} onChange={(e) => set("email", e.target.value)} className={FIELD} autoComplete="off" required />
        </L>
        <L label={t("accounts.imap.name")}>
          <input value={f.displayName} onChange={(e) => set("displayName", e.target.value)} className={FIELD} maxLength={200} />
        </L>
        <L label={t("accounts.imap.username")}>
          <input value={f.username} onChange={(e) => set("username", e.target.value)} className={FIELD} placeholder={f.email} autoComplete="off" />
        </L>
        <L label={t("accounts.imap.password")}>
          <input type="password" value={f.password} onChange={(e) => set("password", e.target.value)} className={FIELD} autoComplete="new-password" required />
        </L>
        <L label={t("accounts.imap.imapServer")}>
          <input value={f.imapHost} onChange={(e) => set("imapHost", e.target.value)} className={FIELD} placeholder="imap.example.com" autoComplete="off" required />
        </L>
        <div className="grid grid-cols-2 gap-2">
          <L label={t("accounts.imap.security")}>{sec("imapSecurity", "imapPort")}</L>
          <L label={t("accounts.imap.port")}>
            <input inputMode="numeric" value={f.imapPort} onChange={(e) => set("imapPort", e.target.value.replace(/\D/g, ""))} className={FIELD} />
          </L>
        </div>
        <L label={t("accounts.imap.smtpServer")}>
          <input value={f.smtpHost} onChange={(e) => set("smtpHost", e.target.value)} className={FIELD} placeholder="smtp.example.com" autoComplete="off" required />
        </L>
        <div className="grid grid-cols-2 gap-2">
          <L label={t("accounts.imap.security")}>{sec("smtpSecurity", "smtpPort")}</L>
          <L label={t("accounts.imap.port")}>
            <input inputMode="numeric" value={f.smtpPort} onChange={(e) => set("smtpPort", e.target.value.replace(/\D/g, ""))} className={FIELD} />
          </L>
        </div>
      </div>
      <p className="text-[11px] text-muted">{t("accounts.imap.note")}</p>
      <div className="flex justify-end">
        <Button type="submit" size="sm" loading={connect.isPending} disabled={!ready}>
          {connect.isPending ? <Loader2 size={14} className="animate-spin" /> : <Plug size={14} />} {t("accounts.imap.submit")}
        </Button>
      </div>
    </form>
  );
}

function L({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <label className="block space-y-1 text-xs font-medium text-muted">
      <span>{label}</span>
      {children}
    </label>
  );
}
