import { useCallback, useEffect, useId, useState } from "react";
import { Link, useNavigate } from "react-router-dom";
import { Trash2 } from "lucide-react";
import { toast } from "sonner";
import { useTranslation } from "react-i18next";
import { Button, Input } from "@taskboard/ui";
import {
  ACCOUNT_DELETION_CODES,
  ACCOUNT_DELETION_PHRASE,
  AccountDeletionBlocker,
  ApiError,
  type AccountDeletionPreflight,
} from "@taskboard/shared";
import { Modal } from "./Modal";
import { useRuntime } from "../lib/runtime";
import { signOut } from "../lib/signOut";

/**
 * Settings -> Account -> "Delete my account" (Microsoft Store audit finding MSA-10; the privacy policy promises it).
 *
 * The server does the real work and the real checks (password, second factor when MFA is enrolled, the typed phrase,
 * and which workspaces must be handed over or deleted first); this component only collects the credentials, explains the
 * outcome in the person's language, and — on success — signs this client out the way every other sign-out does.
 *
 * Flow: opening the dialog asks the server what blocks the deletion (GET .../preflight). Blocked -> the reasons are shown
 * and there is no form to fill in; otherwise the form asks for the password (+ code if MFA) and the typed phrase.
 * The phrase is also checked here, but only to keep the button disabled until it is right: the server is the authority.
 *
 * Accessibility: the dialog is the shared Modal (labelled, focus-trapped, Escape closes, focus returns to the button);
 * every field has a visible <label>; errors and status are announced through role="alert" / role="status".
 */
type Phase = "loading" | "error" | "blocked" | "form";

const normalise = (s: string) => s.trim().replace(/\s+/g, " ").toUpperCase();

