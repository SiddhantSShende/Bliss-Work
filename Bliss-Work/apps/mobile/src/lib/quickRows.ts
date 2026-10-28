import type { ChannelDTO } from '@taskboard/shared';

/** "12 members" / "1 member"; null when the server did not give a usable count, so no number is ever invented. */
export function memberCountText(count: number | null | undefined): string | null {
  if (typeof count !== 'number' || !Number.isFinite(count) || count < 0) return null;
  return `${count} ${count === 1 ? 'member' : 'members'}`;
}

/** Secondary line of a channel result in Quick Access: "Channel • 12 members" (just "Channel" without a count). */
export function channelResultSubtitle(channel: Pick<ChannelDTO, 'memberCount'>): string {
  const members = memberCountText(channel.memberCount);
  return members ? `Channel • ${members}` : 'Channel';
}
