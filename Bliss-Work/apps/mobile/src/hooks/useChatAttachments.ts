import { useCallback, useEffect, useRef, useState } from 'react';
import { useBusyWhile } from '../updates/busyRegistry';
import { Alert } from 'react-native';
import * as DocumentPicker from 'expo-document-picker';
import * as ImagePicker from 'expo-image-picker';
import { useRuntime } from '@taskboard/app/lib/runtime';
import { refreshSession } from '@taskboard/app/lib/refresh';
import { useSession } from '@taskboard/app/store/session';
import { MEDIA_MAX_BYTES, MEDIA_MAX_FILES, encodeMedia, prettySize, type MediaItem } from '@taskboard/app/chatEnvelope';
import {
  describeUploadError,
  fromDocumentAsset,
  fromImageAsset,
  validatePicked,
  type PickedFile,
} from '../lib/attachmentFiles';
import { isUploadCancelled, uploadAttachmentNative, type UploadScope } from '../lib/uploadAttachment';

/**
 * Where one pending file stands. Picking a file only ever produces `ready`; nothing is uploaded or sent
 * until the person presses Send.
 *  - `ready`     picked, waiting for Send (also: an upload that was cancelled, which can simply be sent again);
 *  - `uploading` its bytes are going to the server (`ratio` is real, 0..0.99, see lib/uploadProgress.ts);
 *  - `uploaded`  the server confirmed the upload; waiting for the message send to succeed;
 *  - `failed`    the upload failed (`error` says why); Send tries it again.
 */
export type PendingStatus = 'ready' | 'uploading' | 'uploaded' | 'failed';

/** Where a Send is: uploading the files, then sending the message(s). Distinct on purpose — a file can be fully uploaded and the send still fail. */
export type SubmitPhase = 'idle' | 'uploading' | 'sending';

/** What the tray above the composer renders for one picked file. */
export interface PendingAttachment {
  key: string;
  name: string;
  size?: number;
  mime: string;
  /** A local image to show as the thumbnail (images only). */
  previewUri?: string;
  status: PendingStatus;
  /** 0..0.99 while uploading, 1 once uploaded, 0 otherwise. Never above 1. */
  ratio: number;
  error?: string;
}

export type SubmitResult =
  | { ok: true }
  | { ok: false; reason: 'busy' | 'empty' | 'cancelled' | 'upload-failed' | 'send-failed' | 'text-failed'; error?: string };

/** How one file's upload ended: confirmed, failed, aborted by the person, or removed from the list meanwhile. */
type UploadOutcome = 'ok' | 'failed' | 'cancelled' | 'gone';

/** How long "Removed … Undo" stays available. */
const UNDO_MS = 8000;

let keySeq = 0;
const nextKey = () => `att-${Date.now().toString(36)}-${(keySeq++).toString(36)}`;

/**
 * Native file/photo picker → pending attachments → ONE explicit Send, for one conversation or channel.
 *
 * THE FLOW (mirrors packages/app/src/features/useChatMedia.tsx for the wire contract):
 *  1. Picking a file only adds it to `pending` (thumbnail/icon, name, size, an X). No bytes move.
 *     [Before, `enqueue` started the upload and the message send the moment a file was picked, so the
 *     message went out before Send was pressed.]
 *  2. `submit()` — the Send button — uploads every pending file that is not uploaded yet (with real progress),
 *     sends ONE media message carrying the resulting attachment ids, then the typed text as its own message
 *     (the media envelope has no caption field), and only then reports success so the screen can clear the
 *     composer. The attachments are committed afterwards: an uploaded file that is never sent lapses on the
 *     server after 24h, so abandoning a pick leaves nothing behind.
 *  3. Anything that goes wrong leaves the composer as it was: a failed upload stays in the list marked failed,
 *     an uploaded-but-unsent file stays `uploaded` (it is not uploaded twice), and pressing Send again retries
 *     only what has not happened yet. A media message that did go out is dropped from the list at once, so a
 *     retry can never send it twice.
 *  4. The X (`remove`) takes a file out of the pending list; if it is uploading, that upload is aborted, and a
 *     late completion is ignored — a removed file is never part of the message. `cancelUploads` aborts the
 *     uploads in progress but keeps the files pending. Neither touches anything already sent.
 */
