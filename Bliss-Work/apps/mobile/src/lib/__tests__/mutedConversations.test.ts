export {}; // a module, so its top-level names do not collide with other test files
const mockDisk: Record<string, string> = {};
jest.mock('@react-native-async-storage/async-storage', () => ({
  __esModule: true,
  default: {
    getItem: async (k: string) => mockDisk[k] ?? null,
    setItem: async (k: string, v: string) => {
      mockDisk[k] = v;
    },
  },
}));

const flush = () => new Promise((r) => setTimeout(r, 0));

describe('mutedConversations (the one store behind every "Mute notifications" switch)', () => {
  beforeEach(() => {
    jest.resetModules();
    for (const k of Object.keys(mockDisk)) delete mockDisk[k];
  });

  it('toggles, reports the new state, and notifies subscribers', () => {
    const m = require('../mutedConversations') as typeof import('../mutedConversations');
    const seen: number[] = [];
    const off = m.subscribeMuted(() => seen.push(m.mutedSnapshot().length));
    expect(m.isConversationMuted('ch1')).toBe(false);
    expect(m.toggleConversationMuted('ch1')).toBe(true);
    expect(m.isConversationMuted('ch1')).toBe(true);
    expect(m.toggleConversationMuted('ch1')).toBe(false);
    expect(seen).toEqual([1, 0]);
    off();
  });

  it('persists, so the saved state is what a restarted app shows', async () => {
    const first = require('../mutedConversations') as typeof import('../mutedConversations');
    first.toggleConversationMuted('ch1');
    first.toggleConversationMuted('ch2');
    await flush();
    jest.resetModules(); // a fresh process
    const restarted = require('../mutedConversations') as typeof import('../mutedConversations');
    await restarted.whenMutedReady();
    expect(restarted.isConversationMuted('ch1')).toBe(true);
    expect(restarted.isConversationMuted('ch2')).toBe(true);
    expect(restarted.isConversationMuted('ch3')).toBe(false);
  });

  it('keeps an unmute that happens before the stored list has loaded', async () => {
    mockDisk['muted_conversations_v1'] = JSON.stringify(['ch1']);
    const m = require('../mutedConversations') as typeof import('../mutedConversations');
    m.toggleConversationMuted('ch1'); // muted -> but storage not read yet: first toggle MUTES
    m.toggleConversationMuted('ch1'); // and this UNMUTES
    await m.whenMutedReady();
    expect(m.isConversationMuted('ch1')).toBe(false);
  });

  it('tolerates a corrupt stored value', async () => {
    mockDisk['muted_conversations_v1'] = '{not json';
    const m = require('../mutedConversations') as typeof import('../mutedConversations');
    await m.whenMutedReady();
    expect(m.isConversationMuted('x')).toBe(false);
  });
});
