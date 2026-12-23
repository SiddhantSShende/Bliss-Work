/**
 * Everything shared in a conversation, in one panel.
 *
 * Built from the messages the thread has already loaded (lib/chatAssets) rather
 * than from an endpoint, because there is no endpoint that could answer it:
 * message bodies are encrypted at rest, so the attachment envelope and any link
 * inside the text are only ever readable on the client. The panel says what it
 * covers instead of implying it holds the whole history.
 *
 * Sheet + Tabs + a count line: the same shape every "show me the contents of
 * this thing" panel in the app uses.
 */
import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { ExternalLink, FileText, Images, Link2, Play, Download } from "lucide-react";
import { EmptyState } from "@taskboard/ui";
import type { AttachmentScope } from "@taskboard/shared";
import {
  collectChatAssets,
  type AssetMessage,
  type LinkAsset,
  type MediaAsset,
} from "../lib/chatAssets";
import { prettySize } from "../lib/chatEnvelope";
import { attachmentCapability } from "../lib/attachmentCapability";
import { downloadAttachment } from "../lib/download";
import { hasOutsideOpen, openOutsideApp } from "../lib/openAttachment";
import { useRuntime } from "../lib/runtime";
import { relativeTime } from "../lib/relativeTime";
import { useAttachmentLinks } from "../lib/useAttachmentLinks";
import { useAttachmentActivity } from "../lib/useAttachmentActivity";
import { AttachmentViewer } from "./AttachmentViewer";
import { Sheet } from "./Modal";
import { Tabs, type TabSpec } from "./Tabs";

type AssetTab = "media" | "docs" | "links";

export function ChatAssetsSheet({
  open,
  onClose,
  title,
  messages,
  scope,
  scopeId,
  meId,
  channelLocked,
  contextName,
}: {
  open: boolean;
  onClose: () => void;
  /** What titles the conversation on screen — "#general", or the peer's name. */
  title: string;
  /** The thread as it is currently loaded, in send order. */
  messages: readonly AssetMessage[];
  /**
   * Which conversation/channel this panel belongs to, so opening a Doc from
   * here posts its activity notice into the SAME place useChatMedia's own
   * bubble click does — see useAttachmentActivity.
   */
  scope: AttachmentScope;
  scopeId: string;
  meId: string;
  /** Channel only: its `isLocked` — see useAttachmentActivity. */
  channelLocked?: boolean;
  /** What the chat or channel is called, recorded with the activity — see
   *  useAttachmentActivity. Not `title`: that carries the "#" and is a heading. */
  contextName?: string;
}) {
  const { t } = useTranslation("chatList");
  const { config } = useRuntime();
  const reportAttachmentActivity = useAttachmentActivity(scope, scopeId, meId, channelLocked, contextName);
  const [tab, setTab] = useState<AssetTab>("media");
  // A single doc opened from the Docs tab, previewed in the SAME Lightbox the
  // inline chat bubble and the Media tab use — one in-app viewer, not a
  // second bespoke one for this panel.
  const [docPreview, setDocPreview] = useState<MediaAsset | null>(null);
  const assets = useMemo(() => collectChatAssets(messages), [messages]);

  // One batched mint for every file on this panel — the same request the thread
  // makes for its bubbles, so opening this costs one round trip, not one per
  // tile. Thumbnails are included: a video tile shows its poster, not its bytes.
  const ids = useMemo(
    () =>
      [...assets.media, ...assets.docs].flatMap((a) =>
        [a.item.id, a.item.thumbId].filter((id): id is string => !!id),
      ),
    [assets],
  );
  const { urlFor, isResolved } = useAttachmentLinks(ids);

  // Same rules as the thread's bubble (useChatMedia.openItem), from the same
  // `attachmentCapability`: audio leaves the app as it always has; a document
  // opens in the in-app document viewer; PDF and plain text use the Lightbox; and a
  // download-only file has no Open at all (its row offers Download, below). Opening
  // reports "attachment_opened" — the same rule as openItem.
  const openDoc = (asset: MediaAsset) => {
    const { item } = asset;
    const kind = attachmentCapability({ name: item.name, mime: item.mime, size: item.size }).kind;
    if (kind === "download") return;
    const url = urlFor(item.id);
    if (kind === "external" && url && openOutsideApp(config, item.mime, url, item.name)) {
      reportAttachmentActivity("attachment_opened", item);
      return;
    }
    reportAttachmentActivity("attachment_opened", item);
    setDocPreview(asset);
  };

  // The one deliberate download, same as useChatMedia.downloadItem: through the
  // viewer's own signed URL with the explicit-download flag, and exactly one
  // "attachment_downloaded" — never an "opened" too.
  const downloadDoc = (asset: MediaAsset) => {
    const url = urlFor(asset.item.id);
    if (!url) return;
    downloadAttachment(url, asset.item.name);
    reportAttachmentActivity("attachment_downloaded", asset.item);
  };

  const tabs: readonly TabSpec<AssetTab>[] = [
    { key: "media", label: t("chatAssets.tabs.media"), badge: assets.media.length },
    { key: "docs", label: t("chatAssets.tabs.docs"), badge: assets.docs.length },
    { key: "links", label: t("chatAssets.tabs.links"), badge: assets.links.length },
  ];

  return (
    <>
      <Sheet open={open} onClose={onClose} title={title} showClose>
        <Tabs tabs={tabs} active={tab} onChange={setTab} className="mb-3" />

        {/* The bound, said once. Everything on this panel comes out of the
            messages on screen, and scrolling the thread up widens it. */}
        <p className="mb-3 text-xs text-muted">
          {t("chatAssets.scopeNote", { count: messages.length })}
        </p>

        {tab === "media" && (
          <MediaGrid
            assets={assets.media}
            urlFor={urlFor}
            isResolved={isResolved}
            onOpen={(item) => reportAttachmentActivity("attachment_opened", item)}
          />
        )}
        {tab === "docs" && (
          <DocList
            assets={assets.docs}
            urlFor={urlFor}
            opensOutside={hasOutsideOpen(config)}
            onPreview={openDoc}
            onDownload={downloadDoc}
          />
        )}
        {tab === "links" && <LinkList assets={assets.links} />}
      </Sheet>

      {/* Rendered as a SIBLING of Sheet, not nested inside it: the sheet's
          panel is animated with a framer-motion `transform` (even at rest,
          `x: 0` still sets one), which becomes a new containing block for any
          `position: fixed` descendant — nesting Lightbox in there would trap
          its "full-screen" backdrop inside the narrow sheet panel instead of
          covering the viewport. */}
      {docPreview && (
        <AttachmentViewer
          items={[docPreview.item]}
          index={0}
          urlFor={urlFor}
          onClose={() => setDocPreview(null)}
          onIndexChange={() => {}}
          onDownload={(item) => downloadDoc({ ...docPreview, item })}
        />
      )}
    </>
  );
}

