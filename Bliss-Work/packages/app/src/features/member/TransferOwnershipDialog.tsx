import { useEffect, useMemo, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { Trans, useTranslation } from "react-i18next";
import { Button, Input } from "@taskboard/ui";
import { ApiError, type Role } from "@taskboard/shared";
import { useRuntime } from "../../lib/runtime";
import { qk } from "../../lib/queryBridge";
import { Modal } from "../Modal";

/** `crypto.randomUUID` exists only in secure contexts (https / localhost); an
 *  http deployment would otherwise throw when the dialog opens. The id is an
 *  idempotency key, not a secret, so a v4-shaped fallback is fine. */
function newOperationId(): string {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") return crypto.randomUUID();
  return "xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx".replace(/[xy]/g, (c) => {
    const r = (Math.random() * 16) | 0;
    return (c === "x" ? r : (r & 0x3) | 0x8).toString(16);
  });
}

const CONTROL = "w-full rounded-lg border border-border bg-surface px-3 py-2 text-sm text-fg outline-none focus:border-accent-ink";

/**
 * The Owner's only way to step down: pick a successor, choose their own role
 * afterwards, confirm. Two steps in one dialog so the irreversible part is
 * always read before it is sent.
 *
 * The server is the authority on everything here — who is eligible, that the
 * caller is still the Owner, atomicity. This list is only a convenience, which
 * is why a stale pick (the member was suspended meanwhile) comes back as
 * INVALID_OWNERSHIP_SUCCESSOR and sends the user back to the picker.
 *
 * `operationId` is minted once per opening and reused by every retry from it:
 * a timed-out request that did commit is then replayed by the server instead
 * of being applied twice.
 */
export function TransferOwnershipDialog({
  open,
  onClose,
  selfId,
}: {
  open: boolean;
  onClose: () => void;
  selfId: string;
}) {
  const { t } = useTranslation("members");
  const { api } = useRuntime();
  const qc = useQueryClient();
  const [step, setStep] = useState<"pick" | "confirm">("pick");
  const [successorId, setSuccessorId] = useState("");
  const [role, setRole] = useState<Role>("member");
  // The Owner's step-up. Held only in this component's state, cleared whenever
  // the dialog closes or a step-up is refused; never stored or logged.
  const [password, setPassword] = useState("");
  const [otp, setOtp] = useState("");
  const [useBackup, setUseBackup] = useState(false);
  const operationId = useRef("");

  useEffect(() => {
    if (!open) return;
    // One id per user INTENT, not per opening: closing and reopening after an
    // attempt whose outcome is unknown keeps the same id (the server replays the
    // original result instead of transferring twice). It is renewed only after a
    // definite outcome (success, or a refusal that means "choose again").
    if (!operationId.current) operationId.current = newOperationId();
    setStep("pick");
    setSuccessorId("");
    setRole("member");
    setPassword("");
    setOtp("");
    setUseBackup(false);
  }, [open]);

  const { data: members } = useQuery({ queryKey: qk.members, queryFn: () => api.listMembers(), enabled: open });
  const eligible = useMemo(
    () => (members ?? []).filter((m) => m.status === "active" && m.id !== selfId && !m.isOwner),
    [members, selfId],
  );
  const successor = eligible.find((m) => m.id === successorId);
  const roleName = (r: Role) => t(r === "org_admin" ? "members:detail.roleLabel.admin" : "members:detail.roleLabel.member");

  const transfer = useMutation({
    mutationFn: () =>
      api.transferOwnership({
        successorUserId: successorId,
        formerOwnerRole: role,
        operationId: operationId.current,
        stepUp: { password, ...(useBackup ? { backupCode: otp.trim() } : { totpCode: otp.trim() }) },
      }),
    onSuccess: (r) => {
      toast.success(t("members:admin.ownership.toasts.transferred", { name: successor?.displayName ?? "" }));
      if (r.formerOwnerRole === "member") toast.info(t("members:admin.ownership.toasts.signInAgain"));
      qc.invalidateQueries({ queryKey: qk.members });
      qc.invalidateQueries({ queryKey: qk.directory });
      operationId.current = "";
      onClose();
    },
    onError: (e) => {
      const code = e instanceof ApiError ? e.domainCode : undefined;
      if (code === "INVALID_OWNERSHIP_SUCCESSOR") {
        toast.error(t("members:admin.ownership.errors.invalidSuccessor"));
        operationId.current = newOperationId(); // a refusal is a definite outcome: new intent next time
        setStep("pick");
        qc.invalidateQueries({ queryKey: qk.members });
      } else if (code === "SUCCESSOR_MFA_REQUIRED") {
        toast.error(t("members:admin.ownership.errors.successorMfa"));
        setStep("pick");
        qc.invalidateQueries({ queryKey: qk.members });
      } else if (code === "OWNER_MFA_REQUIRED") {
        toast.error(t("members:admin.ownership.errors.ownerMfa"));
      } else if (code === "STEP_UP_REQUIRED" || (e instanceof ApiError && e.status === 401)) {
        toast.error(t("members:admin.ownership.errors.stepUpFailed"));
        setOtp(""); // a verification code is single-use
      } else if (code === "INSUFFICIENT_ROLE_PERMISSIONS") {
        toast.error(t("members:admin.ownership.errors.notOwner"));
        operationId.current = "";
        onClose();
      } else {
        toast.error(e instanceof Error ? e.message : t("members:admin.toasts.actionFailed"));
      }
    },
  });

  const busy = transfer.isPending;
  return (
    <Modal
      open={open}
      onClose={() => !busy && onClose()}
      title={step === "pick" ? t("members:admin.ownership.dialog.title") : t("members:admin.ownership.dialog.confirmTitle")}
    >
      {step === "pick" ? (
        <div className="space-y-4">
          {eligible.length === 0 ? (
            <p className="text-sm text-muted">{t("members:admin.ownership.dialog.noEligible")}</p>
          ) : (
            <>
              <label className="block space-y-1 text-sm font-medium text-fg">
                {t("members:admin.ownership.dialog.successorLabel")}
                <select className={CONTROL} value={successorId} onChange={(e) => setSuccessorId(e.target.value)}>
                  <option value="">{t("members:admin.ownership.dialog.successorPlaceholder")}</option>
                  {eligible.map((m) => (
                    <option key={m.id} value={m.id} disabled={!m.mfaEnrolled}>
                      {m.mfaEnrolled
                        ? t("members:admin.ownership.dialog.option", {
                            name: m.displayName,
                            role: roleName(m.roles.includes("org_admin") ? "org_admin" : "member"),
                          })
                        : t("members:admin.ownership.dialog.optionNoMfa", { name: m.displayName })}
                    </option>
                  ))}
                </select>
                <span className="block text-xs font-normal text-muted">{t("members:admin.ownership.dialog.successorMfaHint")}</span>
              </label>
              <label className="block space-y-1 text-sm font-medium text-fg">
                {t("members:admin.ownership.dialog.roleLabel")}
                <select className={CONTROL} value={role} onChange={(e) => setRole(e.target.value as Role)}>
                  <option value="member">{roleName("member")}</option>
                  <option value="org_admin">{roleName("org_admin")}</option>
                </select>
                <span className="block text-xs font-normal text-muted">{t("members:admin.ownership.dialog.roleHint")}</span>
              </label>
            </>
          )}
          <div className="flex justify-end gap-2 pt-2">
            <Button type="button" variant="secondary" onClick={onClose}>
              {t("common:confirmDialog.cancel")}
            </Button>
            <Button type="button" disabled={!successor} onClick={() => setStep("confirm")}>
              {t("members:admin.ownership.dialog.continue")}
            </Button>
          </div>
        </div>
      ) : (
        <div className="space-y-3 text-sm leading-relaxed text-muted">
          <p>
            <Trans
              i18nKey="members:admin.ownership.dialog.confirmIntro"
              values={{ name: successor?.displayName ?? "" }}
              components={{ bold: <strong className="text-fg" /> }}
            />
          </p>
          <p>{t("members:admin.ownership.dialog.confirmAfter")}</p>
          <ul className="list-disc space-y-1 pl-5">
            <li>{t("members:admin.ownership.dialog.confirmNewOwner", { name: successor?.displayName ?? "" })}</li>
            <li>{t("members:admin.ownership.dialog.confirmYourRole", { role: roleName(role) })}</li>
            <li>{t("members:admin.ownership.dialog.confirmNoPrivileges")}</li>
          </ul>
          <p>{t("members:admin.ownership.dialog.confirmIrreversible")}</p>
          <p className="font-medium text-fg">{t("members:admin.ownership.dialog.confirmQuestion")}</p>
          <div className="space-y-2 rounded-xl border border-border p-3">
            <p className="text-xs">{t("members:admin.ownership.dialog.stepUp.intro")}</p>
            <label className="block space-y-1 text-sm font-medium text-fg">
              {t("members:admin.ownership.dialog.stepUp.password")}
              <Input
                type="password"
                autoComplete="current-password"
                value={password}
                onChange={(e) => setPassword(e.target.value)}
              />
            </label>
            <label className="block space-y-1 text-sm font-medium text-fg">
              {useBackup
                ? t("members:admin.ownership.dialog.stepUp.backupCode")
                : t("members:admin.ownership.dialog.stepUp.code")}
              <Input
                type="text"
                inputMode={useBackup ? "text" : "numeric"}
                autoComplete="one-time-code"
                value={otp}
                onChange={(e) => setOtp(e.target.value)}
              />
            </label>
            <button
              type="button"
              className="text-xs text-accent-ink underline"
              onClick={() => {
                setUseBackup((v) => !v);
                setOtp("");
              }}
            >
              {useBackup ? t("members:admin.ownership.dialog.stepUp.useTotp") : t("members:admin.ownership.dialog.stepUp.useBackup")}
            </button>
          </div>
          <div className="flex justify-end gap-2 pt-2">
            <Button type="button" variant="secondary" disabled={busy} onClick={() => setStep("pick")}>
              {t("members:admin.ownership.dialog.back")}
            </Button>
            <Button
              type="button"
              variant="danger"
              loading={busy}
              disabled={!password || !otp.trim()}
              onClick={() => transfer.mutate()}
            >
              {t("members:admin.ownership.dialog.submit")}
            </Button>
          </div>
        </div>
      )}
    </Modal>
  );
}
