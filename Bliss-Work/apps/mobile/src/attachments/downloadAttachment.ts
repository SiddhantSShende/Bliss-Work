import { Alert, NativeEventEmitter, NativeModules, PermissionsAndroid, Platform, ToastAndroid } from 'react-native';
import { useSyncExternalStore } from 'react';
import { codeOf, describeDownloadError, downloadRatio } from '../lib/downloadErrors';

/**
 * Saving a chat/channel attachment to the phone's Downloads folder.
 *
 * One store, keyed by attachment id, so that however many places show the same file (the bubble, the image
 * viewer, the file sheet, the message menu) they all show the same progress, and a second tap while a download
 * is running does nothing instead of starting another. The bytes are streamed by the native module
 * (AttachmentDownloadModule.kt) from the attachment's own signed url — the url this app already uses to show the
 * file — straight into Downloads with the original name; nothing is made public.
 */

export interface NativeAttachmentDownload {
  download(id: string, url: string, fileName: string, mimeType: string, expectedBytes: number): Promise<{ uri: string; fileName: string; bytes: number }>;
  cancel(id: string): void;
}

export type DownloadState =
  | { status: 'downloading'; /** 0..1, or null when the size is not known. */ ratio: number | null }
  | { status: 'done'; fileName: string };

export interface DownloadRequest {
  /** The attachment id: the dedupe key. */
  id: string;
  name: string;
  mime: string;
  size: number;
  /** The signed url for it right now, or undefined if the app has none. */
  url: string | undefined;
  /** Mint a fresh signed url — used once if the one above has expired. */
  refreshUrl?: () => Promise<string | undefined>;
}

const states = new Map<string, DownloadState>();
const doneTimers = new Set<ReturnType<typeof setTimeout>>();
const listeners = new Set<() => void>();
const emit = () => listeners.forEach((l) => l());
const subscribe = (l: () => void) => {
  listeners.add(l);
  return () => {
    listeners.delete(l);
  };
};

function setState(id: string, next: DownloadState | undefined) {
  if (next) states.set(id, next);
  else states.delete(id);
  emit();
}

export const getDownloadState = (id: string): DownloadState | undefined => states.get(id);

/** Live state of one attachment's download (undefined = idle). */
export function useDownloadState(id: string | undefined): DownloadState | undefined {
  return useSyncExternalStore(subscribe, () => (id ? states.get(id) : undefined));
}

function nativeModule(): NativeAttachmentDownload | undefined {
  return Platform.OS === 'android' ? (NativeModules.AttachmentDownload as NativeAttachmentDownload | undefined) : undefined;
}

let progressWired = false;
function wireProgress() {
  if (progressWired) return;
  const mod = NativeModules.AttachmentDownload;
  if (!mod) return;
  progressWired = true;
  new NativeEventEmitter(mod).addListener('AttachmentDownloadProgress', (e: { id: string; loaded: number; total: number }) => {
    const current = states.get(e.id);
    if (current?.status !== 'downloading') return; // a late tick after it finished or was cancelled
    const ratio = downloadRatio(e.loaded, e.total);
    // Only forward: a tick that would move the bar back is a stale one.
    if (ratio !== null && current.ratio !== null && ratio < current.ratio) return;
    setState(e.id, { status: 'downloading', ratio });
  });
}

/** Android 9 and below need the storage permission to write into Downloads; 10+ do not (MediaStore). */
async function ensureStoragePermission(): Promise<boolean> {
  if (Platform.OS !== 'android' || (typeof Platform.Version === 'number' ? Platform.Version : Number(Platform.Version)) >= 29) return true;
  const result = await PermissionsAndroid.request(PermissionsAndroid.PERMISSIONS.WRITE_EXTERNAL_STORAGE);
  return result === PermissionsAndroid.RESULTS.GRANTED;
}

const fail = (name: string, code: string | undefined) => {
  Alert.alert("Couldn't download", `${name}\n\n${describeDownloadError(code)}`);
};

/**
 * Start (or ignore, if already running) the download of one attachment. Always settles; failures are reported
 * to the person, never thrown at the tap handler.
 */
export async function startDownload(req: DownloadRequest): Promise<void> {
  if (states.get(req.id)?.status === 'downloading') return; // already on its way: no second copy
  const native = nativeModule();
  if (!native) return fail(req.name, 'UNSUPPORTED');
  if (!req.url) return fail(req.name, 'UNAVAILABLE');

  setState(req.id, { status: 'downloading', ratio: null });
  wireProgress();
  try {
    if (!(await ensureStoragePermission())) {
      setState(req.id, undefined);
      return fail(req.name, 'PERMISSION');
    }
    let result;
    try {
      result = await native.download(req.id, req.url, req.name, req.mime, req.size);
    } catch (err) {
      // The signed link only lives for minutes: once, ask for a fresh one and go again.
      if (codeOf(err) === 'EXPIRED' && req.refreshUrl) {
        const fresh = await req.refreshUrl().catch(() => undefined);
        if (!fresh) throw err;
        setState(req.id, { status: 'downloading', ratio: null });
        result = await native.download(req.id, fresh, req.name, req.mime, req.size);
      } else {
        throw err;
      }
    }
    setState(req.id, { status: 'done', fileName: result.fileName });
    ToastAndroid.show(`Saved to Downloads: ${result.fileName}`, ToastAndroid.LONG);
    // Leave the ✓ up for a moment, then the file can be downloaded again.
    const timer = setTimeout(() => {
      doneTimers.delete(timer);
      if (states.get(req.id)?.status === 'done') setState(req.id, undefined);
    }, 2500);
    doneTimers.add(timer);
  } catch (err) {
    setState(req.id, undefined);
    const code = codeOf(err);
    if (code !== 'CANCELLED') fail(req.name, code);
  }
}

/** Stop a running download (the half-written file is removed by the native side). */
export function cancelDownload(id: string): void {
  if (states.get(id)?.status === 'downloading') nativeModule()?.cancel(id);
}

/** Test seam. */
export function __resetDownloadsForTests() {
  doneTimers.forEach(clearTimeout);
  doneTimers.clear();
  states.clear();
  progressWired = false;
}
