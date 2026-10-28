import { Animated } from 'react-native';
import { act, create, type ReactTestInstance } from 'react-test-renderer';
import { Home, MessageCircle, CheckSquare, Video, MoreHorizontal } from 'lucide-react-native';
import { BottomNavButton } from '../BottomNavButton';
import { navColorsFor } from '../navColors';
import { BADGE_RIGHT, BADGE_TOP } from '../BottomNavButton';
import { NAV_HEIGHT, NAV_ICON_BOX, NAV_ICON_SIZE, NAV_ICON_STROKE, NAV_PILL_PADDING, navWidth } from '../tabBarMetrics';

/** One icon slot's width on a screen this wide. */
const slotWidth = (screen: number) => (navWidth(screen) - 2 * NAV_PILL_PADDING) / 5;
import type { ThemeMode } from '../../theme/themes';

// Each icon renders as a tagged View that records the size/stroke/colour it was asked to draw at.
jest.mock('lucide-react-native', () => {
  const { View } = require('react-native');
  return new Proxy({}, { get: (_t, name: string) => (p: { size: number; strokeWidth: number; color: string }) => <View testID={`icon:${name}`} size={p.size} strokeWidth={p.strokeWidth} color={p.color} /> });
});
let mockMode: ThemeMode = 'dark';
jest.mock('../../theme/ThemeProvider', () => ({
  useAppTheme: () => ({ isDark: mockMode === 'dark' }),
  useThemeColors: () => require('../../theme/themes').paletteFor('dominant', mockMode),
}));

type ButtonProps = Parameters<typeof BottomNavButton>[0]['button'];
const buttonProps = (over: Record<string, unknown> = {}) => ({ 'aria-label': 'Chats', 'aria-selected': false, onPress: jest.fn(), onLongPress: jest.fn(), testID: 'tab-chats', children: null, ...over }) as unknown as ButtonProps;

let r!: ReturnType<typeof create>;
function show(props: { Icon?: typeof Home; badge?: number; button?: ButtonProps } = {}) {
  const button = props.button ?? buttonProps();
  act(() => {
    r = create(<BottomNavButton Icon={props.Icon ?? MessageCircle} badge={props.badge} button={button} />);
  });
  return button;
}
const flat = (n: ReactTestInstance | undefined) => Object.assign({}, ...[n?.props.style].flat(3).filter(Boolean)) as Record<string, any>;
const hosts = (type: string) => r.root.findAll((n) => (n.type as unknown) === type);
const iconBox = () => hosts('View').find((n) => flat(n).width === NAV_ICON_BOX.width && flat(n).height === NAV_ICON_BOX.height)!;
const icon = () => r.root.findAll((n) => typeof n.props.testID === 'string' && n.props.testID.startsWith('icon:'))[0]!;

beforeEach(() => {
  mockMode = 'dark';
});
afterEach(() => act(() => r?.unmount()));

describe('one item', () => {
  it('shows only its icon and keeps its accessibility name from the navigator', () => {
    show();
    expect(icon().props.testID).toBe('icon:MessageCircle');
    expect(hosts('Text')).toHaveLength(0);
    const pressable = r.root.findAll((n) => typeof n.props.onPress === 'function')[0]!;
    expect(pressable.props.accessibilityLabel).toBe('Chats');
    expect(pressable.props.role).toBe('tab');
    expect(pressable.props.testID).toBe('tab-chats');
  });

  it('passes taps and long presses to the navigator', () => {
    const button = show();
    const p = r.root.findAll((n) => typeof n.props.onPress === 'function')[0]!;
    act(() => p.props.onPress({}));
    act(() => p.props.onLongPress({}));
    expect(button.onPress).toHaveBeenCalledTimes(1);
    expect(button.onLongPress).toHaveBeenCalledTimes(1);
  });

  it('the whole slot is the touch target: it fills the item and the bar is comfortably tall', () => {
    show();
    const p = r.root.findAll((n) => typeof n.props.onPress === 'function')[0]!;
    const style = Object.assign({}, ...[typeof p.props.style === 'function' ? p.props.style({ pressed: false }) : p.props.style].flat(3).filter(Boolean));
    expect(style.flex).toBe(1);
    expect(style.alignSelf).toBe('stretch');
    expect(NAV_HEIGHT).toBeGreaterThanOrEqual(76);
    expect(slotWidth(360)).toBeGreaterThanOrEqual(48);
    expect(NAV_ICON_BOX.height).toBeGreaterThanOrEqual(NAV_ICON_SIZE);
  });
});

