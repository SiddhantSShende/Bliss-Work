import type { ChannelDTO, UserDTO } from '@taskboard/shared';
import {
  allSelected,
  channelRecipients,
  countByKind,
  deselectAll,
  filterRecipients,
  forwardMessageFor,
  memberRecipients,
  recipientKey,
  selectAll,
  selectedRecipients,
  selectionSummary,
  summarizeForward,
  toggle,
} from '../forwardRecipients';

const user = (n: number, over: Partial<UserDTO> = {}): UserDTO =>
  ({ id: `u${n}`, orgId: 'o', username: `user${n}`, displayName: `Person ${n}`, email: `p${n}@x.io`, roles: ['member'], avatarUrl: null, ...over }) as UserDTO;
const channel = (name: string, over: Partial<ChannelDTO> = {}): ChannelDTO =>
  ({ id: `c-${name}`, name, memberCount: 3, lastMessage: null, lastMessageAt: null, lastMessageSender: '', lastMessageSenderId: '', cleared: false, unread: 0, isLocked: false, iAmMember: true, createdBy: '', myRole: 'member', ...over }) as ChannelDTO;

const members = memberRecipients([user(1), user(2, { displayName: 'Priya Kapoor', roles: ['org_admin'] }), user(3)]);
const channels = channelRecipients([channel('random'), channel('design', { memberCount: 1 }), channel('ops', { isLocked: true })]);

describe('recipients', () => {
  it('members carry name, role and photo; channels are sorted A→Z with member counts', () => {
    expect(members.map((m) => [m.kind, m.name, m.subtitle])).toEqual([
      ['user', 'Person 1', 'Member'],
      ['user', 'Priya Kapoor', 'Admin'],
      ['user', 'Person 3', 'Member'],
    ]);
    expect(channels.map((c) => [c.name, c.subtitle])).toEqual([
      ['design', '1 member'],
      ['ops', '3 members · Private'],
      ['random', '3 members'],
    ]);
  });
  it('a member and a channel with the same id never collide', () => {
    expect(recipientKey({ kind: 'user', id: 'x' })).not.toBe(recipientKey({ kind: 'channel', id: 'x' }));
  });
});

describe('search finds members AND channels', () => {
  it('matches names, case-insensitively, by every word', () => {
    expect(filterRecipients(members, 'priya').map((r) => r.name)).toEqual(['Priya Kapoor']);
    expect(filterRecipients(channels, 'DES').map((r) => r.name)).toEqual(['design']);
    expect(filterRecipients(members, 'person 3').map((r) => r.name)).toEqual(['Person 3']);
  });
  it('can match the subtitle (role / privacy)', () => {
    expect(filterRecipients(members, 'admin').map((r) => r.name)).toEqual(['Priya Kapoor']);
    expect(filterRecipients(channels, 'private').map((r) => r.name)).toEqual(['ops']);
  });
  it('an empty query matches everything, a stray one matches nothing', () => {
    expect(filterRecipients([...members, ...channels], '   ')).toHaveLength(6);
    expect(filterRecipients([...members, ...channels], 'zzz')).toEqual([]);
  });
});

