import { StyleSheet } from 'react-native';
import { act, create, type ReactTestInstance } from 'react-test-renderer';
import type { ChannelDTO, UserDTO } from '@taskboard/shared';
import { FAMILIES, MODES, paletteFor } from '../../../theme/themes';
import { NewTaskForm } from '../NewTaskForm';

// ── what is NOT under test: icons, providers, native pickers, the network layer ──
jest.mock('lucide-react-native', () => new Proxy({}, { get: () => () => null }));
jest.mock('react-native-safe-area-context', () => ({ useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }) }));
jest.mock('@react-navigation/bottom-tabs', () => ({ BottomTabBarHeightContext: require('react').createContext(undefined) }));
jest.mock('../../../components/glass/GlassSurface', () => {
  const { View } = require('react-native');
  return { GlassSurface: ({ children, style }: { children: unknown; style?: unknown }) => <View style={style as never}>{children}</View> };
});
jest.mock('../../../components/meetings/DateTimeRow', () => ({ DateTimeRow: () => null, CalendarSheet: () => null }));
jest.mock('../../../components/meetings/ClockTimePicker', () => ({ ClockTimePicker: () => null }));
jest.mock('../../../components/Modal', () => {
  const { View } = require('react-native');
  return { Modal: ({ visible, children }: { visible: boolean; children: unknown }) => (visible ? <View>{children as never}</View> : null) };
});
jest.mock('../../../components/Avatar', () => ({ Avatar: () => null }));
// The channel picker is its own tested sheet; here only what the form does with its answer.
let mockPickerProps: { onConfirm: (c: ChannelDTO[]) => void; alreadyIds?: readonly string[] } | undefined;
jest.mock('../../../components/meetings/ChannelPickerSheet', () => ({
  ChannelPickerSheet: (p: never) => {
    mockPickerProps = p;
    return null;
  },
}));
jest.mock('../../../hooks/usePresence', () => ({ usePresence: () => new Set<string>() }));

// The theme: replaced per test so every mockPalette can be rendered.
let mockPalette = paletteFor('dominant', 'dark');
jest.mock('../../../theme/ThemeProvider', () => ({ useThemeColors: () => mockPalette, useAppTheme: () => ({ colors: mockPalette }) }));

// The REAL useDirectory / membersFor / matchUser run, over a fake runtime and session.
const uid = (n: number) => `00000000-0000-4000-8000-00000000000${n}`;
const user = (n: number, displayName: string, username: string): UserDTO =>
  ({ id: uid(n), orgId: uid(9), orgName: '', username, displayName, email: `${username}@x.io`, roles: ['member'], plan: 'free', avatarUrl: null, mfaEnrolled: false, orgRequireMfaForAdmins: false, orgMfaGracePeriodEndsAt: null }) as UserDTO;
const mockDirectory = [user(1, 'divya bhambri', 'Divya'), user(2, 'Luv', 'luv.kumar@consultnrn.com'), user(3, 'mayank', 'mayank@consultnrn.com'), user(4, 'Piyush', 'Piyush')];
const ME = uid(3);
const mockChannels = [{ id: uid(7), name: 'general', memberCount: 12 }] as unknown as ChannelDTO[];

jest.mock('@taskboard/app/lib/runtime', () => ({ useRuntime: () => ({ api: {} }) }));
jest.mock('@taskboard/app/store/session', () => ({ useSession: (sel: (s: unknown) => unknown) => sel({ user: { id: '00000000-0000-4000-8000-000000000003', displayName: 'mayank' } }) }));
jest.mock('@tanstack/react-query', () => ({
  useQuery: () => ({ data: mockDirectory, isLoading: false, isError: false, error: null, refetch: jest.fn() }),
  useQueryClient: () => ({}),
}));
jest.mock('../../../hooks/useChannels', () => ({ useChannels: () => ({ data: mockChannels }) }));
const mockMutate = jest.fn();
jest.mock('../../../hooks/useTasks', () => ({ useCreateTask: () => ({ mutate: mockMutate, isPending: false }) }));

