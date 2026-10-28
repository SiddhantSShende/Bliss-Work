import { useMemo, useRef } from 'react';
import { keepPreviousData, useInfiniteQuery, useQuery } from '@tanstack/react-query';
import { ApiError, type ChannelSeenByDTO } from '@taskboard/shared';
import { useRuntime } from '@taskboard/app/lib/runtime';
import { seenCountsFromReceipts, toSeenCounts, type SeenCount } from '../lib/channelSeen';

/** How often the sender's view refreshes while the channel is in front of them. The channel wire carries no read
 *  event, so asking again is how a new reader appears without reopening the screen (web does the same, every 30 s). */
export const SEEN_POLL_MS = 20_000;
export const SEEN_SHEET_POLL_MS = 15_000;
export const SEEN_PAGE_SIZE = 50;

const channelSeenKey = (channelId: string) => ['channelSeen', channelId] as const;

/** An older server without the Seen By endpoints answers 404 (or 405): fall back to what it does have. */
const isMissingEndpoint = (e: unknown) => e instanceof ApiError && (e.status === 404 || e.status === 405 || e.status === 501);

/**
 * "Seen by N" for my own messages in this channel — ONE batched request for all of them, not one per message,
 * whose answer does not grow with the channel's size. `messageIds` is my own confirmed messages (see
 * lib/channelSeen.ownConfirmedMessageIds).
 *
 * It refreshes every SEEN_POLL_MS while `active` (the channel focused and the app in the foreground) and when the
 * set of messages changes; the previous counts stay on screen while the new ones load, so badges do not flicker.
 * Unchanged answers keep their identity, so rows do not re-render when nothing moved.
 *
 * Failures show nothing rather than something false: the bubble just shows "sent".
 */
export function useChannelSeenCounts(channelId: string, messageIds: readonly string[], active: boolean): ReadonlyMap<string, SeenCount> | undefined {
  const { api } = useRuntime();
  const legacy = useRef(false);
  const key = messageIds.join(',');
  const query = useQuery({
    queryKey: [...channelSeenKey(channelId), 'counts', key] as const,
    enabled: messageIds.length > 0,
    placeholderData: keepPreviousData,
    refetchInterval: active ? SEEN_POLL_MS : false,
    retry: 1,
    queryFn: async () => {
      const ids = [...messageIds];
      if (!legacy.current) {
        try {
          return toSeenCounts(await api.channelSeenCounts(channelId, ids));
        } catch (e) {
          if (!isMissingEndpoint(e)) throw e;
          legacy.current = true;
        }
      }
      return seenCountsFromReceipts(await api.channelReadReceipts(channelId, ids), ids);
    },
    // Same content => same object: no re-render when a poll finds nothing new.
    structuralSharing: (old, next) => {
      const a = old as Map<string, SeenCount> | undefined;
      const b = next as Map<string, SeenCount>;
      if (a && a.size === b.size && [...b].every(([id, c]) => a.get(id)?.seen === c.seen && a.get(id)?.eligible === c.eligible)) return a;
      return b;
    },
  });
  return query.data;
}

/** A page of one list, plus whether the server could only answer the "seen" half (an older server). */
export type SeenByPage = ChannelSeenByDTO & { legacy?: boolean };

/**
 * One list (Seen or Not Seen Yet) for one message, paged `SEEN_PAGE_SIZE` at a time with "load more" — a big
 * channel is never fetched whole. Refreshes while the sheet is open. Only the message's sender may ask: anyone
 * else gets a 403 from the server, which surfaces as an error here.
 *
 * Against an older server, the Seen list comes from the per-reader receipts it does have; the Not Seen list
 * cannot be known, and is reported as unavailable instead of being guessed.
 */
export function useChannelSeenBy(channelId: string, messageId: string | undefined, status: 'seen' | 'unseen', enabled: boolean) {
  const { api } = useRuntime();
  const query = useInfiniteQuery({
    queryKey: [...channelSeenKey(channelId), 'by', messageId ?? '', status] as const,
    enabled: enabled && !!messageId,
    initialPageParam: 0,
    refetchInterval: enabled ? SEEN_SHEET_POLL_MS : false,
    retry: (count, e) => !(e instanceof ApiError && (e.status === 403 || e.status === 404)) && count < 1,
    queryFn: async ({ pageParam }): Promise<SeenByPage> => {
      try {
        return await api.channelMessageSeenBy(channelId, messageId!, { status, limit: SEEN_PAGE_SIZE, offset: pageParam });
      } catch (e) {
        if (!isMissingEndpoint(e)) throw e;
        const base = { messageId: messageId!, status, seenCount: 0, eligibleCount: 0, hasMore: false, legacy: true } as const;
        if (status === 'unseen') return { ...base, members: [] };
        const rows = (await api.channelReadReceipts(channelId, [messageId!])).filter((r) => r.messageId === messageId);
        return {
          ...base,
          seenCount: rows.length,
          members: rows.map((r) => ({ userId: r.readerId, name: r.readerName, readAt: r.readAt || undefined })),
        };
      }
    },
    getNextPageParam: (last, all) => (last.hasMore ? all.reduce((n, p) => n + p.members.length, 0) : undefined),
  });

  const pages = query.data?.pages;
  return useMemo(
    () => ({
      members: pages?.flatMap((p) => p.members) ?? [],
      /** Totals from the newest page. */
      seenCount: pages?.[0]?.seenCount,
      eligibleCount: pages?.[0]?.eligibleCount,
      legacy: pages?.[0]?.legacy === true,
      isLoading: query.isLoading,
      isError: query.isError,
      error: query.error,
      refetch: query.refetch,
      hasNextPage: query.hasNextPage,
      isFetchingNextPage: query.isFetchingNextPage,
      fetchNextPage: query.fetchNextPage,
    }),
    [pages, query.isLoading, query.isError, query.error, query.refetch, query.hasNextPage, query.isFetchingNextPage, query.fetchNextPage],
  );
}
