import { useEffect, useState } from "react";
import { useNavigate, useSearchParams } from "react-router-dom";
import { useTranslation } from "react-i18next";
import { Button, Input } from "@taskboard/ui";
import { ApiError, isMfaPending } from "@taskboard/shared";
import { toast } from "sonner";
import { useRuntime } from "../lib/runtime";
import { useSession } from "../store/session";
import { broadcastSession } from "../lib/authChannel";
import { AuthLayout, Field } from "./Onboarding";
import { SignupLegalNotice } from "../features/LegalLinks";
import { PasswordField } from "../features/PasswordField";
import { checkPassword } from "../lib/password";

/** Why a link cannot be used — the server's `reason` (verify) / `invite_<reason>` code (accept). Anything it does
 *  not recognise is "unknown", never "expired": saying "expired" about a link that was merely accepted, cancelled
 *  or unreachable is what sent an invited person away from an invitation that had worked. */
type Unusable = "expired" | "revoked" | "accepted" | "superseded" | "unknown";
const UNUSABLE: readonly Unusable[] = ["expired", "revoked", "accepted", "superseded"];
const asUnusable = (reason: string | null | undefined): Unusable =>
  UNUSABLE.find((r) => r === reason) ?? "unknown";

type Verify =
  | { kind: "loading" }
  | { kind: "valid"; email: string; orgName: string }
  | { kind: "unusable"; reason: Unusable }
  | { kind: "unreachable" };

export function InviteAccept() {
  const { t } = useTranslation("auth");
  const { api } = useRuntime();
  const [params] = useSearchParams();
  const token = params.get("token") ?? "";
  const setSession = useSession((s) => s.setSession);
  const nav = useNavigate();

  const [verify, setVerify] = useState<Verify>({ kind: "loading" });
  const [attempt, setAttempt] = useState(0);
  const [busy, setBusy] = useState(false);
  const [form, setForm] = useState({ username: "", displayName: "", password: "" });

  useEffect(() => {
    if (!token) return;
    let cancelled = false;
    setVerify({ kind: "loading" });
    api
      .verifyInvite(token)
      .then((r) => {
        if (cancelled) return;
        setVerify(
          r.valid
            ? { kind: "valid", email: r.email ?? "", orgName: r.orgName ?? "" }
            : { kind: "unusable", reason: asUnusable(r.reason) },
        );
      })
      // A failed CHECK says nothing about the invite: the network, a 429 or a 5xx is not "expired".
      .catch(() => !cancelled && setVerify({ kind: "unreachable" }));
    return () => {
      cancelled = true;
    };
  }, [api, token, attempt]);

  const pwOk = checkPassword(form.password).ok;

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (busy) return; // Enter + click, or a double-click, must not send the acceptance twice
    if (!pwOk) return toast.error(t("inviteAccept.errors.passwordPolicy"));
    setBusy(true);
    try {
      const s = await api.acceptInvite({ token, ...form });
      // An existing identity with MFA enrolled gets the same challenge /login
      // would: the membership is created, and the challenge signs them into it.
      // `replace`, so Back from the challenge/app does not land on a link that is now an ACCEPTED one.
      if (isMfaPending(s)) {
        nav("/mfa-challenge", { state: { ...s, joinOrgId: s.joinedOrgId ?? undefined }, replace: true });
        return;
      }
      setSession({ user: s.user, accessToken: s.accessToken, expiresIn: s.expiresIn });
      broadcastSession(s);
      nav("/app", { replace: true });
    } catch (err) {
      const code = err instanceof ApiError ? (err.domainCode ?? "") : "";
      if (code.startsWith("invite_")) {
        // The server says exactly why: show that page rather than a vague toast.
        setVerify({ kind: "unusable", reason: asUnusable(code.slice("invite_".length)) });
      } else if (!(err instanceof ApiError)) {
        toast.error(t("inviteAccept.errors.couldNotAcceptInvite"), { description: t("inviteAccept.errors.network") });
      } else if (err.status === 401) {
        toast.error(t("inviteAccept.errors.couldNotAcceptInvite"), { description: t("inviteAccept.errors.wrongPassword") });
      } else if (err.status === 429) {
        toast.error(t("inviteAccept.errors.couldNotAcceptInvite"), { description: t("inviteAccept.errors.tooManyAttempts") });
      } else if (err.status === 409) {
        const taken = /username/i.test(err.message);
        toast.error(t("inviteAccept.errors.couldNotAcceptInvite"), {
          description: t(taken ? "inviteAccept.errors.usernameTaken" : "inviteAccept.errors.alreadyMember"),
        });
      } else if (err.status === 422) {
        toast.error(t("inviteAccept.errors.couldNotAcceptInvite"), { description: t("inviteAccept.errors.passwordPolicy") });
      } else {
        toast.error(t("inviteAccept.errors.couldNotAcceptInvite"), { description: err.message });
      }
    } finally {
      setBusy(false);
    }
  };

  if (!token) return <AuthLayout title={t("inviteAccept.invalid.title")}>{t("inviteAccept.invalid.message")}</AuthLayout>;
  if (verify.kind === "unusable") {
    const key = verify.reason === "unknown" ? "unknown" : verify.reason;
    return (
      <AuthLayout title={t(`inviteAccept.${key}.title`)}>
        <p>{t(`inviteAccept.${key}.message`)}</p>
        {verify.reason === "accepted" && (
          <Button size="lg" className="mt-4 w-full" onClick={() => nav("/login", { replace: true })}>
            {t("inviteAccept.signIn")}
          </Button>
        )}
      </AuthLayout>
    );
  }
  if (verify.kind === "unreachable")
    return (
      <AuthLayout title={t("inviteAccept.unreachable.title")}>
        <p>{t("inviteAccept.unreachable.message")}</p>
        <Button size="lg" className="mt-4 w-full" onClick={() => setAttempt((n) => n + 1)}>
          {t("inviteAccept.retry")}
        </Button>
      </AuthLayout>
    );

  const valid = verify.kind === "valid" ? verify : null;
  return (
    <AuthLayout
      title={t("inviteAccept.joinTitle", { orgName: valid?.orgName ?? "…" })}
      subtitle={valid ? t("inviteAccept.invitedAs", { email: valid.email }) : t("inviteAccept.verifyingInvite")}
    >
      <form onSubmit={submit} className="flex flex-col gap-3.5">
        <Field label={t("inviteAccept.usernameLabel")}>
          <Input value={form.username} onChange={(e) => setForm({ ...form, username: e.target.value })} placeholder={t("inviteAccept.usernamePlaceholder")} required />
        </Field>
        <Field label={t("inviteAccept.displayNameLabel")}>
          <Input value={form.displayName} onChange={(e) => setForm({ ...form, displayName: e.target.value })} placeholder={t("inviteAccept.displayNamePlaceholder")} required />
        </Field>
        <Field label={t("inviteAccept.passwordLabel")}>
          <PasswordField value={form.password} onChange={(v) => setForm({ ...form, password: v })} />
        </Field>
        <Button type="submit" loading={busy} size="lg" disabled={!valid || !pwOk} className="mt-2 w-full">
          {busy ? t("inviteAccept.joining") : t("inviteAccept.joinWorkspace")}
        </Button>
        <SignupLegalNotice />
      </form>
    </AuthLayout>
  );
}
