import { act, create, type ReactTestInstance } from 'react-test-renderer';
import { useEffect } from 'react';
import { BackHandler } from 'react-native';
import { CARD_MAX_HEIGHT, CARD_MAX_WIDTH, CARD_SIDE, QuickRoot } from '../QuickRoot';

// Count mounts per flow: a flow that is remounted loses what was typed in it.
const mockMounts: Record<string, number> = { chat: 0, channel: 0, task: 0 };
const mockUnmounts: Record<string, number> = { chat: 0, channel: 0, task: 0 };
jest.mock('../QuickChatScreen', () => ({ QuickChatScreen: () => <MockFlow name="chat" /> }));
jest.mock('../QuickChannelScreen', () => ({ QuickChannelScreen: () => <MockFlow name="channel" /> }));
jest.mock('../QuickTaskScreen', () => ({ QuickTaskScreen: () => <MockFlow name="task" /> }));
function MockFlow({ name }: { name: string }) {
  const { Text } = require('react-native');
  useEffect(() => {
    mockMounts[name]!++;
    return () => void mockUnmounts[name]!++;
  }, [name]);
  return <Text testID={`flow:${name}`}>{name}</Text>;
}

jest.mock('expo-blur', () => ({ BlurView: () => null }));
jest.mock('expo-linear-gradient', () => ({ LinearGradient: () => null }));
const mockFinish = jest.fn(() => true);
jest.mock('../quickActionTask', () => ({ finishAndRemoveQuickActionTask: () => mockFinish() }));
let mockStatus = 'authed';
jest.mock('@taskboard/app/store/session', () => {
  const useSession: any = (sel: (s: { status: string }) => unknown) => sel({ status: mockStatus });
  useSession.getState = () => ({ status: mockStatus });
  return { useSession };
});
jest.mock('@taskboard/app/lib/refresh', () => ({ refreshSession: jest.fn(() => Promise.resolve(null)) }));
jest.mock('@taskboard/app/lib/runtime', () => ({ RuntimeProvider: ({ children }: { children: unknown }) => children }));
jest.mock('@tanstack/react-query', () => ({ QueryClientProvider: ({ children }: { children: unknown }) => children }));
jest.mock('../../context/appRuntime', () => ({ config: { authBase: '', persistToken: jest.fn(), getRefreshToken: jest.fn() }, queryClient: {} }));
jest.mock('react-native-safe-area-context', () => ({ SafeAreaProvider: ({ children }: { children: unknown }) => children, useSafeAreaInsets: () => ({ top: 24, bottom: 16, left: 0, right: 0 }) }));
jest.mock('../../components/ErrorBoundary', () => ({ ErrorBoundary: ({ children }: { children: unknown }) => children }));
jest.mock('../../components/Logo', () => {
  const { View } = require('react-native');
  return { Logo: () => <View testID="logo" /> };
});
jest.mock('../../components/glass/GlassSurface', () => {
  const { View } = require('react-native');
  return { GlassSurface: ({ children, style }: { children?: unknown; style?: unknown }) => <View testID="card" style={style as never}>{children as never}</View> };
});
jest.mock('lucide-react-native', () => {
  const { View } = require('react-native');
  return new Proxy({}, { get: (_t, name: string) => () => <View testID={`icon:${name}`} /> });
});
jest.mock('../../theme/ThemeProvider', () => ({
  ThemeProvider: ({ children }: { children: unknown }) => children,
  useAppTheme: () => ({ isDark: true }),
  useThemeColors: () => require('../../theme/themes').paletteFor('mossVelvet', 'dark'),
}));
let mockWidth = 393;
jest.mock('react-native/Libraries/Utilities/useWindowDimensions', () => ({ __esModule: true, default: () => ({ width: mockWidth, height: 800, scale: 2, fontScale: 1 }) }));

