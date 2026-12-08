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
import type { ExtAttachmentDTO } from "@taskboard/shared";
import { useRuntime } from "../../lib/runtime";
import { buildSandboxDoc, resolveCids } from "../../lib/extMail";

const MAX_INLINE = 20;
const INLINE_CONCURRENCY = 2;

/**
 * Shows a message's (already server-sanitised) HTML inside a sandboxed iframe.
 *
 * The sandbox deliberately omits `allow-scripts`, `allow-forms`,
 * `allow-top-navigation` and `allow-modals`: nothing in the message can run code,
 * submit anything, or navigate the app. `allow-same-origin` is present ONLY so
 * the frame's height can be read — with no script able to run inside it, that
 * grants the content nothing. Links open in a new window that is itself
 * unsandboxed and without a referrer.
 *
 * Inline images (`cid:`) are fetched through the SAME authenticated, malware-gated
 * download endpoint as any attachment and handed to the frame as object URLs; a
 * refused or failed image is simply not shown.
 */
export function SandboxedHtml({
  messageId,
  html,
  attachments,
}: {
  messageId: string;
  html: string;
  attachments: readonly ExtAttachmentDTO[];
}) {
  const { api } = useRuntime();
  const ref = useRef<HTMLIFrameElement>(null);
  const [cids, setCids] = useState<ReadonlyMap<string, string>>(new Map());
  const [height, setHeight] = useState(120);

  useEffect(() => {
    let dead = false;
    const made: string[] = [];
    // Every inline image is a separate provider login plus a malware scan on the
    // server, so a message with hundreds of them must not turn into hundreds of
    // simultaneous requests: at most MAX_INLINE are fetched, a few at a time.
    const wanted = attachments
      .filter((a) => a.inline && a.contentId && a.contentType.startsWith("image/"))
      .slice(0, MAX_INLINE);
    const found: (readonly [string, string])[] = [];
    let next = 0;
    const worker = async () => {
      while (!dead && next < wanted.length) {
        const a = wanted[next++]!;
        try {
          const blob = await api.downloadExtAttachment(messageId, a.id, true);
          if (dead) return;
          const url = URL.createObjectURL(blob);
          made.push(url);
          found.push([a.contentId as string, url]);
        } catch {
          /* refused or failed: that image stays unresolved */
        }
      }
    };
    void Promise.all(Array.from({ length: Math.min(INLINE_CONCURRENCY, wanted.length) }, worker)).then(() => {
      if (!dead) setCids(new Map(found));
    });
    return () => {
      dead = true;
      made.forEach((u) => URL.revokeObjectURL(u));
    };
  }, [api, messageId, attachments]);

  const doc = useMemo(() => buildSandboxDoc(resolveCids(html, cids)), [html, cids]);

  const measure = () => {
    const d = ref.current?.contentDocument;
    if (d?.body) setHeight(Math.min(Math.max(d.documentElement.scrollHeight, 80), 20000));
  };

  return (
    <iframe
      ref={ref}
      title="message"
      sandbox="allow-same-origin allow-popups allow-popups-to-escape-sandbox"
      referrerPolicy="no-referrer"
      srcDoc={doc}
      onLoad={measure}
      style={{ height }}
      className="w-full rounded-lg border border-border/50 bg-white"
    />
  );
}
