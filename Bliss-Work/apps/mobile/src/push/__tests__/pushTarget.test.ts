import { pushTargetFromData } from '../pushTarget';

const push = (kind: string, extra: Record<string, string> = {}) => ({ type: 'push', kind, notificationId: 'n1', ...extra });

describe('pushTargetFromData — where a tapped push lands', () => {
  it('a direct message opens that conversation with the real peer', () => {
    expect(pushTargetFromData(push('DM_MESSAGE', { conversationId: 'c1', senderId: 'u1', senderName: 'Rahul' }))).toEqual({
      kind: 'chat', conversationId: 'c1', peerId: 'u1', peerName: 'Rahul',
    });
  });

  it('a channel message opens that channel', () => {
    expect(pushTargetFromData(push('CHANNEL_MESSAGE', { channelId: 'ch1', channelName: 'general' }))).toEqual({
      kind: 'channel', channelId: 'ch1', channelName: 'general',
    });
  });

  it('every task kind opens that task', () => {
    for (const k of ['TASK_ASSIGNED', 'TASK_COMPLETED', 'TASK_ACKNOWLEDGED', 'TASK_WITHDRAWN', 'TASK_LEFT', 'TASK_IGNORED']) {
      expect(pushTargetFromData(push(k, { taskId: 't9' }))).toEqual({ kind: 'task', taskId: 't9' });
    }
  });

  it('a meeting invitation or schedule opens that meeting', () => {
    expect(pushTargetFromData(push('MEETING_INVITATION', { callId: 'm1' }))).toEqual({ kind: 'meeting', callId: 'm1' });
    expect(pushTargetFromData(push('MEETING_SCHEDULED', { callId: 'm2' }))).toEqual({ kind: 'meeting', callId: 'm2' });
  });

  it('being added to a channel opens it', () => {
    expect(pushTargetFromData(push('CHANNEL_ADDED', { channelId: 'ch2' }))).toEqual({ kind: 'channel', channelId: 'ch2', channelName: 'Channel' });
  });

  it('a channel rename push opens the channel under its new name', () => {
    expect(pushTargetFromData(push('CHANNEL_RENAMED', { channelId: 'ch3', channelName: 'ops-oncall' }))).toEqual({
      kind: 'channel', channelId: 'ch3', channelName: 'ops-oncall',
    });
  });

  it('missing or blank ids resolve to null — the app just opens, nothing crashes', () => {
    expect(pushTargetFromData(push('DM_MESSAGE', { conversationId: 'c1' }))).toBeNull(); // no senderId
    expect(pushTargetFromData(push('DM_MESSAGE', { senderId: 'u1' }))).toBeNull(); // no conversationId
    expect(pushTargetFromData(push('CHANNEL_MESSAGE'))).toBeNull();
    expect(pushTargetFromData(push('TASK_ASSIGNED', { taskId: '   ' }))).toBeNull();
    expect(pushTargetFromData(push('MEETING_INVITATION'))).toBeNull();
  });

  it('ignores anything that is not a server push, or an unknown kind', () => {
    expect(pushTargetFromData(undefined)).toBeNull();
    expect(pushTargetFromData(null)).toBeNull();
    expect(pushTargetFromData({})).toBeNull();
    expect(pushTargetFromData({ type: 'message', nav: {} })).toBeNull(); // the app's own local notification
    expect(pushTargetFromData({ type: 'task', taskId: 't1' })).toBeNull(); // the app's own local notification
    expect(pushTargetFromData(push('SOMETHING_NEW', { taskId: 't1' }))).toBeNull();
  });

  it('rejects non-string ids rather than passing garbage to navigation', () => {
    expect(pushTargetFromData({ type: 'push', kind: 'TASK_ASSIGNED', taskId: 123 })).toBeNull();
    expect(pushTargetFromData({ type: 'push', kind: 'DM_MESSAGE', conversationId: {}, senderId: [] })).toBeNull();
  });
});
