import { act, create, type ReactTestInstance } from 'react-test-renderer';
import { Text } from 'react-native';
import { QuickChannelScreen } from '../QuickChannelScreen';
import { QuickChatScreen } from '../QuickChatScreen';
import { QuickTaskScreen } from '../QuickTaskScreen';
import { QuickPresentation } from '../QuickShell';

jest.mock('lucide-react-native', () => new Proxy({}, { get: () => () => null }));
jest.mock('react-native-safe-area-context', () => ({ useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }) }));
jest.mock('../../theme/ThemeProvider', () => ({
  useAppTheme: () => ({ isDark: true }),
  useThemeColors: () => require('../../theme/themes').paletteFor('mossVelvet', 'dark'),
}));
jest.mock('../../components/Avatar', () => ({ Avatar: () => null }));
jest.mock('../../components/EmptyState', () => ({ EmptyState: () => null }));
jest.mock('../../components/Modal', () => ({ Modal: () => null }));
jest.mock('../../components/QueryState', () => ({ ListEmpty: () => null, friendlyError: (e: unknown) => (e instanceof Error ? e.message : String(e)) }));
jest.mock('@taskboard/app/lib/errorText', () => ({ errorText: (e: unknown) => (e instanceof Error ? e.message : String(e)) }));

const mockApi = { openConversation: jest.fn(), reply: jest.fn(), sendChannelMessage: jest.fn() };
jest.mock('@taskboard/app/lib/runtime', () => ({ useRuntime: () => ({ api: mockApi }) }));
jest.mock('@tanstack/react-query', () => ({ useQueryClient: () => ({ invalidateQueries: jest.fn() }) }));

const mockAsha = { id: 'u-asha', displayName: 'Asha Rao', avatarUrl: undefined };
const mockBob = { id: 'u-bob', displayName: 'Bob Iyer', avatarUrl: undefined };
jest.mock('../../hooks/useDirectory', () => ({
  useDirectory: () => ({ all: [mockAsha, mockBob], filtered: [mockAsha, mockBob], isLoading: false, isError: false, error: null, refetch: jest.fn() }),
}));
jest.mock('../../hooks/usePresence', () => ({ usePresence: () => new Set<string>() }));
const mockOps = { id: 'c-ops', name: 'ops', memberCount: 4, isLocked: false };
jest.mock('../../hooks/useChannels', () => ({ useChannels: () => ({ data: [mockOps], isLoading: false, isError: false, error: null, refetch: jest.fn() }) }));
const mockCreate = jest.fn();
let mockPending = false;
jest.mock('../../hooks/useTasks', () => ({ useCreateTask: () => ({ mutate: mockCreate, isPending: mockPending }) }));
jest.mock('../../lib/taskCompose', () => ({
  emptyDraft: () => ({ title: '', description: '', peopleIds: [] }),
  buildTaskRequest: (d: { title: string; description: string; peopleIds: string[] }) => ({ title: d.title.trim(), description: d.description.trim(), assigneeIds: d.peopleIds }),
}));
jest.mock('../../lib/quickRows', () => ({ channelResultSubtitle: () => 'Channel' }));

let r!: ReturnType<typeof create>;
const onDone = jest.fn();
const settle = () => act(async () => { for (let i = 0; i < 6; i++) await Promise.resolve(); });
const show = (el: React.ReactElement) => act(() => void (r = create(<QuickPresentation.Provider value="sheet">{el}</QuickPresentation.Provider>)));
const texts = () => r.root.findAllByType(Text).map((t) => [t.props.children].flat(5).join(''));
const input = (label: string): ReactTestInstance => r.root.findAll((n) => n.props.accessibilityLabel === label && typeof n.props.onChangeText === 'function')[0]!;
const type = (label: string, text: string) => act(() => input(label).props.onChangeText(text));
const rowOf = (title: string): ReactTestInstance => r.root.findAll((n) => typeof n.props.onPress === 'function' && String(n.props.accessibilityLabel ?? '').startsWith(title))[0]!;
const tap = (title: string) => act(() => rowOf(title).props.onPress());

