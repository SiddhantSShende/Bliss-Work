import { attachmentViewer, type ViewerImage } from './attachmentViewer';

/**
 * `chatEnvelope.ts`'s own `canPreviewDocInApp` also says yes to
 * `application/pdf` — true on web, where the doc preview is a real `<iframe>`
 * (the browser's own PDF renderer runs inside it). Mobile's doc preview is a
 * `react-native-webview` instead, and the bundled Android System WebView has
 * no PDF renderer of its own: pointed at a PDF url it silently starts an OS
 * download and leaves the in-app viewer blank, rather than ever showing an
 * error — confirmed on-device, not a theoretical gap. There is no in-app fix
 * that doesn't either hand the signed url to a third-party viewer (Google
 * Docs Viewer et al., which this app's signed urls must not be) or pull in a
 * new native PDF renderer; until one of those is worth doing, a PDF here
 * takes the same file-details-with-external-open path as a ZIP. Plain text
 * still renders fine in a bare WebView, so that one stays in-app.
 */
function canPreviewDocInApp(mime: string): boolean {
  return mime === 'text/plain';
}

export interface OpenableAttachment {
  /** The chat/channel attachment id, when there is one (enables Download in the viewer). */
  id?: string;
  name: string;
  size: number;
  mime: string;
}

/**
 * Classify one attachment and open the right in-app viewer for it — the
 * single decision point every attachment tap in the app goes through
 * (message bubbles, the Media/Links/Docs modal, the channel Files screen),
 * so a PDF opens the same way no matter which screen it was tapped from.
 *
 *  - image/* → the pinch-zoom lightbox.
 *  - a type mobile's WebView can actually render from our own signed URL
 *    (plain text only — see canPreviewDocInApp above) → the in-app document
 *    preview.
 *  - anything else → the file-details sheet, with an explicit external-open
 *    action. Never an automatic Linking.openURL — see the sheet itself.
 *
 * `url` missing (still resolving, or not available to this viewer) opens the
 * details sheet too, so the user sees why rather than nothing happening.
 */
export function openAttachment(item: OpenableAttachment, url: string | undefined): void {
  if (item.mime.startsWith('image/') && url) {
    attachmentViewer.open({ kind: 'image', images: [viewerImage(item, url)], index: 0 });
    return;
  }
  if (url && canPreviewDocInApp(item.mime)) {
    attachmentViewer.open({ kind: 'doc', url, name: item.name, mime: item.mime, id: item.id, sizeBytes: item.size });
    return;
  }
  attachmentViewer.open({ kind: 'details', name: item.name, sizeBytes: item.size, mime: item.mime, url, id: item.id });
}

const viewerImage = (item: OpenableAttachment, uri: string): ViewerImage => ({ uri, name: item.name, id: item.id, mime: item.mime, sizeBytes: item.size });

/**
 * The message bubble's image/video grid: tapping one image opens ALL the
 * visual attachments in that SAME message as one swipeable set (like a real
 * photo viewer), starting on the one tapped — not just the single image.
 * A video (no in-app player exists — out of scope here) or an image whose
 * URL hasn't resolved yet falls through to the single-attachment details
 * sheet instead, same as any other unpreviewable attachment.
 */
export function openImageGroup<T extends OpenableAttachment>(
  visuals: readonly T[],
  urlOf: (item: T) => string | undefined,
  tapped: T,
): void {
  const images = visuals
    .filter((i) => i.mime.startsWith('image/'))
    .map((i) => ({ item: i, uri: urlOf(i) }))
    .filter((x): x is { item: T; uri: string } => !!x.uri);
  const index = images.findIndex((x) => x.item === tapped);
  if (index >= 0) {
    attachmentViewer.open({
      kind: 'image',
      images: images.map((x) => viewerImage(x.item, x.uri)),
      index,
    });
    return;
  }
  openAttachment(tapped, urlOf(tapped));
}

/** The slice of a pending (picked, unsent) file the preview needs. */
export interface PreviewablePending {
  key: string;
  name: string;
  size?: number;
  mime: string;
  previewUri?: string;
}

/**
 * Preview the pictures picked for the next message, starting on the one tapped. The viewer opens on the local
 * files (nothing is uploaded or sent by looking at them) and offers Remove, which only takes a picture out of
 * the unsent selection. Returns false when there is nothing to show (not a picture, or no local preview).
 */
export function openPendingPreview(pending: readonly PreviewablePending[], tappedKey: string, onRemove: (pendingKey: string) => void): boolean {
  const images = pending
    .filter((p): p is PreviewablePending & { previewUri: string } => p.mime.startsWith('image/') && !!p.previewUri)
    .map((p): ViewerImage => ({ uri: p.previewUri, name: p.name, mime: p.mime, sizeBytes: p.size, pendingKey: p.key }));
  const index = images.findIndex((i) => i.pendingKey === tappedKey);
  if (index < 0) return false;
  attachmentViewer.open({ kind: 'image', images, index, pending: { onRemove } });
  return true;
}
