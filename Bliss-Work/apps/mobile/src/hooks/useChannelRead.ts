import { useEffect, useMemo, useRef } from 'react';
import type { ViewToken } from 'react-native';
import { useQueryClient } from '@tanstack/react-query';
import type { ChannelMessageDTO } from '@taskboard/shared';
import { useRuntime } from '@taskboard/app/lib/runtime';
import { createReadTracker, type ReadTracker } from '../lib/channelReadTracker';
import { isUnsentMessageId } from '../lib/starredMessages';
import { qk } from './queryKeys';

/**
 * A message counts as read when it has actually been ON SCREEN for a moment while the channel is the focused
 * screen and the app is in the foreground — and not otherwise. This is the only place a mobile channel read is
 * recorded (`POST /channels/{id}/read`, one cursor per member). See lib/channelReadTracker.ts for every rule.
 *
 * Wire the returned `onViewableItemsChanged` and `viewabilityConfig` straight onto the message FlatList. Both are
 * referentially stable, as FlatList requires.
 *
 * `active` is "the person is looking at this channel": the screen is focused AND the app is in the foreground.
 *
 * After a position is accepted the channel list is refetched, because its unread badge is computed from the same
 * cursor and would otherwise keep showing the old count (web does the same).
 */
export function useChannelRead(channelId: string, active: boolean) {
  const { api } = useRuntime();
  const qc = useQueryClient();
  const apiRef = useRef(api);
  apiRef.current = api;
  const trackerRef = useRef<ReadTracker | null>(null);

  // One tracker per channel; switching channel starts clean so a position can never leak across channels.
  useEffect(() => {
    const tracker = createReadTracker({
      send: (seq) => apiRef.current.markChannelRead(channelId, seq),
      setTimer: (fn, ms) => setTimeout(fn, ms),
      clearTimer: (h) => clearTimeout(h as ReturnType<typeof setTimeout>),
      onAcked: () => void qc.invalidateQueries({ queryKey: qk.channels }),
    });
    trackerRef.current = tracker;
    return () => {
      tracker.dispose();
      if (trackerRef.current === tracker) trackerRef.current = null;
    };
  }, [channelId, qc]);

  useEffect(() => {
    trackerRef.current?.setActive(active);
  }, [active, channelId]);

  const onViewableItemsChanged = useRef(({ viewableItems }: { viewableItems: ViewToken[] }) => {
    const seqs = viewableItems
      .map((v) => v.item as ChannelMessageDTO | undefined)
      .filter((m): m is ChannelMessageDTO => !!m && typeof m.id === 'string' && !isUnsentMessageId(m.id))
      .map((m) => m.seq);
    trackerRef.current?.visible(seqs);
  }).current;

  // A message is "viewed" once at least half of it is showing for half a second: scrolling past does not count.
  const viewabilityConfig = useMemo(() => ({ itemVisiblePercentThreshold: 50, minimumViewTime: 500 }), []);

  return { onViewableItemsChanged, viewabilityConfig };
}
