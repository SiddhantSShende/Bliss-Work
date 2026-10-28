import { act, create, type ReactTestInstance } from 'react-test-renderer';
import { encodeLocation, encodeMedia } from '@taskboard/app/chatEnvelope';
import { MessageRow } from '../MessageRow';
import { paletteFor } from '../../theme/themes';

// Icons render as a tagged View carrying their colour, so receipt tints can be asserted.
jest.mock('lucide-react-native', () => {
  const { View } = require('react-native');
  return new Proxy({}, { get: (_t, name: string) => (p: { color?: string }) => <View testID={`icon:${name}`} color={p.color} /> });
});
jest.mock('expo-linear-gradient', () => {
  const { View } = require('react-native');
  return { LinearGradient: ({ children, style }: { children: unknown; style?: unknown }) => <View testID="gradient-bubble" style={style as never}>{children}</View> };
});
let mockMode: 'dark' | 'light' = 'dark';
jest.mock('../../theme/ThemeProvider', () => ({
  useThemeColors: () => require('../../theme/themes').paletteFor('dominant', mockMode),
}));
jest.mock('../../calls/CallProvider', () => ({ useCalls: () => ({ openCallLink: () => false }) }));
jest.mock('@taskboard/app/lib/runtime', () => ({ useRuntime: () => ({ api: { attachmentLinks: jest.fn(async () => []), mediaUrl: (p: string) => p } }) }));

let r!: ReturnType<typeof create>;
type Over = Partial<Parameters<typeof MessageRow>[0]>;
function show(message: { body: string; kind?: string; deletedForAll?: boolean; status?: 'SENT' | 'DELIVERED' | 'SEEN' }, over: Over = {}) {
  const onLongPress = jest.fn();
  const onToggleSelected = jest.fn();
  act(() => {
    r = create(
      <MessageRow
        message={message}
        mine={false}
        time="10:42"
        isResolved
        reactions={[]}
        onToggleReaction={jest.fn()}
        selectionMode={false}
        selected={false}
        onToggleSelected={onToggleSelected}
        onLongPress={onLongPress}
        {...over}
      />,
    );
  });
  return { onLongPress, onToggleSelected };
}
const hostTexts = () => r.root.findAll((n) => (n.type as unknown) === 'Text');
const textNode = (text: string): ReactTestInstance | undefined => hostTexts().find((n) => [n.props.children].flat().join('') === text);
const flat = (n: ReactTestInstance) => Object.assign({}, ...[n.props.style].flat(3).filter(Boolean)) as { fontSize?: number; lineHeight?: number; color?: string };
const hasGradientBubble = () => r.root.findAll((n) => n.props.testID === 'gradient-bubble').length > 0;
const icons = (name: string) => r.root.findAll((n) => n.props.testID === `icon:${name}`);
const rowStyle = () => r.root.findAll((n) => (n.type as unknown) === 'View' && [n.props.style].flat(3).some((s: { justifyContent?: string } | null) => s?.justifyContent === 'flex-end' || s?.justifyContent === 'flex-start'))[0]!;

beforeEach(() => {
  mockMode = 'dark';
});
afterEach(() => act(() => r?.unmount()));

describe('a single emoji', () => {
  it.each(['😀', '❤️', '👍🏽', '🇮🇳', '👨‍👩‍👧‍👦'])('%s is drawn large, without a bubble', (emoji) => {
    show({ body: emoji }, { mine: true });
    const t = textNode(emoji)!;
    expect(t).toBeDefined();
    expect(flat(t).fontSize).toBe(64);
    expect(hasGradientBubble()).toBe(false);
  });

  it('the text of the message is exactly what was sent', () => {
    show({ body: '👨‍👩‍👧‍👦' });
    expect(textNode('👨‍👩‍👧‍👦')).toBeDefined();
  });

  it('keeps the time, and aligns by who sent it', () => {
    show({ body: '😀' }, { mine: true });
    expect(textNode('10:42')).toBeDefined();
    expect(rowStyle().props.style).toBeDefined();
    expect([rowStyle().props.style].flat(3).some((s: { justifyContent?: string } | null) => s?.justifyContent === 'flex-end')).toBe(true);
    act(() => r.unmount());
    show({ body: '😀' }, { mine: false });
    expect([rowStyle().props.style].flat(3).some((s: { justifyContent?: string } | null) => s?.justifyContent === 'flex-end')).toBe(false);
  });

  it('shows the sender name above a channel member\'s emoji, but not above your own', () => {
    show({ body: '😀' }, { mine: false, senderName: 'Asha' });
    expect(textNode('Asha')).toBeDefined();
    act(() => r.unmount());
    show({ body: '😀' }, { mine: true, senderName: 'Asha' });
    expect(textNode('Asha')).toBeUndefined();
  });

  it('keeps the star on a starred emoji message', () => {
    show({ body: '😀' }, { starred: true });
    expect(icons('Star').length).toBeGreaterThan(0);
  });
});

