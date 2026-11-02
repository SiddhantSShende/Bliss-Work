import * as fs from 'node:fs';
import * as path from 'node:path';
import {
  NAV_DARK_BACKGROUND,
  NAV_DARK_FOREGROUND,
  NAV_LIGHT_BACKGROUND,
  NAV_LIGHT_FOREGROUND,
} from '../navColors';
import {
  NAV_BOTTOM_GAP,
  NAV_HEIGHT,
  NAV_HORIZONTAL_INSET,
  NAV_ICON_BOX,
  NAV_ICON_SIZE,
  NAV_RADIUS,
  NAV_MAX_WIDTH as NAV_MAX,
  NAV_PILL_PADDING as PAD,
  NAV_WIDTH_FRACTION,
  navSideInset as sideInsetFor,
  navWidth,
  NAV_TOP_GAP,
} from '../tabBarMetrics';

const read = (f: string) => fs.readFileSync(path.join(__dirname, '..', f), 'utf8');
const SRC = read('AppTabs.tsx');
const BUTTON = read('BottomNavButton.tsx');

// AppTabs pulls in the navigators and the whole app; its layout CONFIGURATION is what is pinned here.
// (The behaviour — switching, hiding on full-screen routes, resetting a section — is tested against the real bar in
// tabBarVisibility.test.tsx and tabReset.test.tsx.)
describe('bottom tab bar layout', () => {
  it('uses exact theme-aware black/white bar and icon colours', () => {
    expect(NAV_DARK_BACKGROUND).toBe('#000000');
    expect(NAV_DARK_FOREGROUND).toBe('#FFFFFF');
    expect(NAV_LIGHT_BACKGROUND).toBe('#F7F5FA');
    expect(NAV_LIGHT_FOREGROUND).toBe('#000000');
    expect(SRC).toContain('navColorsFor(isDark)');
    expect(SRC).toContain('backgroundColor: navColors.background');
  });

  it('draws an inset capsule and keeps the safe area and floating gap in layout', () => {
    expect(SRC).toContain('tabBarBackground');
    expect(SRC).toContain('borderRadius: NAV_RADIUS');
    expect(SRC).toContain('start: sideInset');
    expect(SRC).toContain('end: sideInset');
    expect(SRC).toContain('bottom: insets.bottom + NAV_BOTTOM_GAP');
    expect(SRC).toContain('height: NAV_TOP_GAP + NAV_HEIGHT + insets.bottom + NAV_BOTTOM_GAP');
    expect(SRC).toContain('paddingTop: NAV_TOP_GAP');
    expect(SRC).toContain('top: NAV_TOP_GAP');
    expect(NAV_TOP_GAP).toBeGreaterThan(0);
    expect(SRC).toContain('paddingBottom: insets.bottom + NAV_BOTTOM_GAP');
    expect(NAV_RADIUS).toBeGreaterThanOrEqual(NAV_HEIGHT / 2);
    expect(NAV_HORIZONTAL_INSET).toBeGreaterThan(0);
    expect(NAV_BOTTOM_GAP).toBeGreaterThan(0);
  });

  it('is a floating pill 76-88 dp tall whose slots are comfortable touch targets', () => {
    expect(NAV_HEIGHT).toBeGreaterThanOrEqual(76);
    expect(NAV_HEIGHT).toBeLessThanOrEqual(88);
    expect((navWidth(360) - 2 * PAD) / 5).toBeGreaterThanOrEqual(48);
  });

  it('floats over the screens: pinned to the bottom of the window and out of the layout, only as wide as the capsule', () => {
    expect(SRC).toMatch(/position:\s*'absolute',[\s\S]*?start: sideInset,\s*end: sideInset,\s*bottom: 0,/);
    // The capsule fills the (already capsule-wide) bar; it is not offset a second time.
    expect(SRC).toMatch(/top: NAV_TOP_GAP,\s*left: 0,\s*right: 0,/);
  });

  it('lifts the capsule off the content with a shadow and a hairline rim', () => {
    expect(SRC).toContain('elevation: 6');
    expect(SRC).toContain('shadowOpacity:');
    expect(SRC).toContain('borderWidth: StyleSheet.hairlineWidth');
  });

  it('has exactly five icon-only tabs in order, each with an accessibility name', () => {
    expect((SRC.match(/<Tab\.Screen/g) ?? []).length).toBe(5);
    const names = [...SRC.matchAll(/tabBarAccessibilityLabel: '([^']+)'/g)].map((m) => m[1]);
    expect(names).toEqual(['Home', 'Chats', 'Tasks', 'Meeting', 'More']);
    expect(SRC).not.toContain(' label=');
    expect(BUTTON).not.toContain('<Text');
  });

  it('keeps the unread badges on Chats, Tasks and More only', () => {
    expect(SRC).toMatch(/renderTabBarButton\.bind\(null, MessageCircle, chatsBadge\)/);
    expect(SRC).toMatch(/renderTabBarButton\.bind\(null, CheckSquare, tasksBadge\)/);
    expect(SRC).toMatch(/renderTabBarButton\.bind\(null, MoreHorizontal, moreBadge\)/);
    expect(SRC).toMatch(/renderTabBarButton\.bind\(null, Home, undefined\)/);
    expect(SRC).toMatch(/renderTabBarButton\.bind\(null, Video, undefined\)/);
  });

  it('uses one icon size and a fixed active-icon circle for every tab', () => {
    expect(BUTTON).toContain('size={NAV_ICON_SIZE}');
    expect((BUTTON.match(/<Icon /g) ?? []).length).toBe(1); // one place draws the icon: all five are the same size
    expect(NAV_ICON_SIZE).toBeGreaterThanOrEqual(24);
    expect(NAV_ICON_BOX.height).toBeGreaterThanOrEqual(NAV_ICON_SIZE);
    expect(NAV_ICON_BOX.width).toBeGreaterThanOrEqual(NAV_ICON_SIZE);
    expect(BUTTON).toContain('backgroundColor: withAlpha(tint');
  });

  it('centres every item in its slot on both axes with no padding of its own', () => {
    expect(SRC).toMatch(/TAB_ITEM_STYLE\s*=\s*\{[^}]*padding:\s*0[^}]*alignItems:\s*'center'[^}]*justifyContent:\s*'center'/s);
    expect(SRC).toContain('tabBarItemStyle: TAB_ITEM_STYLE');
  });
});

