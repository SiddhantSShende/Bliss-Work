import { DEFAULT_FEATURES, resolveFeatures } from '@taskboard/app/lib/featureControl/effective';
import { effectiveChatSegment, enabledChatSegments } from '../segments';

const off = (...ids: Array<keyof typeof DEFAULT_FEATURES>) => ({ ...DEFAULT_FEATURES, ...Object.fromEntries(ids.map((i) => [i, false])) }) as typeof DEFAULT_FEATURES;

describe('chat segments', () => {
  it('all three are on by default', () => {
    expect(enabledChatSegments(DEFAULT_FEATURES)).toEqual(['chats', 'channels', 'mail']);
  });
  it('a switched-off module loses its segment', () => {
    expect(enabledChatSegments(off('module.channels'))).toEqual(['chats', 'mail']);
    expect(enabledChatSegments(off('module.chats', 'module.mail'))).toEqual(['channels']);
  });
  it('falls to the first enabled segment when the requested one is off', () => {
    expect(effectiveChatSegment('chats', ['channels', 'mail'])).toBe('channels');
    expect(effectiveChatSegment('mail', ['channels', 'mail'])).toBe('mail');
  });
  it('is null (tab unavailable) when everything is off', () => {
    const f = off('module.chats', 'module.channels', 'module.mail');
    expect(effectiveChatSegment('chats', enabledChatSegments(f))).toBeNull();
  });
  it('honours the catalogue (resolveFeatures with a null config keeps everything on)', () => {
    expect(enabledChatSegments(resolveFeatures(null)).length).toBe(3);
  });
});