describe('delivery and read status stay visible on your own emoji', () => {
  it('shows the right tick for each DM state, in theme colours (not white-on-nothing)', () => {
    const colors = paletteFor('dominant', 'dark');
    show({ body: '😀', status: 'SEEN' }, { mine: true });
    expect(icons('CheckCheck')[0]!.props.color).toBe(colors.accent);
    act(() => r.unmount());
    show({ body: '😀', status: 'DELIVERED' }, { mine: true });
    expect(icons('CheckCheck')[0]!.props.color).toBe(colors.muted);
    act(() => r.unmount());
    show({ body: '😀', status: 'SENT' }, { mine: true });
    expect(icons('Check')[0]!.props.color).toBe(colors.muted);
  });

  it('shows the channel read indicator and its label, and keeps it tappable', () => {
    const onOpenSeenBy = jest.fn();
    show({ body: '😀' }, { mine: true, receipt: { state: 'seen', label: 'Seen by 3', a11y: 'Seen by 3. Tap to see who' }, onOpenSeenBy });
    expect(textNode('Seen by 3')).toBeDefined();
    const btn = r.root.findAll((n) => n.props.accessibilityLabel === 'Seen by 3. Tap to see who' && typeof n.props.onPress === 'function')[0]!;
    act(() => btn.props.onPress());
    expect(onOpenSeenBy).toHaveBeenCalledTimes(1);
  });

  it('a normal text bubble keeps its original white ticks', () => {
    show({ body: 'Hello', status: 'SEEN' }, { mine: true });
    expect(icons('CheckCheck')[0]!.props.color).toBe('#dbeafe');
  });

  it('other people\'s emoji have no ticks', () => {
    show({ body: '😀', status: 'SEEN' }, { mine: false });
    expect(icons('CheckCheck')).toHaveLength(0);
  });
});

describe('several emoji', () => {
  it('are larger than text but smaller than a single emoji, shrinking as there are more', () => {
    const size = (n: number) => {
      show({ body: '😀'.repeat(n) });
      const f = flat(textNode('😀'.repeat(n))!).fontSize!;
      act(() => r.unmount());
      return f;
    };
    const [one, two, three, five, ten] = [size(1), size(2), size(3), size(5), size(10)];
    expect(one).toBeGreaterThan(two);
    expect(two).toBeGreaterThan(three);
    expect(three).toBeGreaterThan(five);
    expect(five).toBeGreaterThan(ten);
    expect(ten).toBeGreaterThan(15);
  });

  it('😀😂 has no bubble either', () => {
    show({ body: '😀😂' }, { mine: true });
    expect(hasGradientBubble()).toBe(false);
    expect(flat(textNode('😀😂')!).fontSize).toBe(48);
  });
});

describe('anything else stays an ordinary message', () => {
  it.each(['Hello 😀', '😀 Hello', 'Hi😀', 'https://example.com', '   ', '😀 😂', '©', '1'])('%j', (body) => {
    show({ body }, { mine: true });
    expect(hasGradientBubble()).toBe(true); // the normal coloured bubble
    const t = hostTexts().find((n) => flat(n).fontSize === 15);
    expect(t).toBeDefined();
  });

  it('long text with emoji uses the normal layout and font size', () => {
    const body = `${'a long message '.repeat(12)}😀`;
    show({ body }, { mine: true });
    expect(hasGradientBubble()).toBe(true);
    expect(hostTexts().some((n) => flat(n).fontSize === 15)).toBe(true);
  });

  it('a wall of emoji past the limit stays an ordinary message', () => {
    show({ body: '😀'.repeat(13) }, { mine: true });
    expect(hasGradientBubble()).toBe(true);
  });

  it('attachments, locations, deleted messages and system entries keep their own rendering', () => {
    show({ body: encodeMedia([{ id: 'a', name: '😀.png', size: 1, mime: 'image/png' }]) }, { mine: true });
    expect(hasGradientBubble()).toBe(true);
    act(() => r.unmount());
    show({ body: encodeLocation({ lat: 1, lng: 2, label: '😀' }) }, { mine: true });
    expect(hasGradientBubble()).toBe(true);
    act(() => r.unmount());
    show({ body: '😀', deletedForAll: true }, { mine: true });
    expect(textNode('This message was deleted')).toBeDefined();
    expect(textNode('😀')).toBeUndefined();
    act(() => r.unmount());
    show({ body: '😀', kind: 'call_missed' }, { mine: true });
    expect(hasGradientBubble()).toBe(true);
  });
});

describe('themes', () => {
  it.each(['dark', 'light'] as const)('the emoji and its time are drawn in the %s theme\'s own colours', (mode) => {
    mockMode = mode;
    const colors = paletteFor('dominant', mode);
    show({ body: '😀' }, { mine: true });
    expect(flat(textNode('😀')!).color).toBe(colors.fg);
    expect(flat(textNode('10:42')!).color).toBe(colors.muted);
  });
});

describe('the message actions still work on an emoji message', () => {
  it('long press reaches the row (reactions / message menu)', () => {
    const { onLongPress } = show({ body: '😀' });
    const pressable = r.root.findAll((n) => typeof n.props.onLongPress === 'function')[0]!;
    act(() => pressable.props.onLongPress());
    expect(onLongPress).toHaveBeenCalledTimes(1);
  });

  it('selection still ticks the message and shows the checkbox', () => {
    const { onToggleSelected } = show({ body: '😀' }, { selectionMode: true });
    const row = r.root.findAll((n) => n.props.accessibilityRole === 'checkbox' && typeof n.props.onPress === 'function')[0]!;
    act(() => row.props.onPress());
    expect(onToggleSelected).toHaveBeenCalledTimes(1);
    expect(textNode('😀')).toBeDefined();
  });

  it('reactions are still drawn under it', () => {
    show({ body: '😀' }, { reactions: [{ emoji: '👍', count: 2, mine: true }] as never });
    expect(hostTexts().some((n) => [n.props.children].flat().join('').includes('👍'))).toBe(true);
  });
});
