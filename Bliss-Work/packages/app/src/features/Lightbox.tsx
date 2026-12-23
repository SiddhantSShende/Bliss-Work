import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { AlertCircle, ChevronLeft, ChevronRight, FileIcon, Loader2, X, ZoomIn, ZoomOut } from "lucide-react";
import type { MediaItem } from "../lib/chatEnvelope";
import { canPreviewDocInApp, prettySize } from "../lib/chatEnvelope";
import { useBlobUrl } from "../lib/useBlobUrl";
import { useDialogBehavior } from "./Modal";

/**
 * Full-screen viewer for the images, videos and previewable documents (PDF,
 * plain text — see `canPreviewDocInApp`) in one message. Every other type —
 * Office documents, archives, anything else — still opens here, showing an
 * explicit "Preview not available" message (`UnsupportedPreview`) instead of
 * being unreachable.
 *
 * Built on its own overlay rather than the shared `Modal` because a lightbox
 * wants edge-to-edge black with no card chrome, but it reproduces the same
 * accessibility behaviour: it uses the shared `useDialogBehavior` — Escape to close,
 * Tab trapped inside, focus moved in on open and restored on exit — and `aria-modal`
 * so screen readers treat the page behind it as inert. Image zoom is a toggle button
 * (`aria-pressed`) as well as a click on the image (A-04/A-09).
 */
export function Lightbox({
  items,
  index,
  urlFor,
  onClose,
  onIndexChange,
}: {
  items: MediaItem[];
  index: number;
  urlFor: (id: string | undefined) => string | undefined;
  onClose: () => void;
  onIndexChange: (next: number) => void;
}) {
  const { t } = useTranslation("common");
  const { t: ta } = useTranslation("a11y");
  const [zoomed, setZoomed] = useState(false);
  const current = items[index];
  const panelRef = useDialogBehavior(true, onClose);

  const go = useCallback(
    (delta: number) => {
      if (items.length < 2) return;
      // Wrap, so ← from the first item lands on the last.
      onIndexChange((index + delta + items.length) % items.length);
      setZoomed(false);
    },
    [index, items.length, onIndexChange],
  );

  useEffect(() => {
    // Escape, the focus trap and focus restore belong to useDialogBehavior above.
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "ArrowRight") go(1);
      else if (e.key === "ArrowLeft") go(-1);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [go]);

  if (!current) return null;
  const url = urlFor(current.id);
  const isVideo = current.mime.startsWith("video/");
  const isDoc = canPreviewDocInApp(current.mime);
  const isImage = current.mime.startsWith("image/");

  return (
    <div
      ref={panelRef}
      tabIndex={-1}
      role="dialog"
      aria-modal="true"
      aria-label={current.name}
      className="fixed inset-x-0 bottom-0 top-[var(--titlebar-inset,0px)] z-[100] flex flex-col bg-black/95 backdrop-blur-sm"
      // Clicking the backdrop closes; clicks inside the media do not bubble.
      onClick={onClose}
    >
      <div
        className="flex items-center justify-between gap-3 px-4 py-3 text-white"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="min-w-0">
          <div className="truncate text-sm font-medium">{current.name}</div>
          <div className="text-xs text-white/60">
            {prettySize(current.size)}
            {items.length > 1 ? t("lightbox.itemCount", { current: index + 1, total: items.length }) : ""}
          </div>
        </div>
        <div className="flex shrink-0 items-center gap-1">
          {/* No download control here on purpose: the viewer is for viewing.
              The one deliberate download is a file's 3-dot menu → Download on
              its message (ChatThread → MessageActions → useChatMedia.downloadItem),
              which is also what records "downloaded" — a second button here
              would be a second, separately-audited path to the same thing. */}
          {isImage && url && (
            <button
              type="button"
              onClick={() => setZoomed((z) => !z)}
              title={ta("lightbox.zoom")}
              aria-label={ta("lightbox.zoom")}
              aria-pressed={zoomed}
              className="rounded-lg p-2 text-white/80 hover:bg-white/10 hover:text-white"
            >
              {zoomed ? <ZoomOut size={18} /> : <ZoomIn size={18} />}
            </button>
          )}
          <button
            onClick={onClose}
            data-dialog-close
            title={t("lightbox.close")}
            aria-label={t("lightbox.close")}
            className="rounded-lg p-2 text-white/80 hover:bg-white/10 hover:text-white"
          >
            <X size={18} />
          </button>
        </div>
      </div>

      <div className="relative flex min-h-0 flex-1 items-center justify-center p-4">
        {items.length > 1 && (
          <button
            onClick={(e) => {
              e.stopPropagation();
              go(-1);
            }}
            aria-label={t("lightbox.previous")}
            className="absolute left-2 z-10 rounded-lg bg-black/40 p-2 text-white/80 hover:bg-black/70 hover:text-white"
          >
            <ChevronLeft size={22} />
          </button>
        )}

        {!url ? (
          <div className="text-sm text-white/60">{t("lightbox.loading")}</div>
        ) : isVideo ? (
          <video
            src={url}
            controls
            autoPlay
            playsInline
            className="max-h-full max-w-full"
            onClick={(e) => e.stopPropagation()}
          />
        ) : isDoc ? (
          <DocFrame url={url} name={current.name} mime={current.mime} />
        ) : isImage ? (
          <img
            src={url}
            alt={current.name}
            onClick={(e) => {
              e.stopPropagation();
              setZoomed((z) => !z);
            }}
            className={
              zoomed
                ? "max-h-none max-w-none cursor-zoom-out"
                : "max-h-full max-w-full cursor-zoom-in object-contain"
            }
          />
        ) : (
          <UnsupportedPreview name={current.name} />
        )}

        {items.length > 1 && (
          <button
            onClick={(e) => {
              e.stopPropagation();
              go(1);
            }}
            aria-label={t("lightbox.next")}
            className="absolute right-2 z-10 rounded-lg bg-black/40 p-2 text-white/80 hover:bg-black/70 hover:text-white"
          >
            <ChevronRight size={22} />
          </button>
        )}
      </div>
    </div>
  );
}

