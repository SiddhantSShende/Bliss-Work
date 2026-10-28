import { useSyncExternalStore } from 'react';

/**
 * What's on screen in the shared attachment viewer (AttachmentViewerHost,
 * mounted once in App.tsx) — the single place every attachment tap in the
 * app (chat/channel bubbles, the Media/Links/Docs modal, the channel Files
 * screen) opens things through, so there is exactly one viewer, never a
 * second ad-hoc one per screen.
 *
 *  - 'image': the full-screen pinch-zoom lightbox. `images` is every visual
 *    in the SAME message (so swiping moves between them, like a real photo
 *    viewer), `index` is which one was tapped.
 *  - 'doc': an in-app preview for a type the OS's own WebView can render
 *    directly from our signed URL (PDF, plain text) — see
 *    chatEnvelope.ts's `canPreviewDocInApp`.
 *  - 'details': the fallback for anything else — a small BlissWork sheet
 *    naming the file, its size and type, with an explicit "Open externally"
 *    action. Never a silent, automatic browser open.
 */
/**
 * `id` is the attachment id when the file is a chat/channel attachment: it is what lets the viewer offer
 * Download (the same id-keyed download the bubble uses, so progress is shared). Mail attachments and anything
 * else without one simply have no Download button here.
 */
export type ViewerImage = {
  uri: string;
  name: string;
  id?: string;
  mime?: string;
  sizeBytes?: number;
  /** Set only for a picture picked but NOT yet sent (the composer's tray): its key in the pending list. */
  pendingKey?: string;
};

/**
 * Extra behaviour for previewing pictures that are still only a selection. The viewer then offers Remove — which
 * takes the picture out of the unsent message and nothing else (a sent picture never gets this action).
 */
export interface PendingPreview {
  onRemove: (pendingKey: string) => void;
}

export type AttachmentViewerState =
  | { kind: 'image'; images: ViewerImage[]; index: number; pending?: PendingPreview }
  | { kind: 'doc'; url: string; name: string; mime: string; id?: string; sizeBytes?: number }
  | { kind: 'details'; name: string; sizeBytes: number; mime: string; url: string | undefined; id?: string }
  | null;

let state: AttachmentViewerState = null;
const listeners = new Set<() => void>();

function emit() {
  listeners.forEach((l) => l());
}

export const attachmentViewer = {
  get: (): AttachmentViewerState => state,
  subscribe: (l: () => void): (() => void) => {
    listeners.add(l);
    return () => listeners.delete(l);
  },
  open: (next: NonNullable<AttachmentViewerState>) => {
    state = next;
    emit();
  },
  close: () => {
    if (!state) return;
    state = null;
    emit();
  },
};

export function useAttachmentViewer(): AttachmentViewerState {
  return useSyncExternalStore(attachmentViewer.subscribe, attachmentViewer.get);
}

/** The pictures left after one unsent picture is removed from the preview. */
export function removeFromViewer(images: readonly ViewerImage[], pendingKey: string): ViewerImage[] {
  return images.filter((i) => i.pendingKey !== pendingKey);
}
