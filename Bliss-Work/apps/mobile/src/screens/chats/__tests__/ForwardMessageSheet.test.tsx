import { act, create, type ReactTestInstance } from 'react-test-renderer';
import type { ChannelDTO, UserDTO } from '@taskboard/shared';
import { ForwardMessageSheet } from '../ForwardMessageSheet';

jest.mock('lucide-react-native', () => new Proxy({}, { get: () => () => null }));
jest.mock('../../../theme/ThemeProvider', () => {
  const colors = require('../../../theme/themes').paletteFor('dominant', 'dark');
  return { useThemeColors: () => colors };
});
jest.mock('../../../components/Modal', () => ({ Modal: ({ visible, children }: { visible: boolean; children: unknown }) => (visible ? <>{children}</> : null) }));

let mockDirectory: any;
let mockChannels: any;
jest.mock('../../../hooks/useDirectory', () => ({ useDirectory: () => mockDirectory }));
jest.mock('../../../hooks/useChannels', () => ({ useChannels: () => mockChannels }));

const user = (n: number, over: Partial<UserDTO> = {}): UserDTO =>
  ({ id: `u${n}`, orgId: 'o', username: `user${n}`, displayName: `Person ${n}`, email: `p${n}@x.io`, roles: ['member'], avatarUrl: null, ...over }) as UserDTO;
const channel = (name: string, over: Partial<ChannelDTO> = {}): ChannelDTO =>
  ({ id: `c-${name}`, name, memberCount: 4, lastMessage: null, lastMessageAt: null, lastMessageSender: '', lastMessageSenderId: '', cleared: false, unread: 0, isLocked: false, iAmMember: true, createdBy: '', myRole: 'member', ...over }) as ChannelDTO;

const ok = <T,>(data: T) => ({ data, isLoading: false, isError: false, refetch: jest.fn() });
const dir = (users: UserDTO[]) => ({ all: users, filtered: users, isLoading: false, isError: false, error: null, refetch: jest.fn(), meId: 'me' });

beforeEach(() => {
  mockDirectory = dir([user(1), user(2, { displayName: 'Priya Kapoor' }), user(3)]);
  mockChannels = ok([channel('random'), channel('design'), channel('ops')]);
});

function render(over: Partial<Parameters<typeof ForwardMessageSheet>[0]> = {}) {
  const onForward = jest.fn(async () => undefined);
  const onClose = jest.fn();
  let r!: ReturnType<typeof create>;
  act(() => {
    r = create(<ForwardMessageSheet visible onClose={onClose} onForward={onForward} {...over} />);
  });
  return { r, onForward, onClose };
}
const text = (r: ReturnType<typeof create>) => r.root.findAll((n) => (n.type as unknown) === 'Text').map((t) => [t.props.children].flat().join(''));
/** React Native wraps Pressable in memo/forwardRef, so one press target appears as several nodes: take the Pressable itself. */
const nameOf = (n: ReactTestInstance): string => {
  const t = n.type as unknown as { displayName?: string; name?: string; type?: { name?: string } } | string;
  return typeof t === 'string' ? t : (t.displayName ?? t.name ?? t.type?.name ?? '');
};
const isPressable = (n: ReactTestInstance) => nameOf(n) === 'Pressable';
const rows = (r: ReturnType<typeof create>): ReactTestInstance[] => r.root.findAll((n) => isPressable(n) && n.props.accessibilityRole === 'checkbox' && /^(Member|Channel) /.test(n.props.accessibilityLabel ?? ''));
const rowLabels = (r: ReturnType<typeof create>) => rows(r).map((n) => n.props.accessibilityLabel);
const press = (n: ReactTestInstance | undefined) => act(() => n!.props.onPress());
const byLabel = (r: ReturnType<typeof create>, label: string) => r.root.findAll((n) => isPressable(n) && n.props.accessibilityLabel === label && typeof n.props.onPress === 'function')[0];
const search = (r: ReturnType<typeof create>, q: string) => act(() => r.root.findAll((n) => typeof n.props.onChangeText === 'function' && n.props.placeholder)[0]!.props.onChangeText(q));
const selectAllRow = (r: ReturnType<typeof create>) => byLabel(r, 'Select all');

