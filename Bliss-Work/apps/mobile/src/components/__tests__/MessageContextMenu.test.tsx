import { StyleSheet, Text } from 'react-native';
import { act, create, type ReactTestInstance } from 'react-test-renderer';
import { buildMessageActions } from '../../screens/chats/MessageActionSheet';
import { MessageContextMenu } from '../MessageContextMenu';

jest.mock('lucide-react-native', () => new Proxy({}, { get: () => () => null }));
jest.mock('expo-blur', () => ({ BlurView: () => null }));
jest.mock('react-native-safe-area-context', () => ({ useSafeAreaInsets: () => ({ top: 30, bottom: 20, left: 0, right: 0 }) }));
jest.mock('../../theme/ThemeProvider', () => {
  const colors = require('../../theme/themes').paletteFor('dominant', 'dark');
  return { useAppTheme: () => ({ colors, isDark: true }), useThemeColors: () => colors };
});
jest.mock('../glass/GlassSurface', () => ({ GlassSurface: ({ children, style }: { children: unknown; style?: unknown }) => { const { View } = require('react-native'); return <View style={style as never}>{children}</View>; } }));
// The popup publishes itself into the app's overlay layer; capture that layer and render it.
let mockLayer: unknown = null;
jest.mock('../glass/GlassProvider', () => ({
  useGlass: () => ({ targetRef: { current: null }, setLayer: (_id: string, node: unknown) => { mockLayer = node; }, removeLayer: () => { mockLayer = null; } }),
}));

const noop = () => undefined;
const flat = (n: ReactTestInstance) => StyleSheet.flatten(n.props.style) ?? {};
const press = (r: ReturnType<typeof create>, label: string) => act(() => r.root.findAll((n) => n.props.accessibilityLabel === label && typeof n.props.onPress === 'function')[0]!.props.onPress());

function open(over: Partial<Parameters<typeof MessageContextMenu>[0]> = {}) {
  const calls = { react: jest.fn(), picker: jest.fn(), close: jest.fn(), reply: jest.fn(), forward: jest.fn(), star: jest.fn(), copy: jest.fn(), del: jest.fn() };
  const props = {
    visible: true,
    anchor: { x: 20, y: 400, width: 200, height: 60 },
    mine: false,
    renderMessage: () => <Text>pressed message</Text>,
    activeEmojis: [] as string[],
    onReact: calls.react,
    onOpenPicker: calls.picker,
    actions: buildMessageActions({ onReply: calls.reply, onForward: calls.forward, onToggleStar: calls.star, onCopy: calls.copy, onDelete: calls.del }),
    onClose: calls.close,
    ...over,
  };
  act(() => {
    create(<MessageContextMenu {...props} />);
  });
  let layer!: ReturnType<typeof create>;
  act(() => {
    layer = create(<>{mockLayer as never}</>);
  });
  return { r: layer, calls };
}
const texts = (r: ReturnType<typeof create>) => r.root.findAll((n) => (n.type as unknown) === 'Text').map((t) => [t.props.children].flat().join(''));

beforeEach(() => {
  mockLayer = null;
});