export function useChatAttachments(
  scopeId: string,
  sendMessage: (body: string, replyToId?: string) => Promise<unknown>,
  scope: UploadScope = 'conversation',
) {
  const { api, config } = useRuntime();
  const [pending, setPending] = useState<PendingAttachment[]>([]);
  const [phase, setPhase] = useState<SubmitPhase>('idle');
  const [error, setError] = useState<string | null>(null);
  /** The file taken out last, for "Removed … Undo". Cleared after a few seconds, on the next pick, and on Send. */
  const [justRemoved, setJustRemoved] = useState<{ key: string; name: string } | null>(null);

  // Latest sender without re-creating every callback on each render (the screens pass a fresh arrow each time).
  const sendRef = useRef(sendMessage);
  sendRef.current = sendMessage;
  const filesRef = useRef(new Map<string, PickedFile>());
  const mediaRef = useRef(new Map<string, MediaItem>());
  const abortersRef = useRef(new Map<string, AbortController>());
  /** Display order = pick order. */
  const orderRef = useRef<string[]>([]);
  const submittingRef = useRef(false);
  /** What Undo needs to put the last removed file back exactly where it was. */
  const removedRef = useRef<{ att: PendingAttachment; file: PickedFile; index: number } | null>(null);
  const undoTimerRef = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const pendingRef = useRef<PendingAttachment[]>([]);
  pendingRef.current = pending;
  // An in-flight upload/send makes an OTA restart harmful: the update manager refuses to reload meanwhile.
  useBusyWhile('chat-attachment-send', phase !== 'idle');
  const phaseRef = useRef<SubmitPhase>('idle');
  /** Bumped by cancelUploads / unmount: a submit that started under an older value stops before sending anything. */
  const runRef = useRef(0);

  const setPhaseBoth = useCallback((p: SubmitPhase) => {
    phaseRef.current = p;
    setPhase(p);
  }, []);

  const clearUndo = useCallback(() => {
    if (undoTimerRef.current) clearTimeout(undoTimerRef.current);
    undoTimerRef.current = undefined;
    removedRef.current = null;
    setJustRemoved(null);
  }, []);

  const patch = useCallback((key: string, change: Partial<PendingAttachment>) => {
    setPending((prev) => prev.map((u) => (u.key === key ? { ...u, ...change } : u)));
  }, []);

  const forget = useCallback((keys: string[]) => {
    for (const k of keys) {
      filesRef.current.delete(k);
      mediaRef.current.delete(k);
      abortersRef.current.delete(k);
    }
    orderRef.current = orderRef.current.filter((k) => !keys.includes(k));
    setPending((prev) => prev.filter((u) => !keys.includes(u.key)));
  }, []);

  // Leaving the screen mid-upload abandons the send: abort what is in flight and let `submit` notice.
  useEffect(() => {
    const aborters = abortersRef.current;
    return () => {
      runRef.current += 1;
      aborters.forEach((a) => a.abort());
      if (undoTimerRef.current) clearTimeout(undoTimerRef.current);
    };
  }, []);

  /** Commit with retries: a lost commit would let a SENT file lapse in 24h. */
  const commit = useCallback(
    async (id: string) => {
      for (let attempt = 0; attempt < 3; attempt++) {
        try {
          await api.commitAttachment(id);
          return;
        } catch (err) {
          if (attempt === 2) console.warn('[chat-attachments] commit failed', id, err);
          else await new Promise((r) => setTimeout(r, 1500 * (attempt + 1)));
        }
      }
    },
    [api],
  );

  /** Upload one file, keeping its row's status honest. `ok` only when the server confirmed it. */
  const uploadOne = useCallback(
    async (key: string): Promise<UploadOutcome> => {
      const file = filesRef.current.get(key);
      if (!file) return 'gone';
      if (mediaRef.current.has(key)) return 'ok'; // already on the server: never uploaded twice
      const controller = new AbortController();
      abortersRef.current.set(key, controller);
      patch(key, { status: 'uploading', ratio: 0, error: undefined });
      let lastShown = 0;
      try {
        const uploaded = await uploadAttachmentNative({
          baseUrl: config.messagingBase,
          scope,
          scopeId,
          file,
          width: file.width,
          height: file.height,
          durationMs: file.durationMs,
          signal: controller.signal,
          getToken: () => useSession.getState().accessToken,
          refreshToken: () =>
            refreshSession(config.authBase, config.persistToken, config.getRefreshToken).then((s) => s?.accessToken ?? null),
          onRatio: (ratio) => {
            if (!filesRef.current.has(key)) return; // removed while uploading
            // Redraw on a meaningful change, or when an attempt starts again from 0.
            if (ratio - lastShown >= 0.01 || ratio < lastShown) {
              lastShown = ratio;
              patch(key, { ratio });
            }
          },
        });
        // Removed (X) while the request was finishing: ignore the late completion — it must not be sent.
        if (!filesRef.current.has(key)) return 'gone';
        mediaRef.current.set(key, {
          id: uploaded.id,
          name: file.name,
          size: uploaded.sizeBytes,
          // The SERVER's sniffed type, never the picker's guess.
          mime: uploaded.mime,
          width: file.width,
          height: file.height,
          durationMs: file.durationMs,
        });
        patch(key, { status: 'uploaded', ratio: 1, error: undefined });
        return 'ok';
      } catch (err) {
        if (!filesRef.current.has(key)) return 'gone';
        if (isUploadCancelled(err)) {
          // Cancelled, not failed: back to waiting for Send, with no percentage left over.
          patch(key, { status: 'ready', ratio: 0, error: undefined });
          return 'cancelled';
        }
        patch(key, { status: 'failed', ratio: 0, error: describeUploadError(err, 'upload') });
        return 'failed';
      } finally {
        abortersRef.current.delete(key);
      }
    },
    [config, scope, scopeId, patch],
  );

  /**
   * The Send button. Uploads what still needs uploading, sends the media message, then the text; resolves
   * `{ ok: true }` only when everything the person asked for has been sent. A second call while one is
   * running is refused (`busy`), so a double tap cannot upload or send anything twice.
   */
  const submit = useCallback(
    async ({ text = '', replyToId }: { text?: string; replyToId?: string } = {}): Promise<SubmitResult> => {
      if (submittingRef.current) return { ok: false, reason: 'busy' };
      const body = text.trim();
      const keys = orderRef.current.filter((k) => filesRef.current.has(k));
      if (keys.length === 0 && !body) return { ok: false, reason: 'empty' };

      submittingRef.current = true;
      const run = runRef.current;
      clearUndo();
      setError(null);
      try {
        let mediaSent = false;
        if (keys.length > 0) {
          setPhaseBoth('uploading');
          const outcomes = await Promise.all(keys.map((k) => uploadOne(k)));
          if (run !== runRef.current) return { ok: false, reason: 'cancelled' };

          // Only files still in the list are part of the message (one removed mid-upload is not).
          const live = keys.filter((k) => filesRef.current.has(k));
          if (live.some((k) => !mediaRef.current.has(k))) {
            // Something did not make it: nothing is sent, everything stays pending for another Send.
            const failed = keys.some((k, i) => outcomes[i] === 'failed' && filesRef.current.has(k));
            return { ok: false, reason: failed ? 'upload-failed' : 'cancelled' };
          }

          if (live.length > 0) {
            setPhaseBoth('sending');
            const items = live.map((k) => mediaRef.current.get(k)!);
            try {
              await sendRef.current(encodeMedia(items), replyToId);
            } catch (err) {
              // Uploaded, not sent: the files stay (as `uploaded`, so they are not uploaded again) for the retry.
              const message = describeUploadError(err, 'send');
              setError(message);
              return { ok: false, reason: 'send-failed', error: message };
            }
            mediaSent = true;
            forget(live);
            // Not awaited: the message is already delivered; commit only pins the files.
            items.forEach((it) => void commit(it.id));
          }
        }

        if (body) {
          setPhaseBoth('sending');
          try {
            // The reply marker rides the first message that goes out.
            await sendRef.current(body, mediaSent ? undefined : replyToId);
          } catch (err) {
            const message = describeUploadError(err, 'send');
            setError(mediaSent ? `The attachments were sent, but the text was not. ${message}` : message);
            return { ok: false, reason: 'text-failed', error: message };
          }
        }
        return { ok: true };
      } finally {
        submittingRef.current = false;
        setPhaseBoth('idle');
      }
    },
    [uploadOne, forget, commit, setPhaseBoth, clearUndo],
  );

  /**
   * Take one file out of the UNSENT list (the X, a swipe, the preview's Remove — all come here). If it is uploading,
   * the upload is aborted and a late completion is ignored. It touches nothing already sent: a pending file is not a
   * message yet. The removal can be taken back with `undoRemove` for a few seconds.
   */
  const remove = useCallback(
    (key: string) => {
      // Once the message is on its way it cannot be called back; the X is hidden then, and refused here too.
      if (phaseRef.current === 'sending') return;
      const att = pendingRef.current.find((u) => u.key === key);
      const file = filesRef.current.get(key);
      const index = orderRef.current.indexOf(key);
      abortersRef.current.get(key)?.abort();
      forget([key]);
      if (!att || !file) return;
      if (undoTimerRef.current) clearTimeout(undoTimerRef.current);
      removedRef.current = { att, file, index: Math.max(0, index) };
      setJustRemoved({ key, name: att.name });
      undoTimerRef.current = setTimeout(clearUndo, UNDO_MS);
    },
    [forget, clearUndo],
  );

  /** Put the file removed last back where it was. It is ready to send again (an aborted upload starts over). */
  const undoRemove = useCallback(() => {
    const r = removedRef.current;
    if (!r || phaseRef.current !== 'idle') return;
    clearUndo();
    if (filesRef.current.has(r.att.key)) return;
    if ([...filesRef.current.values()].some((f) => f.uri === r.file.uri)) return; // picked again meanwhile
    if (orderRef.current.length >= MEDIA_MAX_FILES) {
      Alert.alert('Too many files', `You can send up to ${MEDIA_MAX_FILES} files at a time.`);
      return;
    }
    const at = Math.min(r.index, orderRef.current.length);
    filesRef.current.set(r.att.key, r.file);
    orderRef.current.splice(at, 0, r.att.key);
    setPending((prev) => {
      const next = [...prev];
      next.splice(Math.min(at, next.length), 0, { ...r.att, status: 'ready', ratio: 0, error: undefined });
      return next;
    });
  }, [clearUndo]);

  /** Stop the uploads in progress but keep every file pending, ready to be sent again. */
  const cancelUploads = useCallback(() => {
    if (phaseRef.current === 'sending') return;
    runRef.current += 1;
    abortersRef.current.forEach((a) => a.abort());
  }, []);

  const enqueue = useCallback((picked: PickedFile[]) => {
    if (picked.length === 0) return;
    const room = MEDIA_MAX_FILES - orderRef.current.length;
    const { accepted, rejected, fatal } = validatePicked(
      picked,
      { maxBytes: MEDIA_MAX_BYTES, maxFiles: MEDIA_MAX_FILES },
      prettySize,
    );
    if (fatal) {
      Alert.alert('Too many files', fatal);
      return;
    }
    if (rejected.length > 0) {
      Alert.alert(
        rejected.length === 1 ? "Can't send this file" : "Can't send some files",
        rejected.map((r) => `${r.name}: ${r.reason}`).join('\n'),
      );
    }
    // The same file picked twice is one attachment, not two uploads.
    const known = new Set([...filesRef.current.values()].map((f) => f.uri));
    const fresh = accepted.filter((f) => !known.has(f.uri));
    if (fresh.length > room) {
      Alert.alert('Too many files', `You can send up to ${MEDIA_MAX_FILES} files at a time.`);
    }
    const entries = fresh.slice(0, Math.max(0, room)).map((file) => ({ key: nextKey(), file }));
    if (entries.length === 0) return;
    clearUndo();
    entries.forEach(({ key, file }) => {
      filesRef.current.set(key, file);
      orderRef.current.push(key);
    });
    setError(null);
    setPending((prev) => [
      ...prev,
      ...entries.map(
        ({ key, file }): PendingAttachment => ({
          key,
          name: file.name,
          size: file.size,
          mime: file.mime,
          previewUri: file.mime.startsWith('image/') ? file.uri : undefined,
          status: 'ready',
          ratio: 0,
        }),
      ),
    ]);
  }, [clearUndo]);

  /** Documents of any kind (PDF, Office, text, zip, audio, …). */
  const pickFiles = useCallback(async () => {
    if (submittingRef.current) return;
    try {
      const result = await DocumentPicker.getDocumentAsync({
        multiple: true,
        copyToCacheDirectory: true,
        type: '*/*',
      });
      if (result.canceled) return;
      enqueue((result.assets ?? []).map(fromDocumentAsset));
    } catch (err) {
      console.warn('[chat-attachments] document picker failed', err);
      Alert.alert("Couldn't open your files", 'Please try again.');
    }
  }, [enqueue]);

  /** Photos and videos from the library. */
  const pickMedia = useCallback(async () => {
    if (submittingRef.current) return;
    try {
      const result = await ImagePicker.launchImageLibraryAsync({
        mediaTypes: ['images', 'videos'],
        allowsMultipleSelection: true,
        selectionLimit: Math.max(1, MEDIA_MAX_FILES - orderRef.current.length),
        quality: 1,
      });
      if (result.canceled) return;
      enqueue((result.assets ?? []).map(fromImageAsset));
    } catch (err) {
      console.warn('[chat-attachments] image picker failed', err);
      Alert.alert("Couldn't open your photos", 'Allow photo access in your device Settings, then try again.');
    }
  }, [enqueue]);

  return {
    pickFiles,
    pickMedia,
    pending,
    phase,
    /** True from the moment Send is pressed until the sends settle — disable Send, attach and the composer's pickers. */
    submitting: phase !== 'idle',
    /** The last send failure, for the tray to show beside the retry hint; cleared by the next Send or pick. */
    error,
    hasPending: pending.length > 0,
    submit,
    remove,
    /** The file removed last (name for the message), until the undo window closes; `undoRemove` restores it. */
    justRemoved,
    undoRemove,
    cancelUploads,
  };
}
