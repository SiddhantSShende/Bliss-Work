import { useCallback, useMemo, useRef } from 'react';
import { Alert } from 'react-native';
import { useInfiniteQuery, useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { ChannelMessageDTO, StarHistoryPageDTO, StarredMessageDTO } from '@taskboard/shared';
import { useRuntime } from '@taskboard/app/lib/runtime';
import { applyStar, isUnsentMessageId, starFailureMessage } from '../lib/starredMessages';
import { removeFromHistory, type StarHistoryData } from '../lib/starHistory';
import { qk } from './queryKeys';

export { applyStar, isUnsentMessageId, starFailureMessage };

/**
 * Starred messages — a PERSONAL bookmark kept by the server (messaging-svc
 * `message_stars`, per user). One query per DM/channel holds the ids the caller has
 * starred; every bubble, the long-press menu (Star ↔ Unstar) and Channel Info read the
 * SAME cache entry, so a star set anywhere shows everywhere without a refetch.
 */
export type StarScope = { kind: 'chat'; id: string } | { kind: 'channel'; id: string };

export function useStarredIds(scope: StarScope) {
  const { api } = useRuntime();
  const query = useQuery({
    queryKey: qk.starredIds(scope.kind, scope.id),
    queryFn: () => (scope.kind === 'channel' ? api.channelStarredIds(scope.id) : api.conversationStarredIds(scope.id)),
    enabled: Boolean(scope.id),
    // A server without the star endpoints must not turn every chat open into a retry storm.
    retry: (count, error) => {
      const status = (error as { status?: unknown } | null)?.status;
      return typeof status === 'number' && status < 500 ? false : count < 2;
    },
  });
  const set = useMemo(() => new Set(query.data ?? []), [query.data]);
  const isStarred = useCallback((messageId: string) => set.has(messageId), [set]);
  return { isStarred, ids: query.data, isLoading: query.isLoading, isError: query.isError, refetch: query.refetch };
}

/**
 * Star / unstar one message. Optimistic (the label and the bubble's star flip at once), rolled
 * back with an alert if the server refuses, and guarded so a double tap cannot send two requests
 * for the same message.
 */
export function useToggleStar(scope: StarScope) {
  const { api } = useRuntime();
  const qc = useQueryClient();
  const idsKey = qk.starredIds(scope.kind, scope.id);
  const inFlight = useRef(new Set<string>());

  const mutation = useMutation({
    mutationFn: ({ messageId, on }: { messageId: string; on: boolean }) =>
      api.setMessageStar(scope.kind === 'channel' ? 'channel' : 'dm', messageId, on),
    onMutate: async ({ messageId, on }) => {
      await qc.cancelQueries({ queryKey: idsKey });
      const previous = qc.getQueryData<string[]>(idsKey);
      qc.setQueryData<string[]>(idsKey, applyStar(previous, messageId, on));
      // Star History shows the same stars: an unstar leaves it at once (a star arrives with the refetch below).
      const previousHistory = qc.getQueryData<StarHistoryData>(qk.starHistory);
      if (!on && previousHistory) qc.setQueryData<StarHistoryData>(qk.starHistory, removeFromHistory(previousHistory, messageId));
      if (scope.kind === 'channel' && !on) {
        qc.setQueryData<ChannelMessageDTO[]>(qk.channelStarred(scope.id), (list) => list?.filter((m) => m.id !== messageId));
      }
      return { previous, previousHistory };
    },
    onError: (error, { messageId, on }, ctx) => {
      // Undo only this message's flip. Restoring the snapshot would be a no-op when the ids query had not
      // loaded yet (`setQueryData(key, undefined)` changes nothing) and would leave a star the server refused.
      const wasStarred = ctx?.previous ? ctx.previous.includes(messageId) : !on;
      qc.setQueryData<string[]>(idsKey, (cur) => applyStar(cur, messageId, wasStarred));
      if (ctx?.previousHistory) qc.setQueryData(qk.starHistory, ctx.previousHistory);
      Alert.alert('Star', starFailureMessage(error));
    },
    onSettled: () => {
      void qc.invalidateQueries({ queryKey: idsKey });
      void qc.invalidateQueries({ queryKey: qk.starHistory });
      if (scope.kind === 'channel') void qc.invalidateQueries({ queryKey: qk.channelStarred(scope.id) });
    },
  });

  /** `starred` is the CURRENT state; the request asks for the opposite. */
  const toggle = useCallback(
    (messageId: string, starred: boolean) => {
      if (isUnsentMessageId(messageId) || inFlight.current.has(messageId)) return;
      inFlight.current.add(messageId);
      mutation.mutate({ messageId, on: !starred }, { onSettled: () => inFlight.current.delete(messageId) });
    },
    [mutation],
  );
  return { toggle };
}

/** The caller's starred messages in a channel — full messages, newest star first. */
export function useChannelStarredMessages(channelId: string) {
  const { api } = useRuntime();
  return useQuery({
    queryKey: qk.channelStarred(channelId),
    queryFn: () => api.channelStarredMessages(channelId),
    enabled: Boolean(channelId),
    retry: (count, error) => {
      const status = (error as { status?: unknown } | null)?.status;
      return typeof status === 'number' && status < 500 ? false : count < 2;
    },
  });
}

/** Page size of the Star History list. */
export const STAR_HISTORY_PAGE = 30;

/**
 * The caller's Star History: every message they starred in a DM or channel, newest star first, paged with the
 * server's opaque cursor ("load more" asks for the next page; a page never repeats or skips an entry). One
 * cache entry, shared with the conversation screens' stars (see `useToggleStar`), so a star set anywhere shows
 * here and one removed here shows everywhere.
 */
export function useStarHistory() {
  const { api } = useRuntime();
  return useInfiniteQuery({
    queryKey: qk.starHistory,
    initialPageParam: undefined as string | undefined,
    queryFn: ({ pageParam }): Promise<StarHistoryPageDTO> => api.starredMessages({ limit: STAR_HISTORY_PAGE, cursor: pageParam }),
    getNextPageParam: (last) => last.nextCursor,
    retry: (count, error) => {
      const status = (error as { status?: unknown } | null)?.status;
      return typeof status === 'number' && status < 500 ? false : count < 2;
    },
  });
}

/**
 * Unstar one entry from the history list. The entry leaves the list at once; if the server refuses (or the
 * network is down) the list is put back exactly as it was and the reason is shown, so the screen never keeps a
 * removal the server did not make. The same message's flag in its conversation, and Channel Info's list, follow.
 * A second tap on an entry whose request is still out is ignored.
 */
export function useUnstarFromHistory() {
  const { api } = useRuntime();
  const qc = useQueryClient();
  const inFlight = useRef(new Set<string>());

  const mutation = useMutation({
    mutationFn: ({ item }: { item: StarredMessageDTO }) => api.setMessageStar(item.kind === 'channel' ? 'channel' : 'dm', item.messageId, false),
    onMutate: async ({ item }) => {
      await qc.cancelQueries({ queryKey: qk.starHistory });
      const previousHistory = qc.getQueryData<StarHistoryData>(qk.starHistory);
      qc.setQueryData<StarHistoryData>(qk.starHistory, removeFromHistory(previousHistory, item.messageId));
      const scope = scopeOf(item);
      const idsKey = scope ? qk.starredIds(scope.kind, scope.id) : undefined;
      const previousIds = idsKey ? qc.getQueryData<string[]>(idsKey) : undefined;
      if (idsKey) qc.setQueryData<string[]>(idsKey, applyStar(previousIds, item.messageId, false));
      return { previousHistory, idsKey, previousIds };
    },
    onError: (error, { item }, ctx) => {
      if (ctx?.previousHistory) qc.setQueryData(qk.starHistory, ctx.previousHistory);
      // Put this message's star back (it was starred; we were removing it) without disturbing other ids.
      if (ctx?.idsKey) qc.setQueryData<string[]>(ctx.idsKey, (cur) => applyStar(cur, item.messageId, true));
      Alert.alert('Star', starFailureMessage(error));
    },
    onSettled: (_data, _error, { item }) => {
      void qc.invalidateQueries({ queryKey: qk.starHistory });
      const scope = scopeOf(item);
      if (scope) void qc.invalidateQueries({ queryKey: qk.starredIds(scope.kind, scope.id) });
      if (item.channelId) void qc.invalidateQueries({ queryKey: qk.channelStarred(item.channelId) });
    },
  });

  const unstar = useCallback(
    (item: StarredMessageDTO) => {
      if (inFlight.current.has(item.messageId)) return;
      inFlight.current.add(item.messageId);
      mutation.mutate({ item }, { onSettled: () => inFlight.current.delete(item.messageId) });
    },
    [mutation],
  );
  return { unstar };
}

/** The conversation or channel whose "ids I starred" list an entry belongs to. */
function scopeOf(item: StarredMessageDTO): StarScope | null {
  if (item.kind === 'channel') return item.channelId ? { kind: 'channel', id: item.channelId } : null;
  return item.conversationId ? { kind: 'chat', id: item.conversationId } : null;
}

