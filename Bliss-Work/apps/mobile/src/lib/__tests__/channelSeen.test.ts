import type { ChannelReadReceiptDTO } from '@taskboard/shared';
import { ownConfirmedMessageIds, receiptView, seenByTime, seenCountsFromReceipts, SEEN_IDS_MAX, seenSummary, toSeenCounts } from '../channelSeen';

const ME = 'me';
const msg = (id: string, senderId = ME, extra: object = {}) => ({ id, senderId, ...extra });

describe('ownConfirmedMessageIds', () => {
  it('is only my own messages, in order', () => {
    expect(ownConfirmedMessageIds([msg('a'), msg('b', 'other'), msg('c')], ME)).toEqual(['a', 'c']);
  });
  it('skips unsent (optimistic) messages and deleted ones', () => {
    expect(ownConfirmedMessageIds([msg('a'), msg('temp:123'), msg('d', ME, { deletedForAll: true }), msg('e')], ME)).toEqual(['a', 'e']);
  });
  it('asks for nothing when the user is not known', () => {
    expect(ownConfirmedMessageIds([msg('a')], undefined)).toEqual([]);
  });
  it('keeps only the newest ones past the server cap', () => {
    const many = Array.from({ length: SEEN_IDS_MAX + 20 }, (_, i) => msg(`m${i}`));
    const ids = ownConfirmedMessageIds(many, ME);
    expect(ids).toHaveLength(SEEN_IDS_MAX);
    expect(ids[ids.length - 1]).toBe(`m${SEEN_IDS_MAX + 19}`);
  });
});

describe('receiptView — never "seen" without a persisted receipt', () => {
  const counts = toSeenCounts([
    { messageId: 'm1', seenCount: 3, eligibleCount: 12 },
    { messageId: 'm2', seenCount: 0, eligibleCount: 12 },
    { messageId: 'm3', seenCount: 5, eligibleCount: 5 },
    { messageId: 'm4', seenCount: 1, eligibleCount: 0 },
  ]);
  it('a message the server does not have yet is sending', () => {
    expect(receiptView('temp:abc', counts).state).toBe('sending');
  });
  it('seen by some: two ticks and the count', () => {
    expect(receiptView('m1', counts)).toMatchObject({ state: 'seen', label: 'Seen by 3' });
  });
  it('seen by everyone eligible says so', () => {
    expect(receiptView('m3', counts)).toMatchObject({ state: 'seen', label: 'Seen by all' });
  });
  it('nobody has read it, or the count has not loaded, or the id is unknown: just sent, no claim', () => {
    for (const r of [receiptView('m2', counts), receiptView('m9', counts), receiptView('m1', undefined)]) {
      expect(r.state).toBe('sent');
      expect(r.label).toBeUndefined();
    }
  });
  it('a count with no eligible total is not "all"', () => {
    const c = toSeenCounts([{ messageId: 'x', seenCount: 1, eligibleCount: 0 }]);
    expect(receiptView('x', c).label).toBe('Seen by 1');
  });
});

describe('seenCountsFromReceipts (older server)', () => {
  const r = (messageId: string, readerId: string): ChannelReadReceiptDTO => ({ messageId, readerId, readerName: readerId, readAt: '2026-10-12T09:00:00.000Z' });
  it('counts distinct readers per asked-about message, with the eligible total unknown', () => {
    const out = seenCountsFromReceipts([r('m1', 'a'), r('m1', 'b'), r('m1', 'a'), r('m2', 'a'), r('other', 'z')], ['m1', 'm2']);
    expect(out.get('m1')).toEqual({ seen: 2, eligible: null });
    expect(out.get('m2')).toEqual({ seen: 1, eligible: null });
    expect(out.has('other')).toBe(false);
  });
  it('shows "Seen by N" but never "Seen by all" without a total', () => {
    expect(receiptView('m1', seenCountsFromReceipts([r('m1', 'a')], ['m1'])).label).toBe('Seen by 1');
  });
});

describe('seenByTime', () => {
  const now = new Date(2026, 9, 12, 15, 0, 0);
  it('words it as "by", an upper bound', () => {
    expect(seenByTime(new Date(2026, 9, 12, 9, 5).toISOString(), now)).toMatch(/^by .*9:05/);
  });
  it('says yesterday, and adds the date for older ones', () => {
    expect(seenByTime(new Date(2026, 9, 11, 22, 30).toISOString(), now)).toMatch(/^by yesterday /);
    expect(seenByTime(new Date(2026, 8, 1, 8, 0).toISOString(), now)).toMatch(/^by .*Sep.* /);
  });
  it('has no time when there is none or it is unreadable', () => {
    expect(seenByTime(undefined, now)).toBeNull();
    expect(seenByTime('', now)).toBeNull();
    expect(seenByTime('not a date', now)).toBeNull();
  });
});

describe('seenSummary', () => {
  it('uses the total when known', () => {
    expect(seenSummary(3, 12)).toBe('Seen by 3 of 12');
    expect(seenSummary(3, null)).toBe('Seen by 3');
  });
});