beforeEach(() => {
  jest.clearAllMocks();
  mockPending = false;
  mockApi.openConversation.mockResolvedValue({ conversationId: 'conv-1' });
  mockApi.reply.mockResolvedValue(undefined);
  mockApi.sendChannelMessage.mockResolvedValue(undefined);
});
afterEach(() => act(() => r?.unmount()));

describe('Chats: the member list is already there; tapping a member sends', () => {
  it('shows the message box and the real member list at once, with no Send button and no heading', () => {
    show(<QuickChatScreen onDone={onDone} />);
    expect(input('Message').props.placeholder).toBe('Write a message...');
    expect(rowOf('Asha Rao')).toBeDefined();
    expect(rowOf('Bob Iyer')).toBeDefined();
    expect(r.root.findAll((n) => n.props.accessibilityLabel === 'Send')).toHaveLength(0);
    expect(texts().join('|')).not.toContain('Quick Access');
  });

  it('typing sends nothing', () => {
    show(<QuickChatScreen onDone={onDone} />);
    type('Message', 'hello there');
    expect(mockApi.openConversation).not.toHaveBeenCalled();
    expect(mockApi.reply).not.toHaveBeenCalled();
  });

  it('tapping a member with nothing written sends nothing and says what is missing', () => {
    show(<QuickChatScreen onDone={onDone} />);
    tap('Asha Rao');
    expect(mockApi.openConversation).not.toHaveBeenCalled();
    expect(texts()).toContain('Write a message first.');
    type('Message', '   '); // whitespace is still empty
    tap('Asha Rao');
    expect(mockApi.reply).not.toHaveBeenCalled();
  });

  it('tapping a member sends the typed text to THAT member, once, and success shows only after the backend answers', async () => {
    show(<QuickChatScreen onDone={onDone} />);
    type('Message', '  hello there ');
    let release!: () => void;
    mockApi.reply.mockReturnValue(new Promise<void>((res) => (release = res)));
    act(() => {
      rowOf('Bob Iyer').props.onPress();
      rowOf('Bob Iyer').props.onPress(); // a double tap
      rowOf('Asha Rao').props.onPress(); // and another row while it is out
    });
    await settle();
    expect(mockApi.openConversation).toHaveBeenCalledTimes(1);
    expect(mockApi.openConversation).toHaveBeenCalledWith('u-bob');
    expect(mockApi.reply).toHaveBeenCalledTimes(1);
    expect(mockApi.reply).toHaveBeenCalledWith('conv-1', 'hello there');
    expect(texts()).not.toContain('Message sent to Bob Iyer'); // the backend has not answered yet
    expect(input('Message').props.value).toBe('  hello there '); // not cleared before it is confirmed
    await act(async () => release());
    await settle();
    expect(texts()).toContain('Message sent to Bob Iyer');
    expect(input('Message').props.value).toBe(''); // cleared once confirmed
  });

  it('a refusal shows the reason, is never reported as sent, and keeps the text', async () => {
    mockApi.reply.mockRejectedValue(new Error('Request failed'));
    show(<QuickChatScreen onDone={onDone} />);
    type('Message', 'hello');
    tap('Asha Rao');
    await settle();
    expect(texts().join('|')).toContain('Request failed');
    expect(texts()).not.toContain('Message sent to Asha Rao');
    expect(input('Message').props.value).toBe('hello');
    tap('Asha Rao'); // retry works
    await settle();
    expect(mockApi.reply).toHaveBeenCalledTimes(2);
  });

  it('no internet reads as no internet', async () => {
    mockApi.openConversation.mockRejectedValue(new Error('Network request failed'));
    show(<QuickChatScreen onDone={onDone} />);
    type('Message', 'hello');
    tap('Asha Rao');
    await settle();
    expect(texts().join('|')).toContain('No internet connection');
  });
});

