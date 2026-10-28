import { useCallback, useRef } from 'react';
import { Alert } from 'react-native';
import { useQueryClient } from '@tanstack/react-query';
import { useRuntime } from '@taskboard/app/lib/runtime';
import { errorText } from '@taskboard/app/lib/errorText';
import { newBatchId } from '../lib/batchId';
import { forwardMessageFor, recipientKey, summarizeForward, type ForwardRecipient } from '../lib/forwardRecipients';
import { qk } from './queryKeys';

/**
 * Forward SEVERAL messages at once, through the existing batch endpoint (`POST /forwards`): N source messages ×
 * M destinations, each forwarded as a NEW message by the server (the originals are untouched) in conversation
 * order, with the server re-checking that the caller may read every source and post to every destination.
 *
 * Retry safety: the request carries a `clientBatchId`, and the server derives a stable idempotency key from it
 * per (message, destination). So the id is kept for as long as the same messages go to the same recipients and
 * is only dropped after a fully successful forward — a retry after a failure or a timeout re-uses what already
 * landed instead of forwarding it twice.
 *
 * Resolves `true` only when every recipient got it; on any failure it resolves `false`, so the caller keeps the
 * selection and the user can simply try again.
 */
export function useForwardSelected() {
  const { api } = useRuntime();
  const batch = useRef<{ key: string; id: string } | null>(null);
  const busy = useRef(false);

  return useCallback(
    async (messageIds: readonly string[], recipients: readonly ForwardRecipient[]): Promise<boolean> => {
      if (busy.current || messageIds.length === 0 || recipients.length === 0) return false;
      busy.current = true;
      const key = `${messageIds.join(',')}|${recipients.map(recipientKey).sort().join(',')}`;
      if (batch.current?.key !== key) batch.current = { key, id: newBatchId() };
      try {
        const res = await api.forwardMessages({
          messageIds: [...messageIds],
          targets: recipients.map((r) => ({ kind: r.kind, id: r.id })),
          clientBatchId: batch.current.id,
        });
        const outcome = summarizeForward(recipients, res.results);
        const { title, body } = forwardMessageFor(outcome, recipients.length, messageIds.length);
        Alert.alert(title, body);
        if (outcome.failed.length === 0) {
          batch.current = null;
          return true;
        }
        return false;
      } catch (e) {
        Alert.alert(messageIds.length === 1 ? "Couldn't forward message" : "Couldn't forward messages", errorText(e));
        return false;
      } finally {
        busy.current = false;
      }
    },
    [api],
  );
}

export interface BulkDeleteResult {
  /** Ids that were deleted (for me / for everyone). */
  done: string[];
  /** Ids that were NOT: refused by the server, or failed on the network. The caller keeps these selected. */
  failed: string[];
}

/** At most this many hide requests in flight at once. */
const HIDE_CONCURRENCY = 4;

/**
 * Delete the selected messages — either "for me" or "for everyone", for ONE conversation or channel.
 *
 *  - for me: the existing per-user hide, one request per message (there is no bulk hide), a few at a time. It
 *    changes only THIS user's view; other participants see nothing.
 *  - for everyone: the existing bulk endpoint. The server is the authority and only deletes what the caller may
 *    (their own messages); anything it refuses comes back as skipped and is reported as failed here — never as
 *    success. The row stays as a "deleted" tombstone, so attachments other messages still reference are untouched.
 *
 * A second call while one is running is ignored (`null`), so a double tap cannot send the requests twice.
 */
export function useDeleteSelected(scope: { kind: 'chat' | 'channel'; id: string }) {
  const { api } = useRuntime();
  const qc = useQueryClient();
  const busy = useRef(false);
  const refresh = useCallback(() => {
    void qc.invalidateQueries({ queryKey: scope.kind === 'channel' ? qk.channelMessages(scope.id) : qk.messages(scope.id) });
  }, [qc, scope.kind, scope.id]);

  const run = useCallback(
    async (work: () => Promise<BulkDeleteResult>): Promise<BulkDeleteResult | null> => {
      if (busy.current) return null;
      busy.current = true;
      try {
        return await work();
      } finally {
        busy.current = false;
        refresh();
      }
    },
    [refresh],
  );

  const deleteForMe = useCallback(
    (ids: readonly string[]) =>
      run(async () => {
        const hide = (id: string) => (scope.kind === 'channel' ? api.hideChannelMessage(id) : api.hideMessage(id));
        const done: string[] = [];
        const failed: string[] = [];
        const queue = [...ids];
        const worker = async () => {
          for (let id = queue.shift(); id !== undefined; id = queue.shift()) {
            try {
              await hide(id);
              done.push(id);
            } catch {
              failed.push(id);
            }
          }
        };
        await Promise.all(Array.from({ length: Math.min(HIDE_CONCURRENCY, ids.length) }, worker));
        return { done, failed };
      }),
    [api, run, scope.kind],
  );

  const deleteForEveryone = useCallback(
    (ids: readonly string[]) =>
      run(async () => {
        try {
          const res = scope.kind === 'channel' ? await api.deleteChannelMessagesForAll(scope.id, [...ids]) : await api.deleteMessagesForAll(scope.id, [...ids]);
          const skipped = new Set(res.skipped);
          return { done: ids.filter((id) => !skipped.has(id)), failed: ids.filter((id) => skipped.has(id)) };
        } catch {
          return { done: [], failed: [...ids] };
        }
      }),
    [api, run, scope.kind, scope.id],
  );

  return { deleteForMe, deleteForEveryone };
}