describe('ForwardMessageSheet layout', () => {
  it('lists the members first, then the channels below them, under their own headings', () => {
    const { r } = render();
    expect(rowLabels(r)).toEqual([
      'Member Person 1', 'Member Priya Kapoor', 'Member Person 3',
      'Channel design', 'Channel ops', 'Channel random',
    ]);
    const t = text(r).join('|');
    expect(t.indexOf('Members (3)')).toBeGreaterThan(-1);
    expect(t.indexOf('Channels (3)')).toBeGreaterThan(t.indexOf('Members (3)'));
  });

  it('shows what each is: a channel by name and member count, a member by name and role', () => {
    const t = text(render().r).join('|');
    expect(t).toContain('4 members');
    expect(t).toContain('Member');
    expect(t).toContain('Priya Kapoor');
  });

  it('shows nothing selected, and Forward disabled, at first', () => {
    const { r } = render();
    expect(text(r)).toContain('None selected');
    const forward = r.root.findAll((n) => typeof n.props.title === 'string' && /^Forward( to \d+)?$/.test(n.props.title))[0]!;
    expect(forward.props.disabled).toBe(true);
  });
});

describe('selecting', () => {
  it('ticking a member and a channel updates the count; unticking removes it', () => {
    const { r } = render();
    press(rows(r)[1]);
    press(rows(r)[3]);
    expect(text(r)).toContain('2 selected · 1 member, 1 channel');
    expect(rows(r).map((n) => n.props.accessibilityState.checked)).toEqual([false, true, false, true, false, false]);
    press(rows(r)[1]);
    expect(text(r)).toContain('1 selected · 1 channel');
  });
});

describe('Select All', () => {
  it('selects every member AND every channel, then deselects them all', () => {
    const { r } = render();
    press(selectAllRow(r));
    expect(text(r)).toContain('6 selected · 3 members, 3 channels');
    expect(rows(r).every((n) => n.props.accessibilityState.checked)).toBe(true);
    expect(selectAllRow(r)!.props.accessibilityState.checked).toBe(true);

    press(selectAllRow(r));
    expect(text(r)).toContain('None selected');
    expect(rows(r).some((n) => n.props.accessibilityState.checked)).toBe(false);
  });

  it('each section can be selected on its own: only members, or only channels', () => {
    const { r } = render();
    press(byLabel(r, 'Select all members'));
    expect(text(r)).toContain('3 selected · 3 members');
    press(byLabel(r, 'Select all channels'));
    expect(text(r)).toContain('6 selected · 3 members, 3 channels');
    press(byLabel(r, 'Clear all members'));
    expect(text(r)).toContain('3 selected · 3 channels');
  });

  it('with a search active, Select All takes only what the search shows, and says how many', () => {
    const { r } = render();
    search(r, 'des');
    expect(rowLabels(r)).toEqual(['Channel design']);
    expect(text(r).join('|')).toContain('Select all (1 matching)');
    press(selectAllRow(r));
    expect(text(r)).toContain('1 selected · 1 channel');
    search(r, '');
    expect(text(r)).toContain('1 selected · 1 channel'); // still only that one — nothing hidden was claimed
  });
});

describe('search finds members and channels', () => {
  it('one query filters both sections', () => {
    const { r } = render();
    search(r, 'p');
    // "Person 1", "Priya Kapoor", "Person 3" plus no channel contains a p…except "random"? no — only "ops".
    expect(rowLabels(r)).toEqual(['Member Person 1', 'Member Priya Kapoor', 'Member Person 3', 'Channel ops']);
    search(r, 'priya');
    expect(rowLabels(r)).toEqual(['Member Priya Kapoor']);
  });

  it('a mixture picked across different searches stays selected', () => {
    const { r } = render();
    search(r, 'priya');
    press(rows(r)[0]);
    search(r, 'random');
    press(rows(r)[0]);
    search(r, '');
    expect(text(r)).toContain('2 selected · 1 member, 1 channel');
  });

  it('says so when nothing matches', () => {
    const { r } = render();
    search(r, 'zzzz');
    expect(rows(r)).toHaveLength(0);
    expect(text(r).filter((t) => t === 'No matches.')).toHaveLength(2);
  });
});