describe('Select All', () => {
  const everyone = [...members, ...channels];

  it('selects every member and every channel, then deselects them all', () => {
    const all = selectAll(new Set(), everyone);
    expect(all.size).toBe(6);
    expect(allSelected(all, everyone)).toBe(true);
    const none = deselectAll(all, everyone);
    expect(none.size).toBe(0);
    expect(allSelected(none, everyone)).toBe(false);
  });
  it('only reaches what the search shows; picks hidden by the search are kept (not claimed, not dropped)', () => {
    const picked = toggle(new Set(), members[0]!); // Person 1 picked earlier
    const visible = filterRecipients(everyone, 'design');
    const next = selectAll(picked, visible);
    expect([...next].sort()).toEqual([recipientKey(members[0]!), recipientKey(channels[0]!)].sort());
    expect(allSelected(next, everyone)).toBe(false);
    const cleared = deselectAll(next, visible);
    expect([...cleared]).toEqual([recipientKey(members[0]!)]);
  });
  it('supports only members, or only channels', () => {
    expect(selectedRecipients(selectAll(new Set(), members), members, channels).every((r) => r.kind === 'user')).toBe(true);
    const onlyChannels = selectedRecipients(selectAll(new Set(), channels), members, channels);
    expect(onlyChannels).toHaveLength(3);
    expect(onlyChannels.every((r) => r.kind === 'channel')).toBe(true);
  });
  it('an empty list is never "all selected" (nothing to select)', () => {
    expect(allSelected(new Set(), [])).toBe(false);
    expect(selectAll(new Set(), []).size).toBe(0);
  });
  it('toggle adds then removes one recipient without touching the input set', () => {
    const base = new Set<string>();
    const on = toggle(base, channels[0]!);
    expect(on.has(recipientKey(channels[0]!))).toBe(true);
    expect(base.size).toBe(0);
    expect(toggle(on, channels[0]!).size).toBe(0);
  });
  it('selectedRecipients lists members first, then channels, and ignores keys that no longer exist', () => {
    const sel = new Set([recipientKey(channels[1]!), recipientKey(members[2]!), 'user:gone']);
    expect(selectedRecipients(sel, members, channels).map((r) => r.name)).toEqual(['Person 3', 'ops']);
  });
});

describe('counts', () => {
  it('describes the selection by kind', () => {
    expect(countByKind([...members.slice(0, 2), channels[0]!])).toEqual({ members: 2, channels: 1, total: 3 });
    expect(selectionSummary([])).toBe('None selected');
    expect(selectionSummary([members[0]!])).toBe('1 selected · 1 member');
    expect(selectionSummary([...members, channels[0]!])).toBe('4 selected · 3 members, 1 channel');
    expect(selectionSummary([channels[0]!, channels[1]!])).toBe('2 selected · 2 channels');
  });
});

describe('what the forward reports', () => {
  const targets = [members[0]!, channels[0]!, channels[1]!];
  const result = (r: Array<[RecipientKindLike, string, boolean, string?]>) => r.map(([targetKind, targetId, ok, error]) => ({ targetKind, targetId, ok, error }));
  type RecipientKindLike = 'user' | 'channel';

  it('all delivered', () => {
    const out = summarizeForward(targets, result([['user', 'u1', true], ['channel', 'c-design', true], ['channel', 'c-ops', true]]));
    expect(out.delivered).toBe(3);
    expect(forwardMessageFor(out, 3).title).toBe('Message forwarded to 3 recipients');
    expect(forwardMessageFor(summarizeForward([members[0]!], result([['user', 'u1', true]])), 1).title).toBe('Message forwarded');
  });
  it('names who did not get it, and why, when only some did', () => {
    const out = summarizeForward(targets, result([['user', 'u1', true], ['channel', 'c-design', false, 'forbidden'], ['channel', 'c-ops', false, 'internal']]));
    expect(out.delivered).toBe(1);
    const msg = forwardMessageFor(out, 3);
    expect(msg.title).toBe('Forwarded with errors');
    expect(msg.body).toContain('Delivered to 1 of 3');
    expect(msg.body).toContain("• design — you can't send there");
    expect(msg.body).toContain("• ops — it couldn't be delivered");
  });
  it('a destination the server never answered for counts as not delivered', () => {
    const out = summarizeForward(targets, result([['user', 'u1', true]]));
    expect(out.failed.map((f) => f.recipient.name)).toEqual(['design', 'ops']);
  });
  it('nobody got it', () => {
    const out = summarizeForward([members[0]!], result([['user', 'u1', false, 'forbidden']]));
    expect(forwardMessageFor(out, 1)).toEqual({ title: "Couldn't forward message", body: "Person 1: you can't send there." });
    const many = summarizeForward(targets, result([]));
    expect(forwardMessageFor(many, 3).body).toBe("It wasn't delivered to anyone. Please try again.");
  });
});
