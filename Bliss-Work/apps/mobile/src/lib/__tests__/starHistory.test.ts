import type { StarredMessageDTO } from '@taskboard/shared';
import { encodeLocation, encodeMedia } from '@taskboard/app/chatEnvelope';
import { flattenHistory, removeFromHistory, starContentKind, starredWhen, starScopeLabel, starTarget } from '../starHistory';

const U = (n: number) => `00000000-0000-4000-8000-${String(n).padStart(12, '0')}`;
const item = (over: Partial<StarredMessageDTO> = {}): StarredMessageDTO => ({
  messageId: U(1), kind: 'channel', starredAt: '2026-10-12T09:00:00.000Z', channelId: U(9), scopeName: 'design', seq: 1, senderId: U(2),
  senderUsername: 'bob', senderDisplayName: 'Bob Rao', body: 'hello', createdAt: '2026-10-10T08:00:00.000Z', ...over,
});
const media = (mime: string, name = 'f') => encodeMedia([{ id: 'a', name, size: 10, mime }]);

describe('starContentKind', () => {
  it('tells text, links, photos, videos, audio, files and locations apart', () => {
    expect(starContentKind('just words')).toBe('text');
    expect(starContentKind('see https://example.com/page please')).toBe('link');
    expect(starContentKind('and www.example.com')).toBe('link');
    expect(starContentKind(media('image/jpeg', 'p.jpg'))).toBe('image');
    expect(starContentKind(media('video/mp4', 'v.mp4'))).toBe('video');
    expect(starContentKind(media('audio/mpeg', 'a.mp3'))).toBe('audio');
    expect(starContentKind(media('application/pdf', 'r.pdf'))).toBe('file');
    expect(starContentKind(encodeLocation({ lat: 12.9, lng: 77.6, label: 'Office' }))).toBe('location');
  });
  it('a malformed envelope is just text, never a crash', () => {
    expect(starContentKind('hi\u001f{not json')).toBe('text');
    expect(starContentKind('')).toBe('text');
  });
});

describe('starScopeLabel / starTarget', () => {
  it('names the channel or the other person', () => {
    expect(starScopeLabel(item())).toBe('# design');
    expect(starScopeLabel(item({ kind: 'dm', scopeName: 'Bob Rao' }))).toBe('Bob Rao');
    expect(starScopeLabel(item({ scopeName: '' }))).toBe('# channel');
  });
  it('opens a channel entry at its channel and message', () => {
    expect(starTarget(item())).toEqual({ kind: 'channel', channelId: U(9), channelName: 'design', messageId: U(1) });
  });
  it('opens a DM entry at its conversation with the peer', () => {
    expect(starTarget(item({ kind: 'dm', channelId: undefined, conversationId: U(8), peerId: U(2), scopeName: 'Bob Rao' }))).toEqual({
      kind: 'dm', conversationId: U(8), peerId: U(2), peerName: 'Bob Rao', messageId: U(1),
    });
  });
  it('has no target when the ids to open it are missing (rather than a half-built route)', () => {
    expect(starTarget(item({ channelId: undefined }))).toBeNull();
    expect(starTarget(item({ kind: 'dm', channelId: undefined, conversationId: U(8), peerId: undefined }))).toBeNull();
    expect(starTarget(item({ kind: 'dm', channelId: undefined, conversationId: undefined, peerId: U(2) }))).toBeNull();
  });
});

describe('starredWhen', () => {
  const now = new Date(2026, 9, 12, 15, 0, 0);
  it('says today, yesterday, then the date (with the year only when it is another year)', () => {
    expect(starredWhen(new Date(2026, 9, 12, 9, 5).toISOString(), now)).toMatch(/^Starred today .*9:05/);
    expect(starredWhen(new Date(2026, 9, 11, 22, 30).toISOString(), now)).toMatch(/^Starred yesterday /);
    expect(starredWhen(new Date(2026, 8, 1, 8, 0).toISOString(), now)).toMatch(/^Starred Sep.* 1$/);
    expect(starredWhen(new Date(2025, 8, 1, 8, 0).toISOString(), now)).toMatch(/2025$/);
  });
  it('has nothing to say about an unreadable time', () => {
    expect(starredWhen('garbage', now)).toBeNull();
  });
});

describe('flattenHistory / removeFromHistory', () => {
  const data = { pages: [{ items: [item({ messageId: U(1) }), item({ messageId: U(2) })], nextCursor: 'c1' }, { items: [item({ messageId: U(2) }), item({ messageId: U(3) })] }], pageParams: [undefined, 'c1'] };
  it('lists every entry once, in order, even when a refetch repeated one across a page boundary', () => {
    expect(flattenHistory(data).map((i) => i.messageId)).toEqual([U(1), U(2), U(3)]);
    expect(flattenHistory(undefined)).toEqual([]);
  });
  it('removing an entry takes it out of every page and leaves the cursors alone', () => {
    const out = removeFromHistory(data, U(2))!;
    expect(out.pages.map((p) => p.items.map((i) => i.messageId))).toEqual([[U(1)], [U(3)]]);
    expect(out.pages[0]!.nextCursor).toBe('c1');
    expect(out.pageParams).toEqual([undefined, 'c1']);
    expect(data.pages[0]!.items).toHaveLength(2); // the original is untouched
  });
  it('removing from nothing is nothing', () => {
    expect(removeFromHistory(undefined, U(1))).toBeUndefined();
  });
});