/** Provenance, on one muted line: who shared it and when. */
function Shared({ senderName, at }: { senderName?: string; at?: string }) {
  return (
    <span className="truncate text-xs text-muted">
      {[senderName, at ? relativeTime(at) : null].filter(Boolean).join(" · ")}
    </span>
  );
}

function MediaGrid({
  assets,
  urlFor,
  isResolved,
  onOpen,
}: {
  assets: MediaAsset[];
  urlFor: (id: string | undefined) => string | undefined;
  isResolved: boolean;
  /** Fired when a tile actually navigates (a resolved URL exists) — see the
   *  tile's onClick below for why this is always "opened", never
   *  "downloaded". */
  onOpen: (item: MediaAsset["item"]) => void;
}) {
  const { t } = useTranslation("chatList");
  if (assets.length === 0) {
    return (
      <EmptyState
        icon={<Images size={22} />}
        title={t("chatAssets.emptyMedia.title")}
        hint={t("chatAssets.emptyMedia.hint")}
      />
    );
  }
  return (
    <div className="grid grid-cols-3 gap-1.5">
      {assets.map(({ item, messageId, senderName, at }) => {
        // Poster first, full file second: a video has no inline preview of its
        // own and a large photo should not be downloaded to draw a 96px tile.
        const preview = urlFor(item.thumbId) ?? urlFor(item.id);
        const full = urlFor(item.id);
        const isVideo = item.mime.startsWith("video/");
        return (
          <a
            key={`${messageId}:${item.id}`}
            href={full ?? undefined}
            target="_blank"
            rel="noopener noreferrer"
            title={`${item.name}${senderName ? ` · ${senderName}` : ""}${at ? ` · ${relativeTime(at)}` : ""}`}
            aria-label={t("chatAssets.openItem", { name: item.name })}
            className="group relative aspect-square overflow-hidden rounded-xl bg-surface-2 ring-1 ring-border/60 transition hover:ring-accent/60 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent-ink"
            // Only a genuine navigation (a resolved URL) counts as an open —
            // an unresolved tile's href is empty and goes nowhere. Always
            // "opened", never "downloaded": images/video are in the server's
            // inline-safe allowlist (media.ServeAs), so this tab renders the
            // file rather than triggering the browser's download handling,
            // the same class of action as the in-app Lightbox — just a
            // different viewer surface.
            onClick={() => {
              if (full) onOpen(item);
            }}
          >
            {preview ? (
              <img
                src={preview}
                alt={item.name}
                loading="lazy"
                className="h-full w-full object-cover transition group-hover:scale-[1.03]"
              />
            ) : (
              // Resolved with no URL means the file is not readable by this
              // viewer any more — a different statement from "still loading".
              <span className="flex h-full w-full items-center justify-center text-[10px] text-muted">
                {isResolved ? t("chatAssets.unavailable") : ""}
              </span>
            )}
            {isVideo && (
              <span className="absolute inset-0 flex items-center justify-center">
                <span className="rounded-full bg-black/55 p-1.5 text-white">
                  <Play size={14} />
                </span>
              </span>
            )}
          </a>
        );
      })}
    </div>
  );
}

