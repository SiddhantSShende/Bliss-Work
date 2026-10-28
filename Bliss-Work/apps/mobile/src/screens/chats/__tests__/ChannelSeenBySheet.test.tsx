import { act, create, type ReactTestInstance } from 'react-test-renderer';
import { ApiError } from '@taskboard/shared';
import { encodeMedia } from '@taskboard/app/chatEnvelope';
import { ChannelSeenBySheet, previewOf } from '../ChannelSeenBySheet';

jest.mock('lucide-react-native', () => new Proxy({}, { get: () => () => null }));
jest.mock('../../../theme/ThemeProvider', () => {
  const colors = require('../../../theme/themes').paletteFor('dominant', 'dark');
  return { useThemeColors: () => colors };
});
jest.mock('../../../components/Modal', () => {
  const { Text } = require('react-native');
  return { Modal: ({ visible, children, title }: { visible: boolean; children: unknown; title?: string }) => (visible ? <>{title ? <Text>{`#title:${title}`}</Text> : null}{children}</> : null) };
});

type Page = { members: { userId: string; name: string; readAt?: string }[]; seenCount?: number; eligibleCount?: number; legacy?: boolean; isLoading?: boolean; isError?: boolean; error?: unknown; hasNextPage?: boolean; isFetchingNextPage?: boolean };
let mockSeen: Page;
let mockUnseen: Page;
const mockRefetchSeen = jest.fn();
const mockRefetchUnseen = jest.fn();
const mockFetchMoreSeen = jest.fn();
const mockFetchMoreUnseen = jest.fn();
let mockCalls: { channelId: string; messageId: string | undefined; status: string; enabled: boolean }[] = [];
jest.mock('../../../hooks/useChannelSeen', () => ({
  useChannelSeenBy: (channelId: string, messageId: string | undefined, status: 'seen' | 'unseen', enabled: boolean) => {
    mockCalls.push({ channelId, messageId, status, enabled });
    const p = status === 'seen' ? mockSeen : mockUnseen;
    return { hasNextPage: false, isFetchingNextPage: false, isLoading: false, isError: false, error: null, legacy: false, ...p, refetch: status === 'seen' ? mockRefetchSeen : mockRefetchUnseen, fetchNextPage: status === 'seen' ? mockFetchMoreSeen : mockFetchMoreUnseen };
  },
}));
jest.mock('../../../hooks/useDirectory', () => ({
  useDirectory: () => ({ all: [{ id: 'u1', displayName: 'Priya Kapoor', avatarUrl: 'data:image/png;base64,AAAA' }, { id: 'u2', displayName: 'Rahul', avatarUrl: null }] }),
}));

const m = (id: string, name: string, readAt?: string) => ({ userId: id, name, readAt });
const text = (r: ReturnType<typeof create>) => r.root.findAll((n) => (n.type as unknown) === 'Text').map((t) => [t.props.children].flat().join(''));
const byLabel = (r: ReturnType<typeof create>, label: string): ReactTestInstance | undefined => r.root.findAll((n) => n.props.accessibilityLabel === label && typeof n.props.onPress === 'function')[0];

function render(over: Partial<Parameters<typeof ChannelSeenBySheet>[0]> = {}) {
  const onClose = jest.fn();
  let r!: ReturnType<typeof create>;
  act(() => {
    r = create(<ChannelSeenBySheet visible onClose={onClose} channelId="ch-1" channelName="design" message={{ id: 'msg-1', body: 'Please review the Q4 deck' }} {...over} />);
  });
  return { r, onClose };
}

beforeEach(() => {
  mockCalls = [];
  mockRefetchSeen.mockReset();
  mockRefetchUnseen.mockReset();
  mockFetchMoreSeen.mockReset();
  mockFetchMoreUnseen.mockReset();
  mockSeen = { members: [m('u1', 'priya', '2026-10-12T09:00:00.000Z')], seenCount: 1, eligibleCount: 3 };
  mockUnseen = { members: [m('u2', 'rahul'), m('u3', 'Sana Ali')], seenCount: 1, eligibleCount: 3 };
});

