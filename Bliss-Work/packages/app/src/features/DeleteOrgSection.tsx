import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { AlertTriangle, Loader2 } from "lucide-react";
import { toast } from "sonner";
import { Trans, useTranslation } from "react-i18next";
import { Button, Input } from "@taskboard/ui";
import { useRuntime } from "../lib/runtime";
import { qk } from "../lib/queryBridge";
import { useSession } from "../store/session";

/**
 * Delete this workspace — the destructive end of the Organizations screen.
 *
 * The QA report asked for an org to be deleted automatically once its last
 * member was removed. This is the deliberate alternative; the reasoning lives
 * in services/auth-svc/app/routes/org_lifecycle.py, and the short version is
 * that member removal is reversible and destruction is not.
 *
 * Three things make this hard to do by accident, and each is here on purpose:
 * the slug has to be typed exactly, the deletion does not take effect for a
 * grace period, and only the Owner can start or cancel it (the server decides;
 * this component just doesn't offer a form it would refuse).
 */
export function DeleteOrgSection() {
  const { t, i18n } = useTranslation("org");
  const { api } = useRuntime();
  const qc = useQueryClient();
  const [confirm, setConfirm] = useState("");
  const [open, setOpen] = useState(false);

  const me = useSession((st) => st.user);
  const { data: org, isLoading } = useQuery({ queryKey: qk.org, queryFn: () => api.org() });

  const request = useMutation({
    mutationFn: () => api.requestOrgDelete(confirm.trim()),
    onSuccess: () => {
      // Every session in the org was just revoked server-side, so this refetch
      // is the last thing this client will successfully do. Telling the user
      // that plainly beats letting the next click fail with a bare 401.
      toast.success(t("org:deleteOrgSection.toasts.scheduledTitle"), {
        description: t("org:deleteOrgSection.toasts.scheduledDescription"),
      });
      void qc.invalidateQueries({ queryKey: qk.org });
      setConfirm("");
      setOpen(false);
    },
    onError: (e) => toast.error(t("org:deleteOrgSection.toasts.scheduleFailedTitle"), { description: String(e) }),
  });

  const cancel = useMutation({
    mutationFn: () => api.cancelOrgDelete(),
    onSuccess: () => {
      toast.success(t("org:deleteOrgSection.toasts.cancelled"));
      void qc.invalidateQueries({ queryKey: qk.org });
    },
    onError: (e) => toast.error(t("org:deleteOrgSection.toasts.cancelFailedTitle"), { description: String(e) }),
  });

  if (isLoading || !org) return null;

  // `ownerUserId` is absent on a server that predates Owner governance; only a
  // server that SAYS who the owner is lets us conclude "not you".
  if (org.ownerUserId !== undefined && org.ownerUserId !== me?.id) {
    return (
      <section className="rounded-2xl border border-border/60 p-5">
        <p className="text-sm text-muted">
          {org.purgeAfter ? t("org:deleteOrgSection.ownerOnly.pendingMessage") : t("org:deleteOrgSection.ownerOnly.message")}
        </p>
      </section>
    );
  }

  if (org.purgeAfter) {
    const when = new Date(org.purgeAfter);
    return (
      <section className="rounded-2xl border border-danger/40 bg-danger-soft/40 p-5">
        <h2 className="mb-2 flex items-center gap-2 text-sm font-semibold text-danger">
          <AlertTriangle size={16} /> {t("org:deleteOrgSection.scheduled.heading")}
        </h2>
        <p className="mb-3 text-sm text-muted">
          <Trans
            i18nKey="org:deleteOrgSection.scheduled.message"
            values={{ orgName: org.name, when: when.toLocaleString(i18n.language) }}
            components={{ bold: <strong className="text-fg" /> }}
          />
        </p>
        <Button
          variant="subtle"
          size="sm"
          disabled={cancel.isPending}
          onClick={() => cancel.mutate()}
        >
          {cancel.isPending ? <Loader2 size={14} className="animate-spin" /> : null}
          {t("org:deleteOrgSection.scheduled.cancelButton")}
        </Button>
      </section>
    );
  }

  return (
    <section className="rounded-2xl border border-danger/30 p-5">
      {/* Formatting intentionally swapped between this heading and the
          openButton below (position/content/behavior unchanged either way):
          the heading now wears the button's old pill-chip look, and the
          button now wears the heading's old plain danger-text look. */}
      <h2 className="mb-2 inline-flex h-8 items-center gap-2 rounded-xl bg-accent-soft px-3 text-[13px] font-medium tracking-[-0.01em] text-accent-ink">
        <AlertTriangle size={16} /> {t("org:deleteOrgSection.dangerZone.heading")}
      </h2>
      {!open ? (
        <>
          <p className="mb-3 text-sm text-muted">
            {t("org:deleteOrgSection.dangerZone.description")}
          </p>
          <Button
            variant="ghost"
            size="sm"
            className="h-auto gap-2 px-0 text-sm font-semibold text-danger hover:bg-transparent hover:text-danger"
            onClick={() => setOpen(true)}
          >
            {t("org:deleteOrgSection.dangerZone.openButton")}
          </Button>
        </>
      ) : (
        <>
          <p className="mb-3 text-sm text-muted">
            <Trans
              i18nKey="org:deleteOrgSection.confirm.instructions"
              values={{ slug: org.slug }}
              components={{ code: <code className="rounded bg-surface-2 px-1.5 py-0.5 text-xs text-fg" /> }}
            />
          </p>
          <div className="flex flex-wrap items-center gap-2">
            <Input
              className="h-9 max-w-xs"
              value={confirm}
              placeholder={org.slug ?? ""}
              onChange={(e) => setConfirm(e.target.value)}
              aria-label={t("org:deleteOrgSection.confirm.ariaLabel")}
            />
            {/* Checked here for feedback only — the server checks it too, and
                that check is the one that counts. */}
            <Button
              variant="subtle"
              size="sm"
              disabled={request.isPending || confirm.trim() !== (org.slug ?? "")}
              onClick={() => request.mutate()}
            >
              {request.isPending ? <Loader2 size={14} className="animate-spin" /> : null}
              {t("org:deleteOrgSection.confirm.deleteButton")}
            </Button>
            <Button variant="ghost" size="sm" onClick={() => { setOpen(false); setConfirm(""); }}>
              {t("org:deleteOrgSection.confirm.cancelButton")}
            </Button>
          </div>
        </>
      )}
    </section>
  );
}
