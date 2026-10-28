import { QUICK_REACTIONS, buildMessageActions } from '../MessageActionSheet';

jest.mock('lucide-react-native', () => new Proxy({}, { get: () => () => null }));

const noop = () => undefined;
const base = { onReply: noop, onForward: noop, onCopy: noop, onDelete: noop };
const keys = (a: { key: string }[]) => a.map((x) => x.key);

describe('the reaction bar', () => {
  it('offers exactly 👍 ❤️ 😂 😮 😢 🙏 (then + for the full picker)', () => {
    expect(QUICK_REACTIONS).toEqual(['👍', '❤️', '😂', '😮', '😢', '🙏']);
  });
});

describe('long-press action order', () => {
  it('Reply, Forward, Star, Copy, Delete — in that order', () => {
    const actions = buildMessageActions({ ...base, onToggleStar: noop });
    expect(keys(actions)).toEqual(['reply', 'forward', 'star', 'copy', 'delete']);
    expect(actions.map((a) => a.label)).toEqual(['Reply', 'Forward', 'Star', 'Copy', 'Delete']);
  });

  it('flips to Unstar once starred', () => {
    expect(buildMessageActions({ ...base, onToggleStar: noop, starred: true }).find((a) => a.key === 'star')!.label).toBe('Unstar');
  });

  it('omits Star only when the message cannot be starred', () => {
    expect(keys(buildMessageActions({ ...base }))).not.toContain('star');
  });

  it('Delete is the dangerous action', () => {
    expect(buildMessageActions({ ...base }).find((a) => a.key === 'delete')!.danger).toBe(true);
  });

  it('situational extras keep their place between Copy and Delete: Download, Seen by, Pin', () => {
    const all = buildMessageActions({ ...base, onToggleStar: noop, onDownload: noop, onSeenBy: noop, canPin: true, onTogglePin: noop, isPinned: true });
    expect(keys(all)).toEqual(['reply', 'forward', 'star', 'copy', 'download', 'seenBy', 'pin', 'delete']);
    expect(all.find((a) => a.key === 'pin')!.label).toBe('Unpin');
  });

  it('Pin is offered only to someone who can pin (channel moderators)', () => {
    expect(keys(buildMessageActions({ ...base, canPin: false, onTogglePin: noop }))).not.toContain('pin');
  });

  it('Download is absent for a message with no images or files', () => {
    expect(keys(buildMessageActions({ ...base }))).not.toContain('download');
  });

  it('Seen by is absent unless it is my own channel message', () => {
    expect(keys(buildMessageActions({ ...base }))).not.toContain('seenBy');
  });
});
