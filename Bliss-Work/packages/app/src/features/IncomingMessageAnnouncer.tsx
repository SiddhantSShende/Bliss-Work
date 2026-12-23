import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { readablePrefix } from "../lib/chatEnvelope";

/** The slice of a thread message the announcer reads (ChatThread's ThreadMessage satisfies it). */
export interface AnnounceableMessage {
  id: string;
  senderId: string;
  senderName?: string;
  body: string;
  pending?: boolean;
  deletedForAll?: boolean;
  kind?: string;
}

const KEEP = 3; // announcements kept in the log; older ones are dropped (removals are not announced)
const MAX_TEXT = 200;

/**
 * Screen-reader announcements for messages that ARRIVE while a conversation is open (A-08 / WCAG 4.1.3).
 *
 * The visible list is deliberately NOT a live region: it holds the whole history, so a live region
 * there would read out every message on load and again every time older history is paginated in
 * above. Instead this renders a visually hidden `role="log"` (polite, additions only) that receives a
 * single line per genuinely new incoming message:
 *
 *   - history present when the thread is opened or switched is never announced;
 *   - only messages APPENDED after the previously-last message count (an older page prepended by
 *     "load history" is not new);
 *   - the user's own messages, pending sends, deleted tombstones and system notices are skipped;
 *   - if the previously-last message can no longer be found (list replaced by a refetch), or the list was
 *     empty before (history still loading), the baseline is reset silently instead of announcing a burst.
 */
export function IncomingMessageAnnouncer({
  threadId,
  messages,
  meId,
  fallbackName,
}: {
  threadId: string;
  messages: readonly AnnounceableMessage[];
  meId: string;
  /** Sender label for messages that carry no `senderName` (a DM peer). */
  fallbackName?: string;
}) {
  const { t } = useTranslation("a11y");
  const [lines, setLines] = useState<{ id: string; text: string }[]>([]);
  const baseline = useRef<{ threadId: string; lastId: string | null }>({ threadId, lastId: null });
  const primed = useRef(false);

  useEffect(() => {
    const lastId = messages.length ? messages[messages.length - 1]!.id : null;
    if (baseline.current.threadId !== threadId) {
      // A different conversation: adopt its history as the baseline, announce nothing, drop old lines.
      baseline.current = { threadId, lastId };
      primed.current = true;
      setLines([]);
      return;
    }
    if (!primed.current) {
      primed.current = true;
      baseline.current = { threadId, lastId };
      return;
    }
    const prev = baseline.current.lastId;
    if (lastId === prev) return;
    baseline.current = { threadId, lastId };
    // prev === null: the list was empty (still loading) and is now populated — that is the history
    // arriving, not new traffic. (Known limit: the very first message of an empty conversation is
    // therefore not announced.) prev not found: the list was replaced by a refetch.
    if (prev === null) return;
    const at = messages.findIndex((m) => m.id === prev);
    if (at === -1) return;
    const fresh = messages
      .slice(at + 1)
      .filter(
        (m) =>
          m.senderId !== meId && !!meId && !m.pending && !m.deletedForAll && (m.kind === undefined || m.kind === "text"),
      );
    if (fresh.length === 0) return;
    setLines((cur) =>
      [
        ...cur,
        ...fresh.map((m) => {
          const text = (readablePrefix(m.body) || m.body).slice(0, MAX_TEXT);
          const sender = m.senderName ?? fallbackName ?? "";
          return { id: m.id, text: sender ? t("chat.incoming", { sender, text }) : text };
        }),
      ].slice(-KEEP),
    );
  }, [threadId, messages, meId, fallbackName, t]);

  return (
    <div role="log" aria-live="polite" aria-relevant="additions" aria-label={t("chat.logLabel")} className="sr-only">
      {lines.map((l) => (
        <p key={l.id}>{l.text}</p>
      ))}
    </div>
  );
}