describe('capsule width', () => {
  const capsuleWidth = (screen: number) => screen - 2 * sideInsetFor(screen);
  const slotWidth = (screen: number) => (capsuleWidth(screen) - 2 * PAD) / 5;

  it('takes about 88% of the screen on a phone (84-90%), centred', () => {
    expect(NAV_WIDTH_FRACTION).toBeGreaterThanOrEqual(0.84);
    expect(NAV_WIDTH_FRACTION).toBeLessThanOrEqual(0.9);
    for (const w of [360, 393, 412]) {
      expect(capsuleWidth(w)).toBeCloseTo(w * NAV_WIDTH_FRACTION, 5);
      expect(sideInsetFor(w) * 2 + capsuleWidth(w)).toBeCloseTo(w, 5); // equal gap on both sides
    }
  });

  it('keeps a phone-sized bar on a wide screen instead of stretching across it', () => {
    for (const w of [600, 800, 1280]) expect(capsuleWidth(w)).toBe(NAV_MAX);
  });

  it('never goes closer to the screen edge than the minimum gap', () => {
    for (const w of [240, 280, 320]) expect(sideInsetFor(w)).toBeGreaterThanOrEqual(NAV_HORIZONTAL_INSET);
  });

  it('gives every icon slot room for its circle on a phone, and the slots fill the pill exactly', () => {
    for (const w of [320, 360, 393, 412, 600]) {
      expect(slotWidth(w)).toBeGreaterThanOrEqual(NAV_ICON_BOX.width);
      expect(slotWidth(w) * 5 + 2 * PAD).toBeCloseTo(capsuleWidth(w));
    }
  });

  it('the bar, its background and its row all use the same side gap', () => {
    expect(SRC).toContain('navSideInset(width)');
    expect(SRC).toMatch(/paddingHorizontal:\s*NAV_PILL_PADDING/);
  });
});