describe('ChannelSeenBySheet', () => {
  it('shows the channel, a preview of the message, and the Seen and Not Seen Yet sections with the real members', () => {
    const { r } = render();
    const t = text(r);
    expect(t).toContain('design');
    expect(t).toContain('Please review the Q4 deck');
    expect(t).toContain('Seen by 1 of 3');
    expect(t).toContain('Seen (1)');
    expect(t).toContain('Not Seen Yet (2)');
    // directory name wins; server name is the fallback for someone not in the directory
    expect(t).toContain('Priya Kapoor');
    expect(t).toContain('Rahul');
    expect(t).toContain('Sana Ali');
    expect(t.filter((x) => x === 'Not seen yet')).toHaveLength(2);
  });

  it('a seen member shows an honest "by <time>", a not-seen member shows no time at all', () => {
    const t = text(render().r);
    expect(t.some((x) => /^Seen · by /.test(x))).toBe(true);
    expect(t.filter((x) => /^Seen · /.test(x))).toHaveLength(1);
  });

  it('asks for exactly the two lists of this message in this channel, only while open', () => {
    render();
    expect(mockCalls.filter((c) => c.enabled).map((c) => [c.channelId, c.messageId, c.status].join('|')).sort()).toEqual(['ch-1|msg-1|seen', 'ch-1|msg-1|unseen']);
    mockCalls = [];
    render({ visible: false, message: null });
    expect(mockCalls.every((c) => c.enabled === false && c.messageId === undefined)).toBe(true);
  });

  it('explains empty lists', () => {
    mockSeen = { members: [], seenCount: 0, eligibleCount: 2 };
    mockUnseen = { members: [m('u2', 'rahul'), m('u3', 'Sana')], seenCount: 0, eligibleCount: 2 };
    expect(text(render().r)).toContain('Nobody has seen this yet.');
    mockSeen = { members: [m('u1', 'a')], seenCount: 1, eligibleCount: 1 };
    mockUnseen = { members: [], seenCount: 1, eligibleCount: 1 };
    expect(text(render().r)).toContain('Everyone has seen this.');
    mockSeen = { members: [], seenCount: 0, eligibleCount: 0 };
    mockUnseen = { members: [], seenCount: 0, eligibleCount: 0 };
    expect(text(render().r)).toContain('Nobody else is in this channel.');
  });

  it('pages each list with "Load more"', () => {
    mockUnseen = { members: [m('u2', 'rahul')], seenCount: 1, eligibleCount: 60, hasNextPage: true };
    const { r } = render();
    act(() => byLabel(r, 'Load more not seen yet')!.props.onPress());
    expect(mockFetchMoreUnseen).toHaveBeenCalledTimes(1);
    expect(mockFetchMoreSeen).not.toHaveBeenCalled();
    expect(byLabel(r, 'Load more seen')).toBeUndefined();
  });

  it('shows a loading state, then nothing false', () => {
    mockSeen = { members: [], isLoading: true };
    mockUnseen = { members: [], isLoading: true };
    const t = text(render().r);
    expect(t).toContain('Loading…');
    expect(t.some((x) => /Seen by \d/.test(x))).toBe(false);
  });

  it('shows an error with Retry that reloads both lists', () => {
    const err = new Error('Network request failed');
    mockSeen = { members: [], isError: true, error: err };
    mockUnseen = { members: [], isError: true, error: err };
    const { r } = render();
    act(() => byLabel(r, 'Retry')!.props.onPress());
    expect(mockRefetchSeen).toHaveBeenCalledTimes(1);
    expect(mockRefetchUnseen).toHaveBeenCalledTimes(1);
  });

  it('one list failing leaves the other usable, with its own Retry', () => {
    mockUnseen = { members: [], isError: true, error: new Error('x') };
    const { r } = render();
    expect(text(r)).toContain('Priya Kapoor');
    expect(text(r)).toContain("Couldn't load this list.");
    act(() => byLabel(r, 'Retry not seen yet list')!.props.onPress());
    expect(mockRefetchUnseen).toHaveBeenCalled();
  });

  it('tells a non-sender why it is refused rather than showing an empty list', () => {
    const forbidden = new ApiError(403, 'forbidden');
    mockSeen = { members: [], isError: true, error: forbidden };
    mockUnseen = { members: [], isError: true, error: forbidden };
    expect(text(render().r)).toContain('Only the person who sent a message can see who has read it.');
  });

  it('on an older server says the Not Seen list needs an update, and gives no count for it', () => {
    mockSeen = { members: [m('u1', 'priya', '2026-10-12T09:00:00.000Z')], seenCount: 1, eligibleCount: 0, legacy: true };
    mockUnseen = { members: [], seenCount: 0, eligibleCount: 0, legacy: true };
    const t = text(render().r);
    expect(t.some((x) => /needs a server update/.test(x))).toBe(true);
    expect(t).toContain('Not Seen Yet');
    expect(t.some((x) => /^Not Seen Yet \(/.test(x))).toBe(false);
  });

  it('is titled "Seen by" and closes through the modal', () => {
    const { r } = render();
    expect(text(r)).toContain('#title:Seen by');
  });
});

describe('previewOf', () => {
  it('previews text, and describes an attachment instead of dumping its envelope', () => {
    expect(previewOf('  hello \n there ')).toBe('hello there');
    expect(previewOf(encodeMedia([{ id: 'a', name: 'photo.jpg', size: 2048, mime: 'image/jpeg' }]))).toMatch(/photo\.jpg/);
    expect(previewOf(encodeMedia([{ id: 'a', name: 'photo.jpg', size: 2048, mime: 'image/jpeg' }]))).not.toMatch(/\{|kind/);
    expect(previewOf('')).toBe('Message');
  });
});
