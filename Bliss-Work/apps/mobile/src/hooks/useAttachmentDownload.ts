import { useCallback } from 'react';
import { useRuntime } from '@taskboard/app/lib/runtime';
import { startDownload } from '../attachments/downloadAttachment';

export interface DownloadableAttachment {
  id: string;
  name: string;
  mime: string;
  size: number;
}

/**
 * `download(item, url)` — save an attachment to Downloads. `url` is the signed link the screen already has
 * (from `useAttachmentLinks`); if it has expired by the time the person taps, one fresh link is minted through
 * the same authenticated `attachmentLinks` call and the download retries once. Nothing is made public: the link
 * is exactly the kind the bubble uses to display the file.
 */
export function useAttachmentDownload() {
  const { api } = useRuntime();
  return useCallback(
    (item: DownloadableAttachment, url: string | undefined) =>
      startDownload({
        ...item,
        url,
        refreshUrl: async () => {
          const links = await api.attachmentLinks([item.id]);
          const fresh = links.find((l) => l.id === item.id);
          return fresh ? api.mediaUrl(fresh.url) : undefined;
        },
      }),
    [api],
  );
}
