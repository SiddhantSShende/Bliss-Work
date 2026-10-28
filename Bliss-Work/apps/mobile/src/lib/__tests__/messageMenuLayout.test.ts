import { alignedLeft, computeMenuLayout, type MenuLayoutInput } from '../messageMenuLayout';

const base: MenuLayoutInput = {
  window: { width: 400, height: 800 },
  insets: { top: 30, bottom: 20 },
  anchor: { x: 20, y: 400, width: 200, height: 60 },
  mine: false,
  bar: { width: 320, height: 52 },
  menu: { width: 220, height: 280 },
};
const inside = (l: ReturnType<typeof computeMenuLayout>, i: MenuLayoutInput, barH = i.bar.height, menuH = i.menu.height) => {
  const top = i.insets.top;
  const bottom = i.window.height - i.insets.bottom;
  expect(l.bar.top).toBeGreaterThanOrEqual(top);
  expect(l.menu.top + menuH).toBeLessThanOrEqual(bottom);
  expect(l.bar.left).toBeGreaterThanOrEqual(0);
  expect(l.bar.left + i.bar.width).toBeLessThanOrEqual(i.window.width);
  expect(l.menu.left).toBeGreaterThanOrEqual(0);
  expect(l.menu.left + i.menu.width).toBeLessThanOrEqual(i.window.width);
  expect(barH).toBeGreaterThan(0);
};

describe('computeMenuLayout', () => {
  it('a mid-screen message: bar directly above it, menu directly below, message not moved', () => {
    const l = computeMenuLayout(base);
    expect(l.messageTop).toBe(400);
    expect(l.bar.top).toBe(400 - 8 - 52);
    expect(l.menu.top).toBe(400 + 60 + 8);
    expect(l.messageMaxHeight).toBeUndefined();
    inside(l, base);
  });

  it('a message at the very top: the whole group slides down so the bar is not cut off', () => {
    const i = { ...base, anchor: { ...base.anchor, y: 5 } };
    const l = computeMenuLayout(i);
    expect(l.bar.top).toBeGreaterThanOrEqual(i.insets.top);
    expect(l.messageTop).toBeGreaterThan(5); // moved down
    inside(l, i);
  });

  it('a message near the bottom (menu would not fit below): the group slides up', () => {
    const i = { ...base, anchor: { ...base.anchor, y: 740, height: 40 } };
    const l = computeMenuLayout(i);
    expect(l.messageTop).toBeLessThan(740); // moved up
    expect(l.menu.top + i.menu.height).toBeLessThanOrEqual(i.window.height - i.insets.bottom);
    inside(l, i);
  });

  it('a message taller than the room is clipped instead of pushing the menu off screen', () => {
    const i = { ...base, anchor: { ...base.anchor, y: 100, height: 1200 } };
    const l = computeMenuLayout(i);
    expect(l.messageMaxHeight).toBeDefined();
    expect(l.messageMaxHeight!).toBeGreaterThanOrEqual(64);
    inside(l, i);
  });

  it('left edge: a message hugging the left keeps the bar inside the screen', () => {
    const i = { ...base, anchor: { x: 0, y: 400, width: 100, height: 60 } };
    inside(computeMenuLayout(i), i);
  });

  it("right edge: my own (right-aligned) message aligns the popups to its right side and stays inside", () => {
    const i = { ...base, mine: true, anchor: { x: 200, y: 400, width: 200, height: 60 } };
    const l = computeMenuLayout(i);
    expect(l.menu.left + i.menu.width).toBe(400 - 8); // right edge pulled inside the margin
    inside(l, i);
  });

  it('a narrow screen: popups wider than the screen are clamped to it', () => {
    const i = { ...base, window: { width: 300, height: 800 } };
    const l = computeMenuLayout(i);
    expect(l.bar.left).toBeGreaterThanOrEqual(8);
    expect(l.bar.left + Math.min(i.bar.width, 300 - 16)).toBeLessThanOrEqual(300);
  });

  it('works for every vertical position on the screen', () => {
    for (let y = -50; y <= 900; y += 25) {
      for (const mine of [false, true]) {
        const i = { ...base, mine, anchor: { x: mine ? 180 : 20, y, width: 200, height: 70 } };
        inside(computeMenuLayout(i), i);
      }
    }
  });
});

describe('alignedLeft', () => {
  it("aligns to the message's own side", () => {
    expect(alignedLeft({ x: 50, y: 0, width: 100, height: 10 }, false, 80, 400, 8)).toBe(50);
    expect(alignedLeft({ x: 50, y: 0, width: 100, height: 10 }, true, 80, 400, 8)).toBe(70);
  });
});