describe('forwarding', () => {
  const forwardButton = (r: ReturnType<typeof create>) => r.root.findAll((n) => typeof n.props.onPress === 'function' && n.props.loading !== undefined && 'title' in n.props && /^Forward/.test(n.props.title))[0]!;

  it('sends only the selected recipients — members first, then channels — and closes', async () => {
    const { r, onForward, onClose } = render();
    press(rows(r)[2]);
    press(rows(r)[5]);
    press(rows(r)[0]);
    expect(forwardButton(r).props.title).toBe('Forward to 3');
    await act(async () => {
      forwardButton(r).props.onPress();
    });
    expect(onForward).toHaveBeenCalledTimes(1);
    const sent = (onForward.mock.calls[0] as unknown as [{ kind: string; id: string; name: string }[]])[0];
    expect(sent.map((x) => [x.kind, x.id])).toEqual([['user', 'u1'], ['user', 'u3'], ['channel', 'c-random']]);
    expect(onClose).toHaveBeenCalled();
  });

  it('Forward does nothing until someone is selected', async () => {
    const { r, onForward } = render();
    expect(forwardButton(r).props.disabled).toBe(true);
    await act(async () => {
      forwardButton(r).props.onPress();
    });
    expect(onForward).not.toHaveBeenCalled();
  });

  it('a double press forwards once', async () => {
    let release!: () => void;
    const onForward = jest.fn(() => new Promise<void>((res) => (release = res)));
    const { r } = render({ onForward });
    press(rows(r)[0]);
    await act(async () => {
      forwardButton(r).props.onPress();
      forwardButton(r).props.onPress();
    });
    expect(onForward).toHaveBeenCalledTimes(1);
    await act(async () => {
      release();
    });
  });

  it('forwards to Select All\'s full set', async () => {
    const { r, onForward } = render();
    press(selectAllRow(r));
    await act(async () => {
      forwardButton(r).props.onPress();
    });
    expect((onForward.mock.calls[0] as unknown as [unknown[]])[0]).toHaveLength(6);
  });

  it('opens fresh each time: no leftover search or selection', () => {
    const { r } = render();
    press(selectAllRow(r));
    search(r, 'des');
    act(() => r.update(<ForwardMessageSheet visible={false} onClose={jest.fn()} onForward={jest.fn()} />));
    act(() => r.update(<ForwardMessageSheet visible onClose={jest.fn()} onForward={jest.fn()} />));
    expect(text(r)).toContain('None selected');
    expect(rows(r)).toHaveLength(6);
  });
});

describe('loading, empty and error states', () => {
  it('shows a loading state before anything has loaded', () => {
    mockDirectory = { ...dir([]), isLoading: true };
    mockChannels = { data: undefined, isLoading: true, isError: false, refetch: jest.fn() };
    const { r } = render();
    expect(text(r).join('|')).toContain('Loading members and channels');
    expect(rows(r)).toHaveLength(0);
  });

  it('with no channels, still lists the members and says the user is in no channels', () => {
    mockChannels = ok([]);
    const { r } = render();
    expect(rowLabels(r)).toHaveLength(3);
    expect(text(r)).toContain("You aren't in any channels.");
  });

  it('if the channels fail to load the members are still usable, the failure is shown, and Retry works', () => {
    const refetch = jest.fn();
    mockChannels = { data: undefined, isLoading: false, isError: true, refetch };
    const { r } = render();
    expect(rowLabels(r)).toHaveLength(3);
    expect(text(r)).toContain("Couldn't load channels.");
    act(() => r.root.findAll((n) => isPressable(n) && n.props.accessibilityRole === 'button' && typeof n.props.onPress === 'function' && !n.props.accessibilityLabel)[0]!.props.onPress());
    expect(refetch).toHaveBeenCalled();
  });

  it('with no other members, says so', () => {
    mockDirectory = dir([]);
    const { r } = render();
    expect(text(r)).toContain('No other members in this workspace.');
    expect(selectAllRow(r)!.props.accessibilityState.disabled).toBe(false); // channels are still there to select
  });

  it('with nobody at all, Select All is disabled', () => {
    mockDirectory = dir([]);
    mockChannels = ok([]);
    const { r } = render();
    expect(selectAllRow(r)!.props.accessibilityState.disabled).toBe(true);
  });
});