let r!: ReturnType<typeof create>;
const flat = (n: ReactTestInstance) => Object.assign({}, ...[n.props.style].flat(3).filter(Boolean)) as Record<string, any>;
const hostOnly = (n: ReactTestInstance) => typeof n.type === 'string';
const find = (pred: (n: ReactTestInstance) => boolean) => r.root.findAll((n) => hostOnly(n) && pred(n));
const texts = () => find((n) => (n.type as unknown) === 'Text').map((n) => [n.props.children].flat(5).join(''));
const tab = (label: string) => r.root.findAll((n) => n.props.accessibilityRole === 'tab' && n.props.accessibilityLabel === label && typeof n.props.onPress === 'function')[0]!;
const visible = (name: string) => {
  let n: ReactTestInstance | null = find((x) => x.props.testID === `flow:${name}`)[0]!;
  for (; n; n = n.parent) if (hostOnly(n) && flat(n).display === 'none') return false;
  return true;
};
const show = (mode: string) => act(() => void (r = create(<QuickRoot mode={mode} />)));

beforeEach(() => {
  mockStatus = 'authed';
  mockWidth = 393;
  for (const k of Object.keys(mockMounts)) {
    mockMounts[k] = 0;
    mockUnmounts[k] = 0;
  }
  mockFinish.mockClear();
});
afterEach(() => act(() => r?.unmount()));