const mounted: ReturnType<typeof create>[] = [];
afterEach(() => {
  // The form keeps a clock interval: unmount so nothing ticks after the test.
  for (const r of mounted.splice(0)) act(() => r.unmount());
});
const render = (props: Partial<Parameters<typeof NewTaskForm>[0]> = {}) => {
  const handlers = { onClose: jest.fn(), onCreated: jest.fn() };
  let r!: ReturnType<typeof create>;
  act(() => {
    r = create(<NewTaskForm {...handlers} {...props} />);
  });
  mounted.push(r);
  return { r, ...handlers };
};
type R = ReturnType<typeof create>;
const texts = (r: R) => r.root.findAllByType('Text' as never).map((t) => [t.props.children].flat().join(''));
const has = (r: R, s: string) => texts(r).some((t) => t === s);
const byLabel = (r: R, label: string): ReactTestInstance => {
  const n = r.root.findAll((x) => x.props.accessibilityLabel === label && typeof x.props.onPress === 'function')[0];
  if (!n) throw new Error(`no pressable labelled "${label}"`);
  return n;
};
const press = (r: R, label: string) => act(() => byLabel(r, label).props.onPress());
const pressText = (r: R, text: string) => {
  const t = r.root.findAll((x) => (x.type as unknown) === 'Text' && [x.props.children].flat().join('') === text)[0];
  if (!t) throw new Error(`no text "${text}"`);
  let n: ReactTestInstance | null = t;
  while (n && typeof n.props.onPress !== 'function') n = n.parent;
  if (!n) throw new Error(`"${text}" is not pressable`);
  act(() => n!.props.onPress());
};
const rowFor = (r: R, name: string) => r.root.findAll((n) => n.props.accessibilityRole === 'checkbox' && typeof n.props.onPress === 'function' && n.findAll((c) => [c.props.children].flat().join('') === name).length > 0)[0]!;
const type = (r: R, placeholder: string, value: string) => act(() => r.root.findAll((n) => n.props.placeholder === placeholder && typeof n.props.onChangeText === 'function')[0]!.props.onChangeText(value));

beforeEach(() => {
  mockMutate.mockClear();
  mockPickerProps = undefined;
  mockPalette = paletteFor('dominant', 'dark');
});

describe('New Task form — layout', () => {
  it('has every section from the design, with real defaults', () => {
    const { r } = render();
    for (const s of ['New Task', 'Title', 'Description', 'Assign to', 'People (0)', 'No one assigned yet.', 'Channels (0)', 'No channels added yet.', 'Allocation', 'Now', 'Assign immediately', 'Schedule for later', 'Set date and time', 'Recurring task', 'Repeat automatically', 'Deadline', 'No deadline', 'Cancel', 'Create Task']) {
      expect(has(r, s)).toBe(true);
    }
    expect(texts(r).some((t) => t.startsWith('Every member of the channel receives the task'))).toBe(true);
    // Now is the default allocation.
    expect(r.root.findAll((n) => n.props.accessibilityRole === 'radio' && n.props.accessibilityState?.selected === true && String(n.props.accessibilityLabel).startsWith('Now'))).not.toHaveLength(0);
  });
  it('keeps the Cancel / Create Task footer outside the scrolling form', () => {
    const { r } = render();
    const scroll = r.root.findAllByType('RCTScrollView' as never)[0] ?? r.root.findAll((n) => (n.type as unknown) === 'ScrollView')[0];
    expect(scroll).toBeDefined();
    const inScroll = (label: string) => scroll!.findAll((n) => n.props.accessibilityLabel === label).length > 0;
    expect(inScroll('Cancel')).toBe(false);
    expect(inScroll('Add channels')).toBe(true);
  });
});

describe('New Task form — people', () => {
  it('lists the real members, tags only the signed-in user "(You)" (by id), and shows @username', () => {
    const { r } = render();
    press(r, 'Add people');
    const t = texts(r);
    expect(t).toEqual(expect.arrayContaining(['divya bhambri', 'Luv', 'mayank (You)', 'Piyush']));
    expect(t.filter((x) => x.includes('(You)'))).toEqual(['mayank (You)']);
    expect(t).toEqual(expect.arrayContaining(['@Divya', '@luv.kumar@consultnrn.com', '@mayank@consultnrn.com', '@Piyush']));
    expect(has(r, 'Done')).toBe(true);
  });
  it('counts selections live, drops the empty hint, and deselects on a second tap', () => {
    const { r } = render();
    press(r, 'Add people');
    act(() => rowFor(r, 'Piyush').props.onPress());
    expect(has(r, 'People (1)')).toBe(true);
    expect(has(r, 'No one assigned yet.')).toBe(false);
    act(() => rowFor(r, 'mayank (You)').props.onPress());
    expect(has(r, 'People (2)')).toBe(true);
    act(() => rowFor(r, 'Piyush').props.onPress());
    expect(has(r, 'People (1)')).toBe(true);
    act(() => rowFor(r, 'mayank (You)').props.onPress());
    expect(has(r, 'People (0)')).toBe(true);
    expect(has(r, 'No one assigned yet.')).toBe(true);
  });
  it('shows selected people as chips (yourself as "(You)") that remove on tap', () => {
    const { r } = render();
    press(r, 'Add people');
    act(() => rowFor(r, 'mayank (You)').props.onPress());
    press(r, 'Done choosing people');
    expect(has(r, 'mayank (You)')).toBe(true); // the chip remains once the picker is folded away
    press(r, 'Remove mayank (You)');
    expect(has(r, 'People (0)')).toBe(true);
  });
  it('searches by name or email, shows "No matches", and finds yourself by typing "you"', () => {
    const { r } = render();
    press(r, 'Add people');
    type(r, 'Search your organisation...', 'luv');
    expect(texts(r)).toContain('Luv');
    expect(texts(r)).not.toContain('Piyush');
    type(r, 'Search your organisation...', 'consultnrn');
    expect(texts(r)).toEqual(expect.arrayContaining(['Luv', 'mayank (You)']));
    type(r, 'Search your organisation...', 'you');
    expect(texts(r)).toContain('mayank (You)');
    type(r, 'Search your organisation...', 'zzzz');
    expect(has(r, 'No matches.')).toBe(true);
  });
});

