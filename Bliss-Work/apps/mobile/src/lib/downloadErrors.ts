/**
 * Words for the codes the native AttachmentDownload module rejects with (see AttachmentDownloadModule.kt).
 * Pure, so the mapping is tested without a device. None of these ever contains the download url: it carries
 * the signature.
 */
export type DownloadErrorCode =
  | 'EXPIRED'
  | 'NOT_FOUND'
  | 'NETWORK'
  | 'INCOMPLETE'
  | 'STORAGE'
  | 'PERMISSION'
  | 'CANCELLED'
  | 'TOO_LARGE'
  | 'BAD_URL'
  | 'ALREADY_RUNNING'
  | 'UNAVAILABLE'
  | 'UNSUPPORTED'
  | string;

export function describeDownloadError(code: DownloadErrorCode | undefined): string {
  if (code?.startsWith('HTTP_')) {
    const status = Number(code.slice(5));
    return status >= 500 ? 'The server had a problem. Try again in a moment.' : `The server refused the download (${code.slice(5)}).`;
  }
  switch (code) {
    case 'EXPIRED':
      return 'The download link has expired. Try again to get a fresh one.';
    case 'NOT_FOUND':
      return 'This file is no longer available.';
    case 'NETWORK':
      return 'No connection to the server. Check your internet and try again.';
    case 'INCOMPLETE':
      return 'The connection dropped before the file finished. Nothing was saved — try again.';
    case 'STORAGE':
      return "Couldn't write to your Downloads folder. Check that your phone has free space.";
    case 'PERMISSION':
      return 'Allow storage access to save files on this Android version, then try again.';
    case 'UNAVAILABLE':
      return "This file isn't available to you — it may have been removed, or you may not have access to the conversation it was shared in.";
    case 'UNSUPPORTED':
      return 'Downloading files is only supported on Android.';
    case 'TOO_LARGE':
      return 'The file is larger than expected, so the download was stopped. Nothing was saved.';
    case 'BAD_URL':
      return "This file's link is not valid.";
    default:
      return "The file couldn't be downloaded.";
  }
}

/** The code a rejected native call carries (`error.code`), if it is one of ours. */
export function codeOf(err: unknown): DownloadErrorCode | undefined {
  const c = err && typeof err === 'object' ? (err as { code?: unknown }).code : undefined;
  return typeof c === 'string' ? c : undefined;
}

/** Progress for display: 0..1, or null when the size is unknown. Never above 1. */
export function downloadRatio(loaded: number, total: number): number | null {
  if (!Number.isFinite(loaded) || !Number.isFinite(total) || total <= 0) return null;
  return Math.min(1, Math.max(0, loaded / total));
}