describe('every item is built the same way (so the five cannot sit at different heights)', () => {
  const items = [
    ['Home', Home],
    ['Chats', MessageCircle],
    ['Tasks', CheckSquare],
    ['Meeting', Video],
    ['More', MoreHorizontal],
  ] as const;

  it.each(items)('%s: same icon size, stroke and centred icon box', (name, Icon) => {
    show({ Icon, button: buttonProps({ 'aria-label': name }) });
    expect(icon().props.size).toBe(NAV_ICON_SIZE);
    expect(icon().props.strokeWidth).toBe(NAV_ICON_STROKE);
    expect(flat(iconBox()).alignItems).toBe('center');
    expect(flat(iconBox()).justifyContent).toBe('center');
  });
});

describe('active and inactive', () => {
  const highlight = () => r.root.findAll((n) => typeof n.type === 'string' && n.props.testID === 'nav-highlight')[0]!;

  it.each([
    ['dark', true, '#FFFFFF'],
    ['light', false, '#000000'],
  ] as const)('%s mode: the selected item gets a grey circle, and icon contrast is the same either way', (_name, isDark, foreground) => {
    mockMode = isDark ? 'dark' : 'light';
    show({ button: buttonProps({ 'aria-selected': true }) });
    expect(icon().props.color).toBe(foreground);
    expect(flat(highlight()).opacity).toBe(1);
    expect(flat(highlight()).backgroundColor).toMatch(/^rgba\(/);
    expect(flat(highlight()).borderRadius).toBe(NAV_ICON_BOX.width / 2);
    act(() => r.unmount());
    show({ button: buttonProps({ 'aria-selected': false }) });
    expect(icon().props.color).toBe(foreground);
    expect(flat(highlight()).opacity).toBe(0);
  });

  it('the circle is a light grey on the white bar and a dark grey on the black bar', () => {
    const ink = (isDark: boolean) => {
      mockMode = isDark ? 'dark' : 'light';
      show({ button: buttonProps({ 'aria-selected': true }) });
      const m = /rgba\((\d+), (\d+), (\d+), ([\d.]+)\)/.exec(flat(highlight()).backgroundColor)!;
      act(() => r.unmount());
      return { rgb: [Number(m[1]), Number(m[2]), Number(m[3])], alpha: Number(m[4]) };
    };
    const light = ink(false);
    expect(light.rgb).toEqual([0, 0, 0]); // black ink at low alpha over the white bar = light grey
    expect(light.alpha).toBeGreaterThan(0.08);
    expect(light.alpha).toBeLessThan(0.25);
    const dark = ink(true);
    expect(dark.rgb).toEqual([255, 255, 255]); // white ink at low alpha over the black bar = dark grey
    expect(dark.alpha).toBeGreaterThan(0.08);
    expect(dark.alpha).toBeLessThan(0.3);
  });

  it('moving to another tab eases the circle in and out over a short moment, on the native driver', () => {
    const timing = jest.spyOn(Animated, 'timing');
    try {
      show({ button: buttonProps({ 'aria-selected': false }) });
      timing.mockClear();
      act(() => r.update(<BottomNavButton Icon={MessageCircle} button={buttonProps({ 'aria-selected': true })} />));
      // The selected state is already true; the circle is on its way.
      expect(r.root.findAll((n) => n.props.role === 'tab')[0]!.props['aria-selected']).toBe(true);
      expect(timing).toHaveBeenCalledTimes(1);
      expect(timing.mock.calls[0]![1]).toMatchObject({ toValue: 1, useNativeDriver: true });
      const ms = timing.mock.calls[0]![1].duration as number;
      expect(ms).toBeGreaterThanOrEqual(80); // not an instant snap
      expect(ms).toBeLessThanOrEqual(300); // and not a slow, showy animation
      timing.mockClear();
      act(() => r.update(<BottomNavButton Icon={MessageCircle} button={buttonProps({ 'aria-selected': false })} />));
      expect(timing).toHaveBeenCalledTimes(1);
      expect(timing.mock.calls[0]![1]).toMatchObject({ toValue: 0 });
      // An unrelated re-render (a new badge count) does not restart it.
      timing.mockClear();
      act(() => r.update(<BottomNavButton Icon={MessageCircle} badge={3} button={buttonProps({ 'aria-selected': false })} />));
      expect(timing).not.toHaveBeenCalled();
    } finally {
      timing.mockRestore();
    }
  });

  it('does not animate on first render: a selected item is already fully highlighted', () => {
    show({ button: buttonProps({ 'aria-selected': true }) });
    expect(flat(highlight()).opacity).toBe(1);
  });

  it('switching state moves nothing: the icon box stays the same size', () => {
    show({ button: buttonProps({ 'aria-selected': false }) });
    const before = [flat(iconBox()).width, flat(iconBox()).height];
    act(() => r.unmount());
    show({ button: buttonProps({ 'aria-selected': true }) });
    const after = [flat(iconBox()).width, flat(iconBox()).height];
    expect(after).toEqual(before);
  });

  it.each([
    ['dominant', 'light'],
    ['dominant', 'dark'],
    ['linen', 'light'],
    ['linen', 'dark'],
    ['merino', 'light'],
    ['merino', 'dark'],
    ['whiteSmoke', 'light'],
    ['whiteSmoke', 'dark'],
    ['mossVelvet', 'light'],
    ['mossVelvet', 'dark'],
    ['irisWave', 'light'],
    ['irisWave', 'dark'],
  ] as const)('%s/%s follows the active theme mode', (_family, mode) => {
    mockMode = mode;
    show({ button: buttonProps({ 'aria-selected': true }) });
    expect(icon().props.color).toBe(navColorsFor(mode === 'dark').foreground);
  });
});

describe('the unread badge', () => {
  const badgeHost = () => hosts('View').find((n) => flat(n).position === 'absolute' && n.props.testID !== 'nav-highlight')!;
  const texts = () => hosts('Text').map((n) => [n.props.children].flat().join(''));

  it('shows the count on the icon, capped at 99+, and nothing for zero or none', () => {
    show({ badge: 7 });
    expect(texts()).toContain('7');
    act(() => r.unmount());
    show({ badge: 250 });
    expect(texts()).toContain('99+');
    act(() => r.unmount());
    show({ badge: 0 });
    expect(hosts('View').some((n) => flat(n).position === 'absolute' && n.props.testID !== 'nav-highlight')).toBe(false);
    act(() => r.unmount());
    show();
    expect(hosts('View').some((n) => flat(n).position === 'absolute' && n.props.testID !== 'nav-highlight')).toBe(false);
  });

  it('sits at the top-right of the circle, inside the capsule and the slot, and cannot move the icon', () => {
    show({ badge: 12 });
    const b = flat(badgeHost());
    const marginAbove = (NAV_HEIGHT - NAV_ICON_BOX.height) / 2;
    expect(b.top).toBe(BADGE_TOP);
    expect(b.right).toBe(BADGE_RIGHT);
    expect(marginAbove + b.top).toBeGreaterThanOrEqual(0); // not above the capsule
    expect(-b.right).toBeLessThanOrEqual((slotWidth(393) - NAV_ICON_BOX.width) / 2); // not past the slot (a 393 dp phone)
    expect(flat(iconBox()).width).toBe(NAV_ICON_BOX.width);
    expect(flat(iconBox()).height).toBe(NAV_ICON_BOX.height);
    expect(badgeHost().props.pointerEvents).toBe('none');
  });
});
