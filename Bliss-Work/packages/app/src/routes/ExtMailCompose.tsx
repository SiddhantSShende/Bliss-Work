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
import { useEffect, useMemo, useRef, useState } from "react";
import { Link, useLocation, useNavigate } from "react-router-dom";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { AlertCircle, FileText, Loader2, Paperclip, PauseCircle, Send, X } from "lucide-react";
import { toast } from "sonner";
import { useTranslation } from "react-i18next";
import { isValidMailAddress, splitMailAddresses, type MailAddr, type StagedAttachmentDTO } from "@taskboard/shared";
import { Button } from "@taskboard/ui";
import { useRuntime } from "../lib/runtime";
import { domainCodeOf, isExtAccountUsable, useExtMail, type ExtPrefill } from "../lib/extMail";

const REASONS = ["auth_failed", "rejected", "needs_reauth", "unreachable", "tls_failed", "account_gone", "not_entitled", "temporary", "blocked_host", "generic"];
const MAX_FILES = 10;
const REFUSALS = ["infected", "blocked_type", "type_mismatch", "too_large", "scan_unavailable"];
const POLL_MS = 1500;
const POLL_LIMIT = 20;

const FIELD =
  "w-full rounded-lg border border-border bg-surface px-2.5 py-1.5 text-sm text-fg placeholder:text-muted focus:outline-none focus:ring-2 focus:ring-accent-ink";

function parse(raw: string): { ok: MailAddr[]; bad: string[] } {
  const ok: MailAddr[] = [];
  const bad: string[] = [];
  for (const a of splitMailAddresses(raw)) {
    if (isValidMailAddress(a)) ok.push({ name: "", address: a });
    else bad.push(a);
  }
  return { ok, bad };
}

/**
 * Composer for mail sent through a connected mailbox.
 *
 * Plain-text body; files are uploaded first and each is type-checked and
 * malware-scanned by the server before it is accepted. Sending is asynchronous: the
 * server queues the message durably and a worker delivers it through the member's
 * own SMTP server, so this screen shows the real state (queued → sent / failed /
 * "could not confirm") instead of pretending a request that only queued something
 * finished a delivery. An unconfirmed send is never silently retried: the member
 * decides between sending again and discarding it.
 */
