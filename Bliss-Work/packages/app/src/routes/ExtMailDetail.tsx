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
import { useEffect } from "react";
import { useNavigate, useParams } from "react-router-dom";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { AlertCircle, Archive, Forward, Loader2, Mail, MailOpen, Reply, ReplyAll, Star, Trash2 } from "lucide-react";
import { toast } from "sonner";
import { useTranslation } from "react-i18next";
import { Avatar, Button } from "@taskboard/ui";
import { useRuntime } from "../lib/runtime";
import { clock, dayLabel } from "../lib/chatFormat";
import { domainCodeOf, extForwardPrefill, extKeys, extReplyPrefill, useExtMail } from "../lib/extMail";
import { SourceBadge } from "../features/extmail/SourceBadge";
import { SandboxedHtml } from "../features/extmail/SandboxedHtml";
import { ExtAttachments } from "../features/extmail/ExtAttachments";

/** Reading pane for /app/mail/ext/:extId — one external message. */
export function ExtMailDetail() {
  const { extId } = useParams<{ extId: string }>();
  if (!extId) return null;
  return <Content id={extId} />;
}

function Content({ id }: { id: string }) {
  const { t } = useTranslation("extmail");
  const { api } = useRuntime();
  const qc = useQueryClient();
  const nav = useNavigate();
  const ext = useExtMail();
  const q = useQuery({ queryKey: extKeys.message(id), queryFn: () => api.extMessage(id), retry: false });
  const m = q.data;
  const account = ext.accounts.find((a) => a.id === m?.accountId);

  const refresh = () => {
    void qc.invalidateQueries({ queryKey: ["extMail"] });
    void qc.invalidateQueries({ queryKey: ["unifiedInbox"] });
  };
  const failure = (e: unknown) => {
    const code = domainCodeOf(e);
    const known: Record<string, string> = {
      unsupported: t("detail.unsupported"),
      stale: t("detail.stale"),
      needs_reauth: t("detail.needsReauth"),
      unreachable: t("detail.unreachable"),
    };
    toast.error(known[code] ?? t("detail.actionFailed"));
  };

  const flag = useMutation({
    mutationFn: ({ f, v }: { f: "read" | "star"; v: boolean }) => api.setExtMessageFlag(id, f, v),
    onSuccess: refresh,
    onError: failure,
  });
  const move = useMutation({
    mutationFn: (a: "archive" | "trash") => api.moveExtMessage(id, a),
    onSuccess: (_d, a) => {
      toast.success(a === "archive" ? t("detail.archived") : t("detail.trashed"));
      refresh();
      nav("/app/mail/all", { replace: true });
    },
    onError: failure,
  });

  // Opening a message reads it — at the provider first, so the mark is real.
  useEffect(() => {
    if (m && !m.isRead) flag.mutate({ f: "read", v: true });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [m?.id]);

  if (q.isLoading)
    return (
      <Centered>
        <Loader2 size={18} className="animate-spin text-accent-ink" />
        <span>{t("detail.loading")}</span>
      </Centered>
    );
  if (q.isError || !m)
    return (
      <Centered>
        <AlertCircle size={18} className="text-danger" />
        <span>{t("detail.loadError")}</span>
        <Button size="sm" variant="ghost" onClick={() => void q.refetch()}>
          {t("list.retry")}
        </Button>
      </Centered>
    );

  const mailbox = m.accountEmail ?? account?.email ?? "";
  const who = m.from.name || m.from.address;
  const caps = account?.capabilities;
  const canAnswer = !!account && account.status === "active" && account.capabilities.send;
  const reply = (all: boolean) => nav("/app/mail/ext-compose", { state: extReplyPrefill(m, all, mailbox) });

  return (
    <div className="@container flex h-full flex-col">
      <div className="flex shrink-0 flex-wrap items-center gap-1.5 border-b border-border/60 px-3 py-2">
        {canAnswer && (
          <>
            <Button size="sm" variant="secondary" onClick={() => reply(false)}>
              <Reply size={14} /> {t("detail.reply")}
            </Button>
            {m.to.length + m.cc.length > 1 && (
              <Button size="sm" variant="secondary" onClick={() => reply(true)}>
                <ReplyAll size={14} /> {t("detail.replyAll")}
              </Button>
            )}
            <Button size="sm" variant="secondary" onClick={() => nav("/app/mail/ext-compose", { state: extForwardPrefill(m) })}>
              <Forward size={14} /> {t("detail.forward")}
            </Button>
          </>
        )}
        <span className="flex-1" />
        <Button size="sm" variant="ghost" title={m.isRead ? t("detail.markUnread") : t("detail.markRead")} aria-label={m.isRead ? t("detail.markUnread") : t("detail.markRead")} onClick={() => flag.mutate({ f: "read", v: !m.isRead })}>
          {m.isRead ? <Mail size={14} /> : <MailOpen size={14} />}
        </Button>
        <Button size="sm" variant="ghost" title={m.isStarred ? t("detail.unstar") : t("detail.star")} aria-label={m.isStarred ? t("detail.unstar") : t("detail.star")} onClick={() => flag.mutate({ f: "star", v: !m.isStarred })}>
          <Star size={14} fill={m.isStarred ? "currentColor" : "none"} />
        </Button>
        {/* Only actions this mailbox can really perform are offered. */}
        {caps?.archive && m.folder !== "archive" && (
          <Button size="sm" variant="ghost" title={t("detail.archive")} aria-label={t("detail.archive")} onClick={() => move.mutate("archive")} loading={move.isPending && move.variables === "archive"}>
            <Archive size={14} />
          </Button>
        )}
        {caps?.trash && m.folder !== "trash" && (
          <Button size="sm" variant="ghost" title={t("detail.trash")} aria-label={t("detail.trash")} onClick={() => move.mutate("trash")} loading={move.isPending && move.variables === "trash"}>
            <Trash2 size={14} />
          </Button>
        )}
      </div>

      <div className="min-h-0 flex-1 overflow-auto">
        <div className="mx-auto w-full max-w-3xl px-4 py-4 sm:px-6 sm:py-6">
          <div className="mb-3 flex items-center gap-2">
            <SourceBadge source="EXTERNAL" account={mailbox} />
          </div>
          <h1 className="text-lg font-semibold leading-snug tracking-tight text-fg sm:text-xl">{m.subject || t("list.noSubject")}</h1>
          <div className="mt-4 flex items-start gap-3">
            <Avatar name={who || "?"} size="lg" />
            <div className="min-w-0 flex-1">
              <div className="flex items-start justify-between gap-3">
                <div className="min-w-0">
                  <div className="truncate text-sm font-semibold text-fg">{who || t("list.unknownSender")}</div>
                  {m.from.address && m.from.address !== who && <div className="truncate text-xs text-muted">{m.from.address}</div>}
                </div>
                <div className="shrink-0 text-right text-xs tabular-nums text-muted">
                  <div>{clock(m.receivedAt)}</div>
                  <div className="mt-0.5">{dayLabel(m.receivedAt)}</div>
                </div>
              </div>
              <div className="mt-1.5 space-y-0.5 text-xs">
                <Line label={t("detail.to")} people={m.to} />
                <Line label={t("detail.cc")} people={m.cc} />
              </div>
            </div>
          </div>

          <div className="mt-6">
            {m.bodyState === "headers_only" && <Note text={t("detail.headersOnly")} />}
            {m.bodyState === "failed" && <Note text={t("detail.bodyFailed")} />}
            {m.bodyHtml ? (
              <>
                <SandboxedHtml messageId={m.id} html={m.bodyHtml} attachments={m.attachments} />
                <p className="mt-2 text-[11px] text-muted">{t("detail.htmlNote")}</p>
              </>
            ) : m.bodyText ? (
              <div className="whitespace-pre-wrap break-words text-[15px] leading-relaxed text-fg">{m.bodyText}</div>
            ) : (
              m.bodyState === "full" && <span className="text-muted">{t("detail.noBody")}</span>
            )}
          </div>
          <ExtAttachments messageId={m.id} attachments={m.attachments} />
        </div>
      </div>
    </div>
  );
}

function Line({ label, people }: { label: string; people: { name: string; address: string }[] }) {
  if (people.length === 0) return null;
  return (
    <div className="flex gap-1.5">
      <span className="w-6 shrink-0 text-muted">{label}</span>
      <span className="min-w-0 break-words text-fg/90">{people.map((p) => (p.name ? `${p.name} <${p.address}>` : p.address)).join(", ")}</span>
    </div>
  );
}

function Note({ text }: { text: string }) {
  return (
    <div role="note" className="mb-3 rounded-lg bg-warning/10 px-3 py-2 text-xs text-warning">
      {text}
    </div>
  );
}

function Centered({ children }: { children: React.ReactNode }) {
  return <div className="flex h-full flex-col items-center justify-center gap-2 text-sm text-muted">{children}</div>;
}