function DocList({
  assets,
  urlFor,
  opensOutside,
  onPreview,
  onDownload,
}: {
  assets: MediaAsset[];
  urlFor: (id: string | undefined) => string | undefined;
  /** A doc with no in-app view leaves the app (desktop's own application, or a
   *  browser tab on web), so the row must not say it cannot be previewed. */
  opensOutside: boolean;
  /** Open a doc — in the shared in-app viewer, or outside the app (audio). */
  onPreview: (asset: MediaAsset) => void;
  /** The one audited download. A file the app has no viewer for offers only this. */
  onDownload: (asset: MediaAsset) => void;
}) {
  const { t } = useTranslation("chatList");
  if (assets.length === 0) {
    return (
      <EmptyState
        icon={<FileText size={22} />}
        title={t("chatAssets.emptyDocs.title")}
        hint={t("chatAssets.emptyDocs.hint")}
      />
    );
  }
  return (
    <ul className="m-0 list-none space-y-1 p-0">
      {assets.map((asset) => {
        const { item, messageId, senderName, at } = asset;
        const url = urlFor(item.id);
        const kind = attachmentCapability({ name: item.name, mime: item.mime, size: item.size }).kind;
        // Download-only files have NO Open (see attachmentCapability); the row
        // offers Download instead. Everything else opens once it is resolved —
        // in the in-app viewer, or (audio) outside the app, and only a host with
        // neither falls through to the Lightbox, which says so explicitly.
        const downloadOnly = kind === "download";
        const openable = !!url && !downloadOnly;
        const noView = kind === "external" && !opensOutside;
        const rowClass = `flex items-center gap-3 rounded-xl px-2 py-2 text-left transition-colors hover:bg-surface-2 ${
          url ? "" : "pointer-events-none opacity-50"
        }`;
        const row = (
          <>
            <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-accent-soft text-accent-ink">
              <FileText size={16} />
            </span>
            <span className="flex min-w-0 flex-1 flex-col">
              <span className="truncate text-sm font-medium text-fg">{item.name}</span>
              <span className="flex min-w-0 items-center gap-1.5">
                <span className="shrink-0 text-xs text-muted">{prettySize(item.size)}</span>
                <span aria-hidden="true" className="shrink-0 text-xs text-muted">
                  ·
                </span>
                <Shared senderName={senderName} at={at} />
              </span>
              {url && noView && (
                <span className="text-xs text-muted">{t("chatAssets.previewUnavailable")}</span>
              )}
            </span>
          </>
        );

        // A resolved file the app has no viewer for: not a button, only Download.
        if (downloadOnly && url) {
          return (
            <li key={`${messageId}:${item.id}`}>
              <div className={rowClass}>
                {row}
                <button
                  type="button"
                  onClick={() => onDownload(asset)}
                  aria-label={t("chatAssets.downloadItem", { name: item.name })}
                  title={t("chatAssets.downloadItem", { name: item.name })}
                  className="shrink-0 rounded-lg p-1.5 text-accent-ink transition-colors hover:bg-accent-soft"
                >
                  <Download size={16} />
                </button>
              </div>
            </li>
          );
        }

        // Every other resolved file opens in-app (the same viewer the chat
        // bubble uses), showing why if the host cannot, instead of doing nothing.
        if (openable) {
          return (
            <li key={`${messageId}:${item.id}`}>
              <button
                type="button"
                onClick={() => onPreview(asset)}
                aria-label={t("chatAssets.openItem", { name: item.name })}
                className={`w-full ${rowClass}`}
              >
                {row}
              </button>
            </li>
          );
        }

        // Not yet resolved: inert until it is — never a link, so there is
        // nothing here to download.
        return (
          <li key={`${messageId}:${item.id}`}>
            <div className={rowClass}>{row}</div>
          </li>
        );
      })}
    </ul>
  );
}

function LinkList({ assets }: { assets: LinkAsset[] }) {
  const { t } = useTranslation("chatList");
  if (assets.length === 0) {
    return (
      <EmptyState
        icon={<Link2 size={22} />}
        title={t("chatAssets.emptyLinks.title")}
        hint={t("chatAssets.emptyLinks.hint")}
      />
    );
  }
  return (
    <ul className="m-0 list-none space-y-1 p-0">
      {assets.map(({ url, messageId, senderName, at }, i) => (
        <li key={`${messageId}:${i}`}>
          <a
            href={url}
            target="_blank"
            rel="noopener noreferrer"
            className="flex items-center gap-3 rounded-xl px-2 py-2 transition-colors hover:bg-surface-2"
          >
            <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-accent-soft text-accent-ink">
              <Link2 size={16} />
            </span>
            <span className="flex min-w-0 flex-1 flex-col">
              <span className="truncate text-sm font-medium text-fg">{url}</span>
              <Shared senderName={senderName} at={at} />
            </span>
            <ExternalLink size={14} className="shrink-0 text-muted" />
          </a>
        </li>
      ))}
    </ul>
  );
}