describe('the reaction bar', () => {
  it('shows 👍 ❤️ 😂 😮 😢 🙏 and the + for the full picker, above the message', () => {
    const { r } = open();
    const labels = r.root.findAll((n) => /^React /.test(n.props.accessibilityLabel ?? '') && typeof n.props.onPress === 'function').map((n) => n.props.accessibilityLabel);
    expect([...new Set(labels)]).toEqual(['React 👍', 'React ❤️', 'React 😂', 'React 😮', 'React 😢', 'React 🙏']);
    expect(r.root.findAll((n) => n.props.accessibilityLabel === 'More reactions').length).toBeGreaterThan(0);
  });

  it('saves the tapped reaction and closes; + opens the full picker and closes', () => {
    const { r, calls } = open();
    press(r, 'React 😢');
    expect(calls.react).toHaveBeenCalledWith('😢');
    expect(calls.close).toHaveBeenCalledTimes(1);
    press(r, 'More reactions');
    expect(calls.picker).toHaveBeenCalledTimes(1);
  });

  it('marks the emoji I already reacted with as selected (tapping again removes it)', () => {
    const { r } = open({ activeEmojis: ['❤️'] });
    const on = r.root.findAll((n) => n.props.accessibilityLabel === 'React ❤️' && n.props.accessibilityState);
    expect(on[0]!.props.accessibilityState.selected).toBe(true);
    const off = r.root.findAll((n) => n.props.accessibilityLabel === 'React 👍' && n.props.accessibilityState);
    expect(off[0]!.props.accessibilityState.selected).toBe(false);
  });

  it('is left out for a deleted message', () => {
    const { r } = open({ showReactions: false });
    expect(r.root.findAll((n) => /^React /.test(n.props.accessibilityLabel ?? '')).length).toBe(0);
  });
});

describe('the action menu below the message', () => {
  it('lists Reply, Forward, Star, Copy, Delete, Cancel in that order', () => {
    const { r } = open();
    const ts = texts(r);
    const order = ['Reply', 'Forward', 'Star', 'Copy', 'Delete', 'Cancel'].map((l) => ts.indexOf(l));
    expect(order.every((i) => i >= 0)).toBe(true);
    expect([...order].sort((a, b) => a - b)).toEqual(order);
  });

  it('runs the chosen action and closes', () => {
    const { r, calls } = open();
    press(r, 'Forward');
    expect(calls.forward).toHaveBeenCalledTimes(1);
    expect(calls.close).toHaveBeenCalledTimes(1);
    press(r, 'Delete');
    expect(calls.del).toHaveBeenCalledTimes(1);
  });

  it('Cancel closes the menu and changes nothing', () => {
    const { r, calls } = open();
    press(r, 'Cancel');
    expect(calls.close).toHaveBeenCalledTimes(1);
    for (const f of [calls.reply, calls.forward, calls.star, calls.copy, calls.del, calls.react]) expect(f).not.toHaveBeenCalled();
  });

  it('tapping outside (the backdrop) closes it', () => {
    const { r, calls } = open();
    press(r, 'Close message menu');
    expect(calls.close).toHaveBeenCalledTimes(1);
  });

  it('shows Unstar once the message is starred', () => {
    const actions = buildMessageActions({ onReply: noop, onForward: noop, onToggleStar: noop, starred: true, onCopy: noop, onDelete: noop });
    expect(texts(open({ actions }).r)).toContain('Unstar');
  });
});

describe('placement', () => {
  const placed = (r: ReturnType<typeof create>) => {
    const abs = r.root.findAll((n) => (n.type as unknown) === 'View' && flat(n).position === 'absolute' && typeof flat(n).top === 'number' && typeof flat(n).left === 'number' && typeof flat(n).width === 'number');
    return abs.map((n) => flat(n) as { top: number; left: number; width: number; height: number });
  };

  it('keeps the bar and the menu inside the screen for a message at the very top', () => {
    const { r } = open({ anchor: { x: 0, y: 0, width: 200, height: 60 } });
    for (const p of placed(r)) {
      expect(p.top).toBeGreaterThanOrEqual(30); // below the top inset
      expect(p.left).toBeGreaterThanOrEqual(0);
    }
  });

  it('keeps them inside for a message at the very bottom', () => {
    const { r } = open({ anchor: { x: 0, y: 1320, width: 200, height: 60 } });
    for (const p of placed(r)) expect(p.top + p.height).toBeLessThanOrEqual(1334 - 20);
  });

  it('right-aligns the popups for my own message and keeps them inside the width', () => {
    const { r } = open({ mine: true, anchor: { x: 500, y: 600, width: 240, height: 60 } });
    for (const p of placed(r)) expect(p.left + p.width).toBeLessThanOrEqual(750);
  });
});