export function DeleteAccountSection() {
  const { t } = useTranslation("accountDeletion");
  const { api, config, ws } = useRuntime();
  const nav = useNavigate();
  const ids = { pw: useId(), code: useId(), confirm: useId() };

  const [open, setOpen] = useState(false);
  const [phase, setPhase] = useState<Phase>("loading");
  const [pre, setPre] = useState<AccountDeletionPreflight | null>(null);
  const [blockers, setBlockers] = useState<AccountDeletionBlocker[]>([]);
  const [password, setPassword] = useState("");
  const [code, setCode] = useState("");
  const [useBackupCode, setUseBackupCode] = useState(false);
  const [typed, setTyped] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const reset = useCallback(() => {
    // Whatever way it closes, the credential must not linger in state.
    setPassword("");
    setCode("");
    setTyped("");
    setUseBackupCode(false);
    setError(null);
    setPre(null);
    setBlockers([]);
    setPhase("loading");
  }, []);

  const check = useCallback(async () => {
    setPhase("loading");
    try {
      const result = await api.accountDeletionPreflight();
      setPre(result);
      setBlockers(result.blockers);
      setPhase(result.canDelete ? "form" : "blocked");
    } catch {
      setPhase("error");
    }
  }, [api]);

  useEffect(() => {
    if (open) void check();
    else reset();
  }, [open, check, reset]);

  const close = () => {
    if (!busy) setOpen(false);
  };

  const phrase = pre?.confirmationPhrase ?? ACCOUNT_DELETION_PHRASE;
  const mfa = pre?.mfaRequired ?? false;
  const ready =
    password.length > 0 && normalise(typed) === phrase && (!mfa || code.trim().length >= 4) && !busy;

  const explain = (err: unknown): string => {
    if (err instanceof ApiError) {
      if (err.status === 429) return t("errors.locked");
      if (err.status === 401) return mfa ? t("errors.wrongCredentials") : t("errors.wrongPassword");
      if (err.domainCode === ACCOUNT_DELETION_CODES.mfaRequired) return t("errors.wrongCredentials");
      if (err.domainCode === ACCOUNT_DELETION_CODES.confirmation) return t("errors.confirmation");
    }
    return t("errors.generic");
  };

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!ready) return;
    setBusy(true);
    setError(null);
    try {
      await api.deleteAccount({
        password,
        ...(mfa ? (useBackupCode ? { backupCode: code.trim() } : { totpCode: code.trim() }) : {}),
        confirmation: typed,
      });
    } catch (err) {
      if (
        err instanceof ApiError &&
        err.status === 409 &&
        err.domainCode === ACCOUNT_DELETION_CODES.blocked
      ) {
        // The situation changed since the preflight (someone left, ownership moved): show the new reasons.
        const parsed = AccountDeletionBlocker.array().safeParse(err.details?.blockers);
        setBlockers(parsed.success ? parsed.data : []);
        setPhase("blocked");
      } else {
        setError(explain(err));
        setPassword("");
        setCode("");
      }
      setBusy(false);
      return;
    }
    // Deleted. Sessions are already dead server-side; this clears everything local the same way any sign-out does.
    toast.success(t("toasts.deleted"));
    setOpen(false);
    // The query cache is cleared by lib/clearCacheOnIdentityChange once the session store empties (signOut does that).
    try {
      await signOut(api, config, ws);
    } finally {
      setBusy(false);
      nav("/login");
    }
  };

  return (
    <>
      <div className="glass flex h-full items-center gap-4 rounded-2xl p-4">
        <div className="flex h-10 w-10 shrink-0 items-center justify-center rounded-xl bg-gradient-to-br from-brand-from/15 to-brand-to/15 text-danger">
          <Trash2 size={18} aria-hidden="true" />
        </div>
        <div className="min-w-0 flex-1">
          <div className="text-sm font-semibold text-fg">{t("section.title")}</div>
          <div className="mt-0.5 text-xs text-muted">{t("section.description")}</div>
        </div>
        <Button variant="danger" size="sm" onClick={() => setOpen(true)}>
          {t("section.button")}
        </Button>
      </div>

      <Modal open={open} onClose={close} title={t("dialog.title")}>
        {phase === "loading" && (
          <p role="status" className="text-sm text-muted">
            {t("dialog.checking")}
          </p>
        )}

        {phase === "error" && (
          <div className="flex flex-col gap-3">
            <p role="alert" className="text-sm text-danger">
              {t("dialog.checkFailed")}
            </p>
            <div className="flex justify-end gap-2">
              <Button type="button" variant="secondary" onClick={close}>
                {t("dialog.cancel")}
              </Button>
              <Button type="button" onClick={() => void check()}>
                {t("dialog.retry")}
              </Button>
            </div>
          </div>
        )}

        {phase === "blocked" && (
          <div className="flex flex-col gap-3">
            <p role="alert" className="text-sm font-medium text-fg">
              {t("blocked.title")}
            </p>
            <ul className="flex list-disc flex-col gap-2 pl-5 text-sm leading-relaxed text-muted">
              {blockers.map((b) => (
                <li key={`${b.orgId}:${b.reason}`}>{t(`blocked.${b.reason}`, { org: b.orgName })}</li>
              ))}
            </ul>
            <p className="text-xs text-muted">{t("blocked.switchHint")}</p>
            <div className="flex justify-end gap-2">
              <Button type="button" variant="secondary" onClick={close}>
                {t("dialog.cancel")}
              </Button>
              <Link to="/app/org" onClick={() => setOpen(false)}>
                <Button type="button">{t("blocked.openOrg")}</Button>
              </Link>
            </div>
          </div>
        )}

        {phase === "form" && (
          <form onSubmit={(e) => void submit(e)} className="flex flex-col gap-3">
            <p className="text-sm leading-relaxed text-muted">{t("dialog.intro")}</p>
            <p className="text-sm leading-relaxed text-muted">{t("dialog.kept")}</p>
            <p className="text-sm leading-relaxed text-muted">{t("dialog.activityHint")}</p>

            <div className="flex flex-col gap-1">
              <label htmlFor={ids.pw} className="text-xs font-medium text-fg">
                {t("dialog.passwordLabel")}
              </label>
              <Input
                id={ids.pw}
                type="password"
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                autoComplete="current-password"
                autoFocus
                required
              />
            </div>

            {mfa && (
              <div className="flex flex-col gap-1">
                <label htmlFor={ids.code} className="text-xs font-medium text-fg">
                  {useBackupCode ? t("dialog.backupCodeLabel") : t("dialog.codeLabel")}
                </label>
                <Input
                  id={ids.code}
                  inputMode={useBackupCode ? "text" : "numeric"}
                  value={code}
                  onChange={(e) => setCode(e.target.value)}
                  autoComplete="one-time-code"
                  required
                />
                <button
                  type="button"
                  onClick={() => {
                    setUseBackupCode((v) => !v);
                    setCode("");
                  }}
                  className="self-start text-xs font-medium text-accent-ink hover:underline"
                >
                  {useBackupCode ? t("dialog.useAuthCode") : t("dialog.useBackupCode")}
                </button>
              </div>
            )}

            <div className="flex flex-col gap-1">
              <label htmlFor={ids.confirm} className="text-xs font-medium text-fg">
                {t("dialog.confirmLabel", { phrase })}
              </label>
              <Input
                id={ids.confirm}
                value={typed}
                onChange={(e) => setTyped(e.target.value)}
                autoComplete="off"
                autoCapitalize="characters"
                spellCheck={false}
                required
              />
            </div>

            {error && (
              <p role="alert" className="text-sm text-danger">
                {error}
              </p>
            )}

            <div className="mt-1 flex justify-end gap-2">
              <Button type="button" variant="secondary" onClick={close} disabled={busy}>
                {t("dialog.cancel")}
              </Button>
              <Button type="submit" variant="danger" loading={busy} disabled={!ready}>
                {t("dialog.submit")}
              </Button>
            </div>
          </form>
        )}
      </Modal>
    </>
  );
}