/**
 * Shown for a type this app has no in-app renderer for — Office documents,
 * archives, and anything else outside `canPreviewDocInApp` plus images/video —
 * on a host that also has no way to hand it out of the app (see
 * lib/openAttachment.ts: web opens a browser tab, desktop the OS's own
 * application, so only mobile and desktop's secondary windows land here).
 * It is an explicit reason instead of a click that silently does nothing; the
 * file itself is still reachable through the message's 3-dot menu → Download.
 */
function UnsupportedPreview({ name }: { name: string }) {
  const { t } = useTranslation("common");
  return (
    <div
      className="flex max-w-xs flex-col items-center gap-2 text-center text-sm text-white/70"
      onClick={(e) => e.stopPropagation()}
    >
      <FileIcon size={28} className="text-white/50" />
      <span className="max-w-full truncate font-medium text-white/90">{name}</span>
      <span>{t("lightbox.previewNotAvailable")}</span>
    </div>
  );
}

/**
 * In-app preview for a PDF or plain-text attachment.
 *
 * `url` is fetched into a `blob:` object URL (see useBlobUrl) rather than
 * pointed at directly: a browser renders `application/pdf`/`text/plain`
 * bytes natively inside an <iframe>, but only a `blob:` source clears this
 * app's CSP on the packaged desktop build. A failed fetch (offline, an
 * expired signed link) falls back to the same "open elsewhere" affordance
 * the rest of the app uses for documents it cannot preview at all.
 */
function DocFrame({ url, name, mime }: { url: string; name: string; mime: string }) {
  const { t } = useTranslation("common");
  // Only ever rendered for a type canPreviewDocInApp accepted, and re-labelled
  // as exactly that type — see useBlobUrl on why the response's own is not used.
  const preview = useBlobUrl(url, mime === "text/plain" ? "text/plain;charset=utf-8" : mime);

  if (preview.error) {
    return (
      <div
        className="flex max-w-xs flex-col items-center gap-2 text-center text-sm text-white/70"
        onClick={(e) => e.stopPropagation()}
      >
        <AlertCircle size={20} />
        <span>{t("documentViewer.failed")}</span>
        <a
          href={url}
          target="_blank"
          rel="noopener noreferrer"
          className="text-white underline underline-offset-2 hover:text-white/80"
        >
          {t("lightbox.openInBrowser")}
        </a>
      </div>
    );
  }

  if (!preview.url) {
    return (
      <div className="flex items-center gap-2 text-sm text-white/60">
        <Loader2 size={16} className="animate-spin" /> {t("lightbox.loadingPreview")}
      </div>
    );
  }

  return (
    <iframe
      src={preview.url}
      title={name}
      // Plain text needs nothing from the page, so it gets none. A PDF is left
      // unsandboxed: Chromium's built-in PDF viewer refuses to render inside a
      // sandboxed frame. The re-typed blob (above) is what keeps it from being
      // anything but a PDF.
      sandbox={mime === "application/pdf" ? undefined : ""}
      className="h-full max-h-[85vh] w-full max-w-4xl rounded-lg bg-white"
      onClick={(e) => e.stopPropagation()}
    />
  );
}