describe('Channel: tapping a channel sends', () => {
  it('shows the channel list at once with the channel placeholder, and sends the text to the tapped channel', async () => {
    show(<QuickChannelScreen onDone={onDone} />);
    expect(input('Channel message').props.placeholder).toBe('Write a channel message...');
    expect(rowOf('ops')).toBeDefined();
    type('Channel message', 'standup in 5');
    expect(mockApi.sendChannelMessage).not.toHaveBeenCalled();
    tap('ops');
    await settle();
    expect(mockApi.sendChannelMessage).toHaveBeenCalledTimes(1);
    expect(mockApi.sendChannelMessage).toHaveBeenCalledWith('c-ops', 'standup in 5');
    expect(texts()).toContain('Message sent to #ops');
    expect(input('Channel message').props.value).toBe('');
  });

  it('an empty box sends nothing', () => {
    show(<QuickChannelScreen onDone={onDone} />);
    tap('ops');
    expect(mockApi.sendChannelMessage).not.toHaveBeenCalled();
    expect(texts()).toContain('Write a message first.');
  });

  it('a failure is shown, is not reported as sent, and keeps the text', async () => {
    mockApi.sendChannelMessage.mockRejectedValue(new Error('Forbidden'));
    show(<QuickChannelScreen onDone={onDone} />);
    type('Channel message', 'hi');
    tap('ops');
    await settle();
    expect(texts().join('|')).toContain('Forbidden');
    expect(texts()).not.toContain('Message sent to #ops');
    expect(input('Channel message').props.value).toBe('hi');
  });
});

describe('Task: tapping an assignee creates the task', () => {
  it('shows the member list at once with the task placeholder; an empty title creates nothing', () => {
    show(<QuickTaskScreen onDone={onDone} />);
    expect(input('Task title and description').props.placeholder).toBe('Enter task title...');
    tap('Asha Rao');
    expect(mockCreate).not.toHaveBeenCalled();
    expect(texts()).toContain('Enter a task title first.');
  });

  it('a title over the limit is refused with the reason, and the text is kept', () => {
    show(<QuickTaskScreen onDone={onDone} />);
    type('Task title and description', 'x'.repeat(201));
    tap('Asha Rao');
    expect(mockCreate).not.toHaveBeenCalled();
    expect(texts().join('|')).toContain('The first line is the title');
    expect(input('Task title and description').props.value).toHaveLength(201);
  });

  it('creates the task for the tapped member (first line = title, rest = description), and reports it only after success', () => {
    mockCreate.mockImplementation((_body: unknown, opts: { onSuccess?: () => void; onSettled?: () => void }) => {
      opts.onSuccess?.();
      opts.onSettled?.();
    });
    show(<QuickTaskScreen onDone={onDone} />);
    type('Task title and description', 'Ship the release\nTag v1 and tell QA');
    expect(mockCreate).not.toHaveBeenCalled(); // typing creates nothing
    tap('Asha Rao');
    expect(mockCreate).toHaveBeenCalledTimes(1);
    expect(mockCreate.mock.calls[0]![0]).toEqual({ title: 'Ship the release', description: 'Tag v1 and tell QA', assigneeIds: ['u-asha'] });
    expect(texts()).toContain('Task sent to Asha Rao');
    expect(input('Task title and description').props.value).toBe('');
  });

  it('nothing is reported or cleared while the request is out, and a second tap is ignored', () => {
    mockCreate.mockImplementation(() => undefined); // never answers
    show(<QuickTaskScreen onDone={onDone} />);
    type('Task title and description', 'Ship it');
    act(() => {
      rowOf('Bob Iyer').props.onPress();
      rowOf('Bob Iyer').props.onPress();
    });
    expect(mockCreate).toHaveBeenCalledTimes(1);
    expect(texts().join('|')).not.toContain('Task sent to');
    expect(input('Task title and description').props.value).toBe('Ship it');
  });

  it('a failed creation is shown, not reported as sent, and the text is kept', () => {
    mockCreate.mockImplementation((_body: unknown, opts: { onError?: (e: unknown) => void; onSettled?: () => void }) => {
      opts.onError?.(new Error('Server said no'));
      opts.onSettled?.();
    });
    show(<QuickTaskScreen onDone={onDone} />);
    type('Task title and description', 'Ship it');
    tap('Bob Iyer');
    expect(texts().join('|')).toContain('Server said no');
    expect(texts().join('|')).not.toContain('Task sent to');
    expect(input('Task title and description').props.value).toBe('Ship it');
  });
});