describe('New Task form — channels', () => {
  it('adds channels from the real channel picker, shows the count and removes them', () => {
    const { r } = render();
    expect(mockPickerProps).toBeDefined();
    act(() => mockPickerProps!.onConfirm(mockChannels));
    expect(has(r, 'Channels (1)')).toBe(true);
    expect(has(r, 'No channels added yet.')).toBe(false);
    expect(has(r, 'general')).toBe(true);
    expect(mockPickerProps!.alreadyIds).toEqual([uid(7)]); // never offered twice
    press(r, 'Remove general');
    expect(has(r, 'Channels (0)')).toBe(true);
  });
});

describe('New Task form — submitting', () => {
  it('rejects an empty title and an empty audience without calling the API', () => {
    const { r } = render();
    pressText(r, 'Create Task');
    expect(mockMutate).not.toHaveBeenCalled();
    expect(has(r, 'Give the task a title.')).toBe(true);
    type(r, 'What needs doing?', 'Ship it');
    pressText(r, 'Create Task');
    expect(mockMutate).not.toHaveBeenCalled();
    expect(has(r, 'Pick at least one person or channel.')).toBe(true);
  });
  it('self-assignment sends the REAL current user id — never the "(You)" label', () => {
    const { r } = render();
    type(r, 'What needs doing?', 'Ship it');
    press(r, 'Add people');
    act(() => rowFor(r, 'mayank (You)').props.onPress());
    pressText(r, 'Create Task');
    expect(mockMutate).toHaveBeenCalledTimes(1);
    const body = mockMutate.mock.calls[0]![0];
    expect(body).toMatchObject({ title: 'Ship it', allocation: 'NOW', assigneeIds: [ME] });
    expect(JSON.stringify(body)).not.toContain('You');
    expect(JSON.stringify(body)).not.toContain('mayank');
  });
  it('sends several people plus a channel as one task', () => {
    const { r } = render();
    type(r, 'What needs doing?', 'Plan');
    press(r, 'Add people');
    act(() => rowFor(r, 'Piyush').props.onPress());
    act(() => rowFor(r, 'Luv').props.onPress());
    act(() => mockPickerProps!.onConfirm(mockChannels));
    pressText(r, 'Create Task');
    expect(mockMutate.mock.calls[0]![0]).toMatchObject({ assigneeIds: [uid(4), uid(2)], channelIds: [uid(7)] });
  });
  it('Schedule for later sends allocation SCHEDULED with a start moment', () => {
    const { r } = render();
    type(r, 'What needs doing?', 'Later');
    press(r, 'Add people');
    act(() => rowFor(r, 'Piyush').props.onPress());
    press(r, 'Schedule for later, Set date and time');
    pressText(r, 'Create Task');
    const body = mockMutate.mock.calls[0]![0];
    expect(body.allocation).toBe('SCHEDULED');
    expect(body.scheduledFor).toMatch(/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:00[+-]\d{2}:\d{2}$/);
  });
  it('Recurring sends a recurrence; Weekly with no weekday left is rejected', () => {
    const { r } = render();
    type(r, 'What needs doing?', 'Repeat');
    press(r, 'Add people');
    act(() => rowFor(r, 'Piyush').props.onPress());
    press(r, 'Recurring task, Repeat automatically');
    pressText(r, 'Weekly');
    // the default weekday (the start's) is selected; unselect it
    const selectedDay = r.root.findAll((n) => n.props.accessibilityState?.selected === true && typeof n.props.onPress === 'function' && ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'].includes(n.findAllByType('Text' as never)[0]?.props.children))[0]!;
    act(() => selectedDay.props.onPress());
    pressText(r, 'Create Task');
    expect(mockMutate).not.toHaveBeenCalled();
    expect(has(r, 'Pick at least one weekday.')).toBe(true);
    act(() => selectedDay.props.onPress());
    pressText(r, 'Create Task');
    expect(mockMutate.mock.calls[0]![0]).toMatchObject({ allocation: 'RECURRING', recurrence: { frequency: 'WEEKLY', interval: 1, endCondition: 'NO_END' } });
  });
  it('a relative deadline on a recurring task goes inside the recurrence; a bad amount is rejected', () => {
    const { r } = render();
    type(r, 'What needs doing?', 'Deadline');
    press(r, 'Add people');
    act(() => rowFor(r, 'Piyush').props.onPress());
    // Now / Schedule offer only "No deadline" and "Date & time"; Recurring adds the two rules.
    press(r, 'Deadline, No deadline');
    expect(texts(r)).toEqual(expect.arrayContaining(['No deadline', 'Date & time']));
    expect(texts(r)).not.toContain('After each occurrence');
    pressText(r, 'No deadline'); // close the menu again
    press(r, 'Recurring task, Repeat automatically');
    press(r, 'Deadline, No deadline');
    expect(texts(r)).toEqual(expect.arrayContaining(['After each occurrence', 'Fixed time each occurrence']));
    pressText(r, 'After each occurrence');
    expect(byLabel(r, 'Deadline, After each occurrence')).toBeDefined();
    const amount = r.root.findAll((n) => n.props.accessibilityLabel === 'Deadline amount' && typeof n.props.onChangeText === 'function')[0]!;
    act(() => amount.props.onChangeText(''));
    pressText(r, 'Create Task');
    expect(mockMutate).not.toHaveBeenCalled();
    expect(texts(r).some((t) => t.startsWith('Deadline: enter a whole number'))).toBe(true);
    act(() => amount.props.onChangeText('6'));
    pressText(r, 'Create Task');
    expect(mockMutate.mock.calls[0]![0].recurrence.deadline).toMatchObject({ kind: 'RELATIVE', amount: 6, unit: 'HOURS' });
    expect(mockMutate.mock.calls[0]![0]).not.toHaveProperty('deadlineAt');
  });
  it('reports a server failure in the footer and keeps the form', () => {
    const { r } = render();
    type(r, 'What needs doing?', 'Ship it');
    press(r, 'Add people');
    act(() => rowFor(r, 'Piyush').props.onPress());
    pressText(r, 'Create Task');
    act(() => mockMutate.mock.calls[0]![1].onError(new Error('boom')));
    expect(texts(r).some((t) => t.includes('boom'))).toBe(true);
    expect(has(r, 'People (1)')).toBe(true);
  });
  it('tells the caller once the API has answered', () => {
    const { r, onCreated } = render();
    type(r, 'What needs doing?', 'Ship it');
    press(r, 'Add people');
    act(() => rowFor(r, 'Piyush').props.onPress());
    pressText(r, 'Create Task');
    expect(onCreated).not.toHaveBeenCalled();
    act(() => mockMutate.mock.calls[0]![1].onSuccess());
    expect(onCreated).toHaveBeenCalledWith({ allocation: 'NOW', people: 1, channels: 0 });
  });
  it('Cancel and Back leave without creating anything', () => {
    const { r, onClose } = render();
    type(r, 'What needs doing?', 'Ship it');
    press(r, 'Cancel');
    press(r, 'Back');
    expect(onClose).toHaveBeenCalledTimes(2);
    expect(mockMutate).not.toHaveBeenCalled();
  });
});

describe('New Task form — themes', () => {
  it('renders under all six theme families in light and dark, with the selected allocation drawn in that theme\'s accent', () => {
    for (const { id: family } of FAMILIES) {
      for (const { id: mode } of MODES) {
        mockPalette = paletteFor(family, mode);
        const { r } = render();
        const selected = r.root.findAll((n) => n.props.accessibilityRole === 'radio' && n.props.accessibilityState?.selected === true)[0]!;
        // Pressable's style is a function of `pressed`; resolve it the way React Native does.
        const style = StyleSheet.flatten(typeof selected.props.style === 'function' ? selected.props.style({ pressed: false }) : selected.props.style);
        expect(style.borderColor).toBe(mockPalette.accent);
      }
    }
    expect(FAMILIES).toHaveLength(6);
    expect(MODES).toHaveLength(2);
  });
});