export function ExtMailCompose() {
  const { t } = useTranslation("extmail");
  const { api } = useRuntime();
  const nav = useNavigate();
  const qc = useQueryClient();
  const ext = useExtMail();
  const prefill = (useLocation().state ?? undefined) as ExtPrefill | undefined;

  const usable = useMemo(() => ext.accounts.filter(isExtAccountUsable), [ext.accounts]);
  const [accountId, setAccountId] = useState(prefill?.accountId ?? "");
  const [to, setTo] = useState((prefill?.to ?? []).join(", "));
  const [cc, setCc] = useState((prefill?.cc ?? []).join(", "));
  const [bcc, setBcc] = useState("");
  const [subject, setSubject] = useState(prefill?.subject ?? "");
  const [body, setBody] = useState(prefill?.quoted ?? "");
  const [phase, setPhase] = useState<"edit" | "queued" | "sent" | "failed" | "ambiguous" | "held" | "discarded">("edit");
  const [outId, setOutId] = useState("");
  const [files, setFiles] = useState<StagedAttachmentDTO[]>([]);
  const [scanning, setScanning] = useState(0);
  const [attachErrors, setAttachErrors] = useState<string[]>([]);
  const fileInput = useRef<HTMLInputElement>(null);
  const [reason, setReason] = useState("generic");
  // One key per composer: a double-click or a retried request is the SAME send.
  const key = useRef(crypto.randomUUID());
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);

  useEffect(() => {
    if (!accountId && usable[0]) setAccountId(usable[0].id);
  }, [accountId, usable]);

  const toP = parse(to);
  const ccP = parse(cc);
  const bccP = parse(bcc);
  const anyBad = toP.bad.length + ccP.bad.length + bccP.bad.length > 0;
  const canSend = phase === "edit" && scanning === 0 && !!accountId && toP.ok.length + ccP.ok.length + bccP.ok.length > 0 && !anyBad;

  // Each file is type-checked and malware-scanned by the server BEFORE it is accepted; a
  // refused file never appears in the list, and says why.
  const addFiles = async (list: FileList | null) => {
    if (!list || !accountId) return;
    const room = MAX_FILES - files.length;
    const picked = Array.from(list).slice(0, Math.max(0, room));
    setAttachErrors([]);
    for (const f of picked) {
      setScanning((n) => n + 1);
      try {
        const st = await api.uploadExtAttachment(accountId, f);
        setFiles((cur) => [...cur, st]);
      } catch (e) {
        const code = domainCodeOf(e).replace(/^attachment_/, "");
        const refusal = REFUSALS.includes(code) ? code : code === "quota" ? "quota" : "generic";
        setAttachErrors((cur) => [...cur, t(`compose.attachRefused.${refusal}`, { name: f.name })]);
      } finally {
        setScanning((n) => n - 1);
      }
    }
    if (fileInput.current) fileInput.current.value = "";
  };
  const removeFile = (id: string) => {
    setFiles((cur) => cur.filter((x) => x.id !== id));
    void api.deleteExtAttachment(id).catch(() => undefined);
  };

  const poll = (id: string, n: number) => {
    timer.current = setTimeout(async () => {
      try {
        const s = await api.extOutgoing(id);
        if (s.status === "ambiguous") {
          setPhase("ambiguous");
          return;
        }
        if (s.status === "held") {
          setPhase("held");
          return;
        }
        if (s.status === "sent") {
          setPhase("sent");
          toast.success(t("compose.sent"));
          void qc.invalidateQueries({ queryKey: ["extMail"] });
          nav("/app/mail/all", { replace: true });
          return;
        }
        if (s.status === "failed") {
          setReason(s.error ?? "generic");
          setPhase("failed");
          return;
        }
      } catch {
        /* a blip while polling is not a failed send */
      }
      if (n < POLL_LIMIT) poll(id, n + 1);
    }, POLL_MS);
  };

  const send = useMutation({
    mutationFn: () =>
      api.sendExtMail({
        accountId,
        to: toP.ok,
        cc: ccP.ok,
        bcc: bccP.ok,
        subject,
        bodyText: body,
        replyToMessageId: prefill?.replyToMessageId,
        attachmentIds: files.map((f) => f.id),
        idempotencyKey: key.current,
      }),
    onSuccess: (r) => {
      setOutId(r.outgoingId);
      setPhase("queued");
      poll(r.outgoingId, 0);
    },
    onError: (e) => {
      setReason(domainCodeOf(e) === "needs_reauth" ? "needs_reauth" : "generic");
      setPhase("failed");
    },
  });

  const resolve = useMutation({
    mutationFn: (a: "resend" | "discard") => api.resolveExtSend(outId, a).then(() => a),
    onSuccess: (a) => {
      if (a === "discard") {
        setPhase("discarded");
        return;
      }
      setPhase("queued");
      poll(outId, 0);
    },
    onError: () => setPhase("failed"),
  });

  if (ext.isLoading) return null;
  if (usable.length === 0)
    return (
      <div className="flex h-full flex-col items-center justify-center gap-3 px-6 text-center text-sm text-muted">
        <p>{t("compose.noAccounts")}</p>
        <Link to="/app/mail/accounts" className="font-medium text-accent-ink">
          {t("compose.connect")}
        </Link>
      </div>
    );

  const title = prefill?.kind === "reply" ? t("compose.replyTitle") : prefill?.kind === "forward" ? t("compose.forwardTitle") : t("compose.title");
  return (
    <form
      className="flex h-full flex-col"
      onSubmit={(e) => {
        e.preventDefault();
        if (canSend) send.mutate();
      }}
    >
      <div className="flex shrink-0 items-center justify-between border-b border-border/60 px-4 py-2.5">
        <h1 className="text-sm font-semibold text-fg">{title}</h1>
        <Button type="button" size="sm" variant="ghost" onClick={() => nav(-1)} disabled={phase === "queued"}>
          {t("compose.close")}
        </Button>
      </div>
      {phase === "failed" && (
        <div role="alert" className="flex items-center gap-2 border-b border-border/60 bg-danger/10 px-4 py-2 text-xs text-danger">
          <AlertCircle size={13} className="shrink-0" />
          <span>
            {t("compose.failed")} {t(`compose.failedReason.${REASONS.includes(reason) ? reason : "generic"}`)}
          </span>
        </div>
      )}
      {phase === "ambiguous" && (
        <div role="alert" className="flex flex-wrap items-center gap-2 border-b border-border/60 bg-warning/10 px-4 py-2 text-xs text-warning">
          <AlertCircle size={13} className="shrink-0" />
          <span className="min-w-0 flex-1">{t("compose.ambiguous")}</span>
          <Button type="button" size="sm" variant="secondary" loading={resolve.isPending} onClick={() => resolve.mutate("resend")}>
            {t("compose.resend")}
          </Button>
          <Button type="button" size="sm" variant="ghost" disabled={resolve.isPending} onClick={() => resolve.mutate("discard")}>
            {t("compose.discard")}
          </Button>
        </div>
      )}
      {phase === "held" && (
        <div role="status" className="flex items-center gap-2 border-b border-border/60 bg-accent-soft px-4 py-2 text-xs text-fg">
          <PauseCircle size={13} className="shrink-0" /> {t("compose.held")}
        </div>
      )}
      {phase === "discarded" && (
        <div role="status" className="border-b border-border/60 px-4 py-2 text-xs text-muted">
          {t("compose.discarded")}
        </div>
      )}
      {phase === "queued" && (
        <div role="status" className="flex items-center gap-2 border-b border-border/60 bg-accent-soft px-4 py-2 text-xs text-fg">
          <Loader2 size={13} className="animate-spin" /> {t("compose.queued")}
        </div>
      )}
      <div className="min-h-0 flex-1 space-y-3 overflow-auto px-4 py-3">
        <Row label={t("compose.from")}>
          <select value={accountId} onChange={(e) => setAccountId(e.target.value)} className={FIELD} disabled={phase !== "edit" || files.length > 0}>
            {usable.map((a) => (
              <option key={a.id} value={a.id}>
                {a.displayName ? `${a.displayName} <${a.email}>` : a.email}
              </option>
            ))}
          </select>
        </Row>
        <Row label={t("compose.to")}>
          <input value={to} onChange={(e) => setTo(e.target.value)} className={FIELD} placeholder={t("compose.addressHint")} aria-invalid={toP.bad.length > 0} disabled={phase !== "edit"} autoFocus />
        </Row>
        <Row label={t("compose.cc")}>
          <input value={cc} onChange={(e) => setCc(e.target.value)} className={FIELD} aria-invalid={ccP.bad.length > 0} disabled={phase !== "edit"} />
        </Row>
        <Row label={t("compose.bcc")}>
          <input value={bcc} onChange={(e) => setBcc(e.target.value)} className={FIELD} aria-invalid={bccP.bad.length > 0} disabled={phase !== "edit"} />
        </Row>
        <Row label={t("compose.subject")}>
          <input value={subject} onChange={(e) => setSubject(e.target.value)} className={FIELD} maxLength={500} disabled={phase !== "edit"} />
        </Row>
        <textarea
          value={body}
          onChange={(e) => setBody(e.target.value)}
          aria-label={t("compose.body")}
          rows={14}
          className={`${FIELD} min-h-[12rem] resize-y leading-relaxed`}
          disabled={phase !== "edit"}
        />
        <div className="space-y-2">
          <div className="flex flex-wrap items-center gap-2">
            <input ref={fileInput} type="file" multiple hidden onChange={(e) => void addFiles(e.target.files)} />
            <Button type="button" size="sm" variant="secondary" disabled={phase !== "edit" || files.length >= MAX_FILES} onClick={() => fileInput.current?.click()}>
              <Paperclip size={14} /> {t("compose.attach")}
            </Button>
            {scanning > 0 && (
              <span role="status" className="inline-flex items-center gap-1 text-xs text-muted">
                <Loader2 size={12} className="animate-spin" /> {t("compose.uploading")}
              </span>
            )}
            <span className="text-[11px] text-muted">{t("compose.attachHint", { count: MAX_FILES })}</span>
          </div>
          {files.length > 0 && (
            <ul className="space-y-1">
              {files.map((f) => (
                <li key={f.id} className="flex items-center gap-2 rounded-lg border border-border/60 bg-surface px-2.5 py-1.5 text-xs">
                  <FileText size={14} className="shrink-0 text-muted" />
                  <span className="min-w-0 flex-1 truncate text-fg" title={f.filename}>{f.filename}</span>
                  <span className="shrink-0 text-muted">{Math.max(1, Math.round(f.size / 1024))} KB</span>
                  <button type="button" aria-label={t("compose.removeAttachment", { name: f.filename })} disabled={phase !== "edit"} onClick={() => removeFile(f.id)} className="rounded p-0.5 text-muted hover:text-fg disabled:opacity-40">
                    <X size={13} />
                  </button>
                </li>
              ))}
            </ul>
          )}
          {attachErrors.map((m, i) => (
            <p key={i} role="alert" className="text-xs text-danger">{m}</p>
          ))}
          <p className="text-[11px] text-muted">{t("compose.attachNote")}</p>
        </div>
        {anyBad && <p className="text-xs text-danger">{t("compose.needRecipient")}</p>}
      </div>
      <div className="flex shrink-0 items-center justify-end gap-2 border-t border-border/60 px-4 py-2.5">
        <Button type="submit" loading={send.isPending || phase === "queued"} disabled={!canSend}>
          <Send size={15} /> {phase === "queued" || send.isPending ? t("compose.sending") : t("compose.send")}
        </Button>
      </div>
    </form>
  );
}

function Row({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <label className="grid grid-cols-[3.5rem_1fr] items-center gap-2 text-xs font-medium text-muted">
      <span>{label}</span>
      {children}
    </label>
  );
}
