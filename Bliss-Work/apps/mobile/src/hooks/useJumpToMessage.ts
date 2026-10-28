import { useCallback, useEffect, useRef, useState, type RefObject } from 'react';
import { Alert, type FlatList } from 'react-native';

/** How many older pages a jump will load while looking for its target before giving up. */
export const MAX_JUMP_PAGES = 30;
/** How long the target stays tinted. */
export const HIGHLIGHT_MS = 2500;

interface Options<T extends { id: string }> {
  /** The message to go to (a route param); undefined = nothing to do. */
  focusMessageId: string | undefined;
  /** The list as rendered (newest first, for the inverted conversation list). */
  listData: readonly T[];
  listRef: RefObject<FlatList<T> | null>;
  isLoading: boolean;
  hasNextPage: boolean | undefined;
  isFetchingNextPage: boolean;
  fetchNextPage: () => unknown;
  /** Forget the target once handled (clears the route param), so returning to the screen does not jump again. */
  clearFocus: () => void;
  /** A search filter would hide the target: when one is open, close it and wait. */
  searchOpen?: boolean;
  closeSearch?: () => void;
  /** Wording of the alert when the message cannot be found, e.g. "That message is no longer in this channel." */
  notFoundMessage: string;
}

/**
 * "Go to the original message" — from Star History, or Channel Info → Starred Messages. Find it in what is
 * loaded, loading older pages while it is not, then scroll to it and tint it for a moment. It GIVES UP, with a
 * clear message, when the history runs out or after MAX_JUMP_PAGES pages (the message was deleted, hidden by
 * this user, or the person left the conversation) — never paging forever and never crashing on a missing row.
 *
 * Returns the id to highlight and the FlatList's `onScrollToIndexFailed`, which must be wired (rows that are
 * not measured yet cannot be scrolled to directly: it jumps near and retries once they exist).
 */
export function useJumpToMessage<T extends { id: string }>(o: Options<T>) {
  const { focusMessageId, listData, listRef, isLoading, hasNextPage, isFetchingNextPage, fetchNextPage, clearFocus, searchOpen, closeSearch, notFoundMessage } = o;
  const [highlightId, setHighlightId] = useState<string | null>(null);
  const jumpPages = useRef(0);
  /** The target already reported as missing: one alert per target, whatever re-renders follow. */
  const reportedMissing = useRef<string | undefined>(undefined);

  useEffect(() => {
    jumpPages.current = 0;
    reportedMissing.current = undefined;
  }, [focusMessageId]);

  useEffect(() => {
    if (!focusMessageId || isLoading) return;
    if (searchOpen) {
      closeSearch?.(); // a search filter would hide the target
      return;
    }
    const index = listData.findIndex((m) => m.id === focusMessageId);
    if (index >= 0) {
      const timer = setTimeout(() => {
        listRef.current?.scrollToIndex({ index, animated: true, viewPosition: 0.5 });
        setHighlightId(focusMessageId);
        clearFocus();
      }, 150);
      return () => clearTimeout(timer);
    }
    if (isFetchingNextPage) return;
    if (hasNextPage && jumpPages.current < MAX_JUMP_PAGES) {
      jumpPages.current += 1;
      void fetchNextPage();
      return;
    }
    if (reportedMissing.current === focusMessageId) return;
    reportedMissing.current = focusMessageId;
    clearFocus();
    Alert.alert('Message not found', notFoundMessage);
    // The effect is driven by the list and the loading flags; the callbacks are intentionally not dependencies.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [focusMessageId, listData, isLoading, hasNextPage, isFetchingNextPage, searchOpen]);

  useEffect(() => {
    if (!highlightId) return;
    const timer = setTimeout(() => setHighlightId(null), HIGHLIGHT_MS);
    return () => clearTimeout(timer);
  }, [highlightId]);

  const onScrollToIndexFailed = useCallback(
    ({ index, averageItemLength }: { index: number; averageItemLength: number }) => {
      // The target's row has not been measured yet: jump near it, then retry once it exists.
      listRef.current?.scrollToOffset({ offset: index * averageItemLength, animated: false });
      setTimeout(() => listRef.current?.scrollToIndex({ index, animated: true, viewPosition: 0.5 }), 200);
    },
    [listRef],
  );

  return { highlightId, onScrollToIndexFailed };
}
