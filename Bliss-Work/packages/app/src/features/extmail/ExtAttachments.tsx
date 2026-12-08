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
import { AlertTriangle, Download, FileText, Loader2, ShieldCheck } from "lucide-react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import type { ExtAttachmentDTO } from "@taskboard/shared";
import { domainCodeOf } from "../../lib/extMail";
import { useRuntime } from "../../lib/runtime";
import { downloadBlob } from "../../lib/download";

function size(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(0)} KB`;
  return `${(n / 1024 / 1024).toFixed(1)} MB`;
}

const REFUSALS = ["infected", "blocked_type", "type_mismatch", "too_large", "scan_unavailable"] as const;
type Refusal = (typeof REFUSALS)[number];

/** `attachment_infected` → "infected"; anything else → null. */
export function refusalOf(e: unknown): Refusal | null {
  const code = domainCodeOf(e);
  const v = code.replace(/^attachment_/, "");
  return code.startsWith("attachment_") && (REFUSALS as readonly string[]).includes(v) ? (v as Refusal) : null;
}

/**
 * The attachments of an external message.
 *
 * Nothing here is a link to a file: each Download asks the server to fetch the
 * part from the provider, type-check it and scan it, and the server answers with
 * bytes ONLY for a clean result. The row says what is known — "scanned when
 * downloaded" is shown for an unscanned file, never "safe".
 */
export function ExtAttachments({
  messageId,
  attachments,
}: {
  messageId: string;
  attachments: readonly ExtAttachmentDTO[];
}) {
  const { t } = useTranslation("extmail");
  const { api } = useRuntime();
  const [busy, setBusy] = useState<string | null>(null);
  const [refused, setRefused] = useState<Record<string, Refusal>>({});
  const files = attachments.filter((a) => !(a.inline && a.contentId));
  if (files.length === 0) return null;

  const get = async (a: ExtAttachmentDTO) => {
    setBusy(a.id);
    try {
      downloadBlob(await api.downloadExtAttachment(messageId, a.id), a.filename);
    } catch (e) {
      const r = refusalOf(e);
      if (r) setRefused((m) => ({ ...m, [a.id]: r }));
      else toast.error(t("detail.actionFailed"));
    } finally {
      setBusy(null);
    }
  };

  return (
    <section className="mt-6" aria-label={t("detail.attachments")}>
      <h2 className="mb-2 text-xs font-semibold uppercase tracking-wide text-muted">{t("detail.attachments")}</h2>
      <ul className="space-y-2">
        {files.map((a) => {
          // A refusal seen just now outranks what the row said when it loaded.
          const verdict: string = refused[a.id] ?? a.verdict;
          const blocked = (REFUSALS as readonly string[]).includes(verdict);
          return (
            <li key={a.id} className="flex items-center gap-3 rounded-xl border border-border/60 bg-surface px-3 py-2">
              <FileText size={18} className="shrink-0 text-muted" />
              <div className="min-w-0 flex-1">
                <div className="truncate text-sm font-medium text-fg" title={a.filename}>
                  {a.filename}
                </div>
                <div className={`flex items-center gap-1 text-xs ${blocked ? "text-danger" : "text-muted"}`}>
                  {blocked ? <AlertTriangle size={11} /> : <ShieldCheck size={11} />}
                  {size(a.size)} · {t(`detail.blocked.${verdict}`)}
                </div>
              </div>
              <button
                type="button"
                onClick={() => void get(a)}
                disabled={busy === a.id || verdict === "infected" || verdict === "blocked_type" || verdict === "type_mismatch"}
                className="inline-flex h-8 items-center gap-1.5 rounded-lg border border-border bg-surface px-2.5 text-xs font-medium text-fg transition-colors hover:bg-surface-2 disabled:opacity-50"
              >
                {busy === a.id ? <Loader2 size={13} className="animate-spin" /> : <Download size={13} />}
                {t("detail.download")}
              </button>
            </li>
          );
        })}
      </ul>
    </section>
  );
}
