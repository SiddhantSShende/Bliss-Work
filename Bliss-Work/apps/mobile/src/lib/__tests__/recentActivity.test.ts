import type { ChannelDTO, ConversationDTO, StickyTaskDTO } from '@taskboard/shared';
import { RECENT_ACTIVITY_LIMIT, recentActivity } from '../recentActivity';

const ME = 'me-1';
const iso = (minsAgo: number) => new Date(Date.now() - minsAgo * 60_000).toISOString();

const convo = (over: Partial<ConversationDTO> = {}): ConversationDTO => ({
  id: 'c1', peerId: 'u-asha', peerUsername: 'asha.rao', peerDisplayName: 'Asha Rao', lastMessage: 'lunch?', lastMessageAt: iso(5),
  lastMessageSender: 'Asha Rao', lastMessageSenderId: 'u-asha', cleared: false, unread: 1, blockedByMe: false, blockedByPeer: false, ...over,
});
const channel = (over: Partial<ChannelDTO> = {}): ChannelDTO => ({
  id: 'ch1', name: 'ops', memberCount: 4, isLocked: false, createdBy: 'u1', myRole: 'member', lastMessage: 'deploy done', lastMessageAt: iso(10),
  lastMessageSender: 'Ravi', lastMessageSenderId: 'u-ravi', cleared: false, unread: 0, ...over,
}) as ChannelDTO;
const task = (over: Partial<StickyTaskDTO> = {}): StickyTaskDTO => ({
  taskId: 't1', orgId: 'o', title: 'Review the test plan', description: '', senderId: 'u-sid', senderUsername: 'sid', senderDisplayName: 'Siddhant Shende',
  myStatus: 'SENT', actions: [], statusVersion: 1, assignedAt: iso(30), acknowledgedAt: null, reviewRating: null, ...over,
}) as StickyTaskDTO;

describe('recentActivity', () => {
  it('is empty with nothing to show', () => {
    expect(recentActivity({})).toEqual([]);
    expect(recentActivity({ conversations: [], channels: [], tasks: [], meId: ME })).toEqual([]);
    expect(recentActivity({ conversations: [convo()], limit: 0 })).toEqual([]);
  });

  it('turns each kind into a row that names who did it, says what, and knows when', () => {
    const items = recentActivity({ conversations: [convo()], channels: [channel()], tasks: [task()], meId: ME });
    const byKind = Object.fromEntries(items.map((i) => [i.target.kind, i]));
    expect(byKind.chat).toMatchObject({ actorName: 'Asha Rao', actorId: 'u-asha', description: 'lunch?', fresh: true });
    expect(byKind.channel).toMatchObject({ actorName: 'Ravi', description: '#ops: deploy done', fresh: false });
    expect(byKind.task).toMatchObject({ actorName: 'Siddhant Shende', actorId: 'u-sid', description: 'Assigned you a task: Review the test plan', fresh: true });
  });

  it('is newest first across all three sources', () => {
    const items = recentActivity({
      conversations: [convo({ lastMessageAt: iso(50), id: 'old' })],
      channels: [channel({ lastMessageAt: iso(2) })],
      tasks: [task({ assignedAt: iso(20) })],
      meId: ME,
    });
    expect(items.map((i) => i.target.kind)).toEqual(['channel', 'task', 'chat']);
    expect(items.map((i) => i.atMs)).toEqual([...items.map((i) => i.atMs)].sort((a, b) => b - a));
  });

  it('is capped, to five by default', () => {
    const many = Array.from({ length: 9 }, (_, i) => convo({ id: `c${i}`, lastMessageAt: iso(i + 1) }));
    expect(recentActivity({ conversations: many, meId: ME })).toHaveLength(RECENT_ACTIVITY_LIMIT);
    expect(recentActivity({ conversations: many, meId: ME, limit: 2 })).toHaveLength(2);
  });

  it('leaves out your own messages and tasks you assigned to yourself', () => {
    const out = recentActivity({
      conversations: [convo({ lastMessageSenderId: ME })],
      channels: [channel({ lastMessageSenderId: ME })],
      tasks: [task({ senderId: ME })],
      meId: ME,
    });
    expect(out).toEqual([]);
  });

  it('leaves out cleared, blocked and empty conversations, and rows with no readable time', () => {
    expect(recentActivity({ conversations: [convo({ cleared: true })], meId: ME })).toEqual([]);
    expect(recentActivity({ conversations: [convo({ blockedByMe: true })], meId: ME })).toEqual([]);
    expect(recentActivity({ conversations: [convo({ blockedByPeer: true })], meId: ME })).toEqual([]);
    expect(recentActivity({ conversations: [convo({ lastMessage: null })], meId: ME })).toEqual([]);
    expect(recentActivity({ conversations: [convo({ lastMessageAt: null })], meId: ME })).toEqual([]);
    expect(recentActivity({ tasks: [task({ assignedAt: 'not a date' })], meId: ME })).toEqual([]);
    expect(recentActivity({ channels: [channel({ cleared: true })], meId: ME })).toEqual([]);
  });

  it('never lists the same task twice', () => {
    const out = recentActivity({ tasks: [task(), task({ title: 'again' })], meId: ME });
    expect(out).toHaveLength(1);
  });

  it('falls back to the handle when a real name is missing, and to "Someone" for an unnamed channel sender', () => {
    const out = recentActivity({
      conversations: [convo({ peerDisplayName: undefined })],
      channels: [channel({ lastMessageSender: '', lastMessageSenderId: '' })],
      tasks: [task({ senderDisplayName: undefined })],
      meId: ME,
    });
    expect(out.map((i) => i.actorName).sort()).toEqual(['Someone', 'asha.rao', 'sid']);
    expect(out.find((i) => i.target.kind === 'channel')!.actorId).toBeUndefined();
  });

  it('describes an attachment as what it is, never as raw envelope text', () => {
    const envelope = `Photo\u001f${JSON.stringify({ v: 2, kind: 'media', items: [{ id: 'a', name: 'p.jpg', size: 1, mime: 'image/jpeg' }] })}`;
    const [item] = recentActivity({ conversations: [convo({ lastMessage: envelope })], meId: ME });
    expect(item!.description).not.toContain('{');
    expect(item!.description.length).toBeGreaterThan(0);
  });

  it('collapses line breaks so a description reads on one flowing line', () => {
    const [item] = recentActivity({ conversations: [convo({ lastMessage: 'line one\n\n   line two' })], meId: ME });
    expect(item!.description).toBe('line one line two');
  });

  it('a task is only "new" until you have acted on it', () => {
    expect(recentActivity({ tasks: [task({ myStatus: 'SENT' })], meId: ME })[0]!.fresh).toBe(true);
    expect(recentActivity({ tasks: [task({ myStatus: 'ACKNOWLEDGED' })], meId: ME })[0]!.fresh).toBe(false);
  });

  it('carries what each row needs to open the thing it is about', () => {
    const items = recentActivity({ conversations: [convo()], channels: [channel()], tasks: [task()], meId: ME });
    const targets = Object.fromEntries(items.map((i) => [i.target.kind, i.target]));
    expect(targets.chat).toEqual({ kind: 'chat', conversationId: 'c1', peerId: 'u-asha', peerName: 'Asha Rao' });
    expect(targets.channel).toEqual({ kind: 'channel', channelId: 'ch1', channelName: 'ops' });
    expect(targets.task).toEqual({ kind: 'task', taskId: 't1' });
  });
});
