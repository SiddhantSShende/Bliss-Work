import type { FeatureMap } from '@taskboard/app/lib/featureControl/effective';

export type ChatSegment = 'chats' | 'channels' | 'mail';

const SEGMENT_FEATURE = { chats: 'module.chats', channels: 'module.channels', mail: 'module.mail' } as const;

/** The Chats-tab segments that are switched on, in display order. Empty = the whole tab is unavailable. */
export function enabledChatSegments(features: FeatureMap): ChatSegment[] {
  return (['chats', 'channels', 'mail'] as const).filter((s) => features[SEGMENT_FEATURE[s]]);
}

/** The segment to show: the requested one if it is on, otherwise the first that is. null when none is. */
export function effectiveChatSegment(requested: ChatSegment, enabled: readonly ChatSegment[]): ChatSegment | null {
  return enabled.includes(requested) ? requested : (enabled[0] ?? null);
}
