import { useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { Button, Badge } from "@taskboard/ui";
import type { CreateInviteBatchResponse, Role } from "@taskboard/shared";
import { Modal } from "./Modal";
import { useRuntime } from "../lib/runtime";

/** Max addresses in one import — mirrors MAX_BATCH_EMAILS in
 *  services/auth-svc/app/schemas_invites.py. The server enforces this
 *  regardless of what this dialog shows; it's surfaced here only so a huge
 *  file gets a clear message instead of a 422 after the round trip. */
const MAX_BATCH_EMAILS = 500;

const EMAIL_RE = /^[^\s@]+@[^\s@]+\.[^\s@]+$/;

type RowStatus = "valid" | "invalid" | "duplicate" | "alreadyInvited" | "existingMember";

interface Row {
  email: string;
  status: RowStatus;
}

type Stage = "pick" | "parsing" | "ambiguous" | "preview" | "sending" | "results";

const STATUS_TONE: Record<RowStatus, "success" | "danger" | "warning" | "neutral"> = {
  valid: "success",
  invalid: "danger",
  duplicate: "warning",
  alreadyInvited: "warning",
  existingMember: "neutral",
};

function classify(emails: string[], existingInvites: Set<string>, existingMembers: Set<string>): Row[] {
  const seen = new Set<string>();
  return emails.map((raw) => {
    const email = raw.trim();
    const key = email.toLowerCase();
    let status: RowStatus;
    if (!EMAIL_RE.test(email)) status = "invalid";
    else if (seen.has(key)) status = "duplicate";
    else if (existingMembers.has(key)) status = "existingMember";
    else if (existingInvites.has(key)) status = "alreadyInvited";
    else status = "valid";
    seen.add(key);
    return { email, status };
  });
}

function downloadCsv(filename: string, header: string[], rows: string[][]) {
  const escape = (cell: string) => (/[",\n]/.test(cell) ? `"${cell.replace(/"/g, '""')}"` : cell);
  const csv = [header, ...rows].map((r) => r.map(escape).join(",")).join("\n");
  const blob = new Blob([csv], { type: "text/csv;charset=utf-8" });
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = filename;
  a.click();
  URL.revokeObjectURL(url);
}

/**
 * Bulk invite: upload a .txt/.csv/.xlsx/.xls file, preview + edit the
 * detected addresses, then send them all with one role via
 * POST /auth/invites/batch (api.createInvitesBatch).
 *
 * "Already invited" / "already a member" classification happens HERE,
 * client-side, against the lists InvitePage already fetched
 * (`api.listInvites()` / `api.listMembers()`) — no extra round trip just to
 * preview that.
 */
export function InviteImportDialog({
  open,
  onClose,
  isOwner,
  existingInviteEmails,
  existingMemberEmails,
  onSent,
}: {
  open: boolean;
  onClose: () => void;
  isOwner: boolean;
  existingInviteEmails: string[];
  existingMemberEmails: string[];
  onSent: () => void;
}) {
  const { t } = useTranslation("auth");
  const { api } = useRuntime();
  const fileInputRef = useRef<HTMLInputElement>(null);

  const [stage, setStage] = useState<Stage>("pick");
  const [role, setRole] = useState<Role>("member");
  const [rows, setRows] = useState<Row[]>([]);
  const [ambiguousColumns, setAmbiguousColumns] = useState<string[]>([]);
  const [pendingFile, setPendingFile] = useState<{ file: File } | null>(null);
  const [result, setResult] = useState<CreateInviteBatchResponse | null>(null);

  const existingInvites = useMemo(() => new Set(existingInviteEmails.map((e) => e.toLowerCase())), [existingInviteEmails]);
  const existingMembers = useMemo(() => new Set(existingMemberEmails.map((e) => e.toLowerCase())), [existingMemberEmails]);

  const reset = () => {
    setStage("pick");
    setRows([]);
    setAmbiguousColumns([]);
    setPendingFile(null);
    setResult(null);
  };

  const close = () => {
    reset();
    onClose();
  };

  const runParse = async (file: File, column?: number) => {
    setStage("parsing");
    try {
      const parsed = await api.parseInviteImport(file, file.name, column);
      if (parsed.ambiguousColumns?.length) {
        setPendingFile({ file });
        setAmbiguousColumns(parsed.ambiguousColumns);
        setStage("ambiguous");
        return;
      }
      if (parsed.emails.length === 0) {
        toast.error(t("invitePage.import.noEmailsFound"));
        setStage("pick");
        return;
      }
      setRows(classify(parsed.emails.slice(0, MAX_BATCH_EMAILS), existingInvites, existingMembers));
      setStage("preview");
    } catch (e) {
      toast.error(t("invitePage.import.errors.couldNotParseFile"), { description: String(e) });
      setStage("pick");
    }
  };

  const onFilePicked = (file: File | undefined) => {
    if (!file) return;
    void runParse(file);
  };

  const removeRow = (index: number) => setRows((prev) => prev.filter((_, i) => i !== index));

  const sendable = rows.filter((r) => r.status === "valid" || r.status === "alreadyInvited");

  const submit = async () => {
    setStage("sending");
    try {
      const response = await api.createInvitesBatch({
        batchId: crypto.randomUUID(),
        emails: sendable.map((r) => r.email),
        role,
      });
      setResult(response);
      setStage("results");
      onSent();
    } catch (e) {
      toast.error(t("invitePage.import.errors.couldNotSendBatch"), { description: String(e) });
      setStage("preview");
    }
  };

  const exportResults = () => {
    if (!result) return;
    const rowsOut: string[][] = [
      ...result.invited.map((e) => [e, "invited"]),
      ...result.resentExistingInvite.map((e) => [e, "resent"]),
      ...result.skippedExistingMember.map((e) => [e, "skipped_existing_member"]),
      ...result.skippedDuplicateInBatch.map((e) => [e, "skipped_duplicate"]),
      ...result.failed.map((f) => [f.email, `failed: ${f.reason}`]),
    ];
    downloadCsv("invite-import-results.csv", ["email", "status"], rowsOut);
  };

  return (
    <Modal open={open} onClose={close} title={t("invitePage.import.dialogTitle")} showClose wide>
      {stage === "pick" && (
        <div className="space-y-4 px-6 py-5">
          <input
            ref={fileInputRef}
            type="file"
            accept=".xlsx,.xls,.txt,.csv"
            className="hidden"
            onChange={(e) => onFilePicked(e.target.files?.[0])}
          />
          <Button variant="subtle" onClick={() => fileInputRef.current?.click()}>
            {t("invitePage.import.chooseFile")}
          </Button>
        </div>
      )}

      {stage === "parsing" && <div className="px-6 py-10 text-center text-sm text-muted">{t("invitePage.import.parsing")}</div>}

      {stage === "ambiguous" && (
        <div className="space-y-3 px-6 py-5">
          <p className="text-sm text-fg">{t("invitePage.import.ambiguousColumns")}</p>
          <div className="flex flex-wrap gap-2">
            {ambiguousColumns.map((col, idx) => (
              <Button key={`${col}-${idx}`} variant="subtle" size="sm" onClick={() => pendingFile && runParse(pendingFile.file, idx)}>
                {col || `#${idx + 1}`}
              </Button>
            ))}
          </div>
        </div>
      )}

      {stage === "preview" && (
        <div className="flex max-h-[60vh] flex-col gap-4 px-6 py-5">
          <div className="flex items-center gap-3">
            <label className="text-sm font-medium text-fg" htmlFor="import-role">
              {t("invitePage.roleLabel")}
            </label>
            <select
              id="import-role"
              className="h-9 rounded-xl border border-border bg-surface px-2 text-sm text-fg"
              value={role}
              onChange={(e) => setRole(e.target.value as Role)}
            >
              <option value="member">{t("invitePage.roleMember")}</option>
              <option value="org_admin" disabled={!isOwner}>{t("invitePage.roleAdmin")}</option>
            </select>
          </div>
          <h3 className="text-sm font-semibold text-fg">{t("invitePage.import.previewTitle")}</h3>
          <div className="min-h-0 flex-1 overflow-auto rounded-xl border border-border">
            {rows.map((row, idx) => (
              <div key={`${row.email}-${idx}`} className="flex items-center justify-between gap-3 border-b border-border px-3 py-2 last:border-0">
                <span className="truncate text-sm text-fg">{row.email}</span>
                <div className="flex shrink-0 items-center gap-2">
                  <Badge tone={STATUS_TONE[row.status]}>{statusLabel(row.status, t)}</Badge>
                  <button type="button" className="text-xs text-muted hover:text-fg" onClick={() => removeRow(idx)}>
                    {t("invitePage.import.remove")}
                  </button>
                </div>
              </div>
            ))}
          </div>
        </div>
      )}

      {stage === "sending" && <div className="px-6 py-10 text-center text-sm text-muted">{t("invitePage.import.parsing")}</div>}

      {stage === "results" && result && (
        <div className="space-y-3 px-6 py-5">
          <h3 className="text-sm font-semibold text-fg">{t("invitePage.import.resultsTitle")}</h3>
          <ul className="space-y-1 text-sm text-fg">
            <li>{t("invitePage.import.resultInvited", { count: result.invited.length })}</li>
            <li>{t("invitePage.import.resultResent", { count: result.resentExistingInvite.length })}</li>
            <li>{t("invitePage.import.resultSkippedMember", { count: result.skippedExistingMember.length })}</li>
            <li>{t("invitePage.import.resultSkippedDuplicate", { count: result.skippedDuplicateInBatch.length })}</li>
            <li>{t("invitePage.import.resultFailed", { count: result.failed.length })}</li>
          </ul>
          <Button variant="subtle" size="sm" onClick={exportResults}>
            {t("invitePage.import.exportCsv")}
          </Button>
        </div>
      )}

      <div className="flex shrink-0 justify-end gap-2 border-t border-border px-6 py-4">
        {stage === "preview" && (
          <>
            <Button variant="subtle" onClick={close}>
              {t("invitePage.import.cancel")}
            </Button>
            <Button onClick={submit} disabled={sendable.length === 0}>
              {t("invitePage.import.sendButton", { count: sendable.length })}
            </Button>
          </>
        )}
        {stage === "results" && <Button onClick={close}>{t("invitePage.import.close")}</Button>}
        {(stage === "pick" || stage === "ambiguous") && (
          <Button variant="subtle" onClick={close}>
            {t("invitePage.import.cancel")}
          </Button>
        )}
      </div>
    </Modal>
  );
}

function statusLabel(status: RowStatus, t: (key: string) => string): string {
  switch (status) {
    case "valid":
      return t("invitePage.import.statusValid");
    case "invalid":
      return t("invitePage.import.statusInvalid");
    case "duplicate":
      return t("invitePage.import.statusDuplicate");
    case "alreadyInvited":
      return t("invitePage.import.statusAlreadyInvited");
    case "existingMember":
      return t("invitePage.import.statusExistingMember");
  }
}