describe('Quick Access card', () => {
  it('opens straight into the three tabs: no header, no title, no logo, no "Quick Access"', () => {
    show('chat');
    // nothing is written on the card but the three tab labels (and the stand-in flow's own marker)
    expect(texts().filter((t) => !['chat', 'channel', 'task'].includes(t))).toEqual(['Chats', 'Channel', 'Task']);
    expect(find((n) => n.props.testID === 'logo')).toHaveLength(0);
    expect(texts().join('|')).not.toContain('Quick Access');
    expect(texts().join('|')).not.toContain('BlissWork');
  });

  it.each([['chat', 'Chats'], ['channel', 'Channel'], ['task', 'Task']])('the launcher shortcut for %s opens on its own tab', (mode, label) => {
    show(mode);
    expect(tab(label).props.accessibilityState.selected).toBe(true);
    expect(mockMounts[mode]).toBe(1);
    expect(Object.entries(mockMounts).filter(([k]) => k !== mode).every(([, v]) => v === 0)).toBe(true);
  });

  it('an unknown mode falls back to Chats', () => {
    show('nonsense');
    expect(tab('Chats').props.accessibilityState.selected).toBe(true);
  });

  it('switching tabs shows the other flow and hides the first, without destroying it', () => {
    show('chat');
    act(() => tab('Task').props.onPress());
    expect(tab('Task').props.accessibilityState.selected).toBe(true);
    expect(tab('Chats').props.accessibilityState.selected).toBe(false);
    expect(visible('task')).toBe(true);
    expect(visible('chat')).toBe(false);
    expect(mockUnmounts.chat).toBe(0);
  });

  it('going back to a tab reuses it, so what was typed there is still there', () => {
    show('chat');
    act(() => tab('Channel').props.onPress());
    act(() => tab('Chats').props.onPress());
    act(() => tab('Channel').props.onPress());
    expect(mockMounts).toEqual({ chat: 1, channel: 1, task: 0 });
    expect(mockUnmounts).toEqual({ chat: 0, channel: 0, task: 0 });
    expect(visible('channel')).toBe(true);
  });

  it('a tab that was never opened is never loaded', () => {
    show('chat');
    act(() => tab('Channel').props.onPress());
    expect(mockMounts.task).toBe(0);
  });

  it('closes from the scrim (tap outside) and from hardware Back — after the exit animation, never before', () => {
    jest.useFakeTimers();
    const handlers: (() => boolean)[] = [];
    const add = jest.spyOn(BackHandler, 'addEventListener').mockImplementation(((_: string, h: () => boolean) => {
      handlers.push(h);
      return { remove: jest.fn() };
    }) as never);
    const closers = () => r.root.findAll((n) => n.props.accessibilityLabel === 'Close' && typeof n.props.onPress === 'function').filter((n, i, a) => a.indexOf(n) === i);
    const closeAndWait = (close: () => void) => {
      close();
      expect(mockFinish).not.toHaveBeenCalled(); // the card is still leaving
      act(() => void jest.advanceTimersByTime(600));
      expect(mockFinish).toHaveBeenCalledTimes(1);
      mockFinish.mockClear();
    };
    show('chat');
    const ways = closers().length;
    expect(ways).toBe(1); // the scrim: there is no × (no header)
    for (let i = 0; i < ways; i++) {
      act(() => r.unmount());
      show('chat'); // a card that has left cannot be closed again, so each way gets a fresh one
      closeAndWait(() => act(() => closers()[i]!.props.onPress()));
    }
    act(() => r.unmount());
    show('chat');
    expect(handlers.length).toBeGreaterThanOrEqual(1);
    closeAndWait(() => {
      let handled: boolean | undefined;
      act(() => {
        handled = handlers[handlers.length - 1]!();
      });
      expect(handled).toBe(true); // Back is consumed: the card leaves instead of the app
    });
    add.mockRestore();
    jest.useRealTimers();
  });

  it('a second close while the card is leaving does not end the task twice', () => {
    jest.useFakeTimers();
    show('chat');
    const close = r.root.findAll((n) => n.props.accessibilityLabel === 'Close' && typeof n.props.onPress === 'function')[0]!;
    act(() => {
      close.props.onPress();
      close.props.onPress();
    });
    act(() => void jest.advanceTimersByTime(600));
    expect(mockFinish).toHaveBeenCalledTimes(1);
    jest.useRealTimers();
  });

  it('tapping a tab does not close the card', () => {
    show('chat');
    act(() => tab('Channel').props.onPress());
    expect(mockFinish).not.toHaveBeenCalled();
  });

  it('keeps the card inside the screen: a side gap on a phone, a capped width on a wide screen', () => {
    const maxFor = (w: number) => {
      mockWidth = w;
      show('chat');
      const card = find((n) => n.props.testID === 'card')[0]!;
      let n: ReactTestInstance | null = card.parent;
      while (n && flat(n).maxWidth === undefined) n = n.parent;
      const max = flat(n!).maxWidth as number;
      act(() => r.unmount());
      return max;
    };
    expect(maxFor(360)).toBe(360 - 2 * CARD_SIDE);
    expect(maxFor(393)).toBe(393 - 2 * CARD_SIDE);
    expect(maxFor(800)).toBe(CARD_MAX_WIDTH);
  });

  it('is a compact card: it has a height cap, so it never takes the whole screen', () => {
    show('chat');
    const card = find((n) => n.props.testID === 'card')[0]!;
    let n: ReactTestInstance | null = card.parent;
    while (n && flat(n).maxWidth === undefined) n = n.parent;
    expect(flat(n!).maxHeight).toBe(CARD_MAX_HEIGHT);
    expect(CARD_MAX_HEIGHT).toBeLessThanOrEqual(560);
  });

  it('draws the side notch outside the card', () => {
    show('chat');
    const clip = find((n) => flat(n).overflow === 'hidden' && flat(n).left < 0 && flat(n).position === 'absolute');
    expect(clip).toHaveLength(1);
    expect(find((n) => flat(n).transform?.[0]?.rotate === '45deg')).toHaveLength(1);
  });
});

describe('before the session is confirmed', () => {
  it('shows no tabs and no flow while checking', async () => {
    mockStatus = 'loading';
    await act(async () => void (r = create(<QuickRoot mode="chat" />)));
    expect(tab('Chats')).toBeUndefined();
    expect(mockMounts.chat).toBe(0);
    expect(texts().join('|')).not.toContain('Quick Access'); // still no header while checking
  });

  it('offers retry and sign-in when there is no session', () => {
    mockStatus = 'anon';
    show('chat');
    expect(texts()).toEqual(expect.arrayContaining(['Session unavailable', 'Retry', 'Open BlissWork']));
    expect(mockMounts.chat).toBe(0);
  });
});
