import { classifyFailure, runChatAction, type ChatActionDeps, type SessionState } from '../chatActions';

class FakeApiError extends Error {
  constructor(public status: number) {
    super(`http ${status}`);
  }
}

function setup(over: { session?: SessionState; sendError?: unknown[]; } = {}) {
  const errors = [...(over.sendError ?? [])];
  const calls: string[] = [];
  const reports: { clientId: string; ok: boolean; reason: string }[] = [];
  const fail = () => {
    const e = errors.shift();
    if (e) throw e;
  };
  const deps: ChatActionDeps = {
    api: {
      reply: jest.fn(async (...a: unknown[]) => { calls.push(`reply:${a.join('|')}`); fail(); return {} as never; }),
      sendChannelMessage: jest.fn(async (...a: unknown[]) => { calls.push(`channel:${a.join('|')}`); fail(); return {} as never; }),
      read: jest.fn(async (...a: unknown[]) => { calls.push(`read:${a.join('|')}`); fail(); }),
      markChannelRead: jest.fn(async (...a: unknown[]) => { calls.push(`markChannelRead:${a.join('|')}`); fail(); }),
    } as unknown as ChatActionDeps['api'],
    ensureSession: async () => over.session ?? 'ok',
    report: (r) => reports.push(r),
    sleep: async () => undefined,
  };
  return { deps, calls, reports };
}

describe('reply from a notification', () => {
  it('chat: posts to the conversation with the typed text, idempotent via clientMsgId, and reports success', async () => {
    const { deps, calls, reports } = setup();
    const out = await runChatAction({ action: 'reply', kind: 'chat', threadId: 'conv-1', text: '  On my way  ', clientId: 'cid-1' }, deps);
    expect(out).toEqual({ ok: true });
    expect(calls).toEqual(['reply:conv-1|On my way|cid-1']);
    expect(reports).toEqual([{ clientId: 'cid-1', ok: true, reason: '' }]);
  });

  it('channel: uses the channel send endpoint with the channel id', async () => {
    const { deps, calls } = setup();
    await runChatAction({ action: 'reply', kind: 'channel', threadId: 'ch-9', text: 'Done', clientId: 'cid-2' }, deps);
    expect(calls).toEqual(['channel:ch-9|Done|cid-2']);
  });

  it('expired authentication (refresh dead): nothing is sent, failure reason is "auth"', async () => {
    const { deps, calls, reports } = setup({ session: 'auth' });
    const out = await runChatAction({ action: 'reply', kind: 'chat', threadId: 'c', text: 'hi', clientId: 'x' }, deps);
    expect(out).toEqual({ ok: false, reason: 'auth' });
    expect(calls).toEqual([]);
    expect(reports).toEqual([{ clientId: 'x', ok: false, reason: 'auth' }]);
  });

  it('no network while restoring the session: reason "network", nothing sent', async () => {
    const { deps, calls } = setup({ session: 'network' });
    expect(await runChatAction({ action: 'reply', kind: 'chat', threadId: 'c', text: 'hi', clientId: 'x' }, deps)).toEqual({ ok: false, reason: 'network' });
    expect(calls).toEqual([]);
  });

  it('a 401 that survives the ApiClient refresh-and-retry is reported as "auth"', async () => {
    const { deps, reports } = setup({ sendError: [new FakeApiError(401)] });
    expect(await runChatAction({ action: 'reply', kind: 'chat', threadId: 'c', text: 'hi', clientId: 'x' }, deps)).toEqual({ ok: false, reason: 'auth' });
    expect(reports[0]).toMatchObject({ ok: false, reason: 'auth' });
  });

  it('offline (fetch rejects): retries once with the SAME clientMsgId, then reports "network"', async () => {
    const { deps, calls, reports } = setup({ sendError: [new TypeError('Network request failed'), new TypeError('Network request failed')] });
    const out = await runChatAction({ action: 'reply', kind: 'chat', threadId: 'c', text: 'hi', clientId: 'cid' }, deps);
    expect(out).toEqual({ ok: false, reason: 'network' });
    expect(calls).toEqual(['reply:c|hi|cid', 'reply:c|hi|cid']);
    expect(reports).toEqual([{ clientId: 'cid', ok: false, reason: 'network' }]);
  });

  it('a transient failure followed by success reports success once', async () => {
    const { deps, reports } = setup({ sendError: [new TypeError('Network request failed')] });
    expect(await runChatAction({ action: 'reply', kind: 'chat', threadId: 'c', text: 'hi', clientId: 'cid' }, deps)).toEqual({ ok: true });
    expect(reports).toEqual([{ clientId: 'cid', ok: true, reason: '' }]);
  });

  it('403 (no longer allowed to post) is not retried', async () => {
    const { deps, calls } = setup({ sendError: [new FakeApiError(403)] });
    expect(await runChatAction({ action: 'reply', kind: 'channel', threadId: 'ch', text: 'hi', clientId: 'x' }, deps)).toEqual({ ok: false, reason: 'forbidden' });
    expect(calls).toHaveLength(1);
  });

  it('rejects an empty or malformed request without touching the API', async () => {
    const { deps, calls } = setup();
    expect(await runChatAction({ action: 'reply', kind: 'chat', threadId: 'c', text: '   ', clientId: 'x' }, deps)).toEqual({ ok: false, reason: 'unknown' });
    expect(await runChatAction({ action: 'reply', kind: 'nope', threadId: 'c', text: 'hi', clientId: 'x' }, deps)).toEqual({ ok: false, reason: 'unknown' });
    expect(await runChatAction({ action: 'reply', kind: 'chat', threadId: '', text: 'hi', clientId: 'x' }, deps)).toEqual({ ok: false, reason: 'unknown' });
    expect(calls).toEqual([]);
  });
});

describe('mark as read from a notification', () => {
  it('chat: api.read(conversationId, seq of the newest message)', async () => {
    const { deps, calls, reports } = setup();
    expect(await runChatAction({ action: 'read', kind: 'chat', threadId: 'conv-1', seq: 42 }, deps)).toEqual({ ok: true });
    expect(calls).toEqual(['read:conv-1|42']);
    expect(reports).toEqual([]); // nothing to show in the notification for a read
  });

  it('channel: api.markChannelRead, and a missing seq means "everything" as the web client does', async () => {
    const { deps, calls } = setup();
    await runChatAction({ action: 'read', kind: 'channel', threadId: 'ch-1', seq: 0 }, deps);
    expect(calls).toEqual([`markChannelRead:ch-1|${Number.MAX_SAFE_INTEGER}`]);
  });
});

describe('classifyFailure', () => {
  it.each([
    [new FakeApiError(401), 'auth'],
    [new FakeApiError(403), 'forbidden'],
    [new FakeApiError(408), 'network'],
    [new FakeApiError(429), 'server'],
    [new FakeApiError(503), 'server'],
    [new FakeApiError(400), 'unknown'],
    [new TypeError('x'), 'network'],
    [new Error('x'), 'unknown'],
    [null, 'unknown'],
  ])('%p -> %s', (e, reason) => {
    expect(classifyFailure(e)).toBe(reason);
  });
});
