import { EDGE_MARGIN, boundsFor, clampPosition, defaultPosition, dragTo, isDrag } from '../floatingWindow';

const insets = { top: 30, bottom: 20, left: 0, right: 0 };
const screen = { width: 400, height: 800 };
const NAV = 64;
const pill = { w: 224, h: 48 };
const card = { w: 112, h: 160 };
const bounds = boundsFor(screen, insets, NAV);

describe('boundsFor', () => {
  it('keeps clear of the status bar, the side edges and the bottom navigation', () => {
    expect(bounds).toEqual({ left: EDGE_MARGIN, top: 30 + EDGE_MARGIN, right: 400 - EDGE_MARGIN, bottom: 800 - 20 - NAV - EDGE_MARGIN });
  });

  it('uses at least a 10px bottom gap even with no gesture-bar inset (the tab bar floats that far up)', () => {
    expect(boundsFor(screen, { ...insets, bottom: 0 }, NAV).bottom).toBe(800 - 10 - NAV - EDGE_MARGIN);
  });

  it('honours side insets (landscape cutout)', () => {
    const b = boundsFor({ width: 800, height: 400 }, { top: 0, bottom: 0, left: 44, right: 44 }, NAV);
    expect(b.left).toBe(44 + EDGE_MARGIN);
    expect(b.right).toBe(800 - 44 - EDGE_MARGIN);
  });
});

describe('clampPosition', () => {
  it('leaves a legal position alone', () => {
    expect(clampPosition({ x: 50, y: 100 }, pill, bounds)).toEqual({ x: 50, y: 100 });
  });

  it('pulls a window that was dragged off any edge back fully on screen', () => {
    expect(clampPosition({ x: -500, y: -500 }, pill, bounds)).toEqual({ x: bounds.left, y: bounds.top });
    const far = clampPosition({ x: 9999, y: 9999 }, pill, bounds);
    expect(far).toEqual({ x: bounds.right - pill.w, y: bounds.bottom - pill.h });
    // …so its far edges are inside the bounds too
    expect(far.x + pill.w).toBeLessThanOrEqual(bounds.right);
    expect(far.y + pill.h).toBeLessThanOrEqual(bounds.bottom);
  });

  it('never rests on the bottom navigation', () => {
    const y = clampPosition({ x: 0, y: 9999 }, card, bounds).y;
    expect(y + card.h).toBeLessThanOrEqual(800 - 20 - NAV);
  });

  it('pins to the top-left when the area is smaller than the window (tiny or split screen) instead of going negative', () => {
    const tiny = boundsFor({ width: 100, height: 120 }, insets, NAV);
    const p = clampPosition({ x: 40, y: 40 }, card, tiny);
    expect(p).toEqual({ x: tiny.left, y: tiny.top });
  });
});

describe('defaultPosition', () => {
  it('starts at the top-right, where the fixed bar used to sit', () => {
    expect(defaultPosition(pill, bounds)).toEqual({ x: bounds.right - pill.w, y: bounds.top });
  });
});

describe('dragTo', () => {
  it('follows the finger from where the drag started', () => {
    expect(dragTo({ x: 100, y: 200 }, 30, -50, pill, bounds)).toEqual({ x: 130, y: 150 });
  });

  it('stays inside the bounds however far the finger goes', () => {
    expect(dragTo({ x: 100, y: 200 }, 5000, 5000, card, bounds)).toEqual({ x: bounds.right - card.w, y: bounds.bottom - card.h });
    expect(dragTo({ x: 100, y: 200 }, -5000, -5000, card, bounds)).toEqual({ x: bounds.left, y: bounds.top });
  });
});

describe('isDrag', () => {
  it('treats a small wobble as a tap and a real movement as a drag', () => {
    expect(isDrag(0, 0)).toBe(false);
    expect(isDrag(5, -5)).toBe(false);
    expect(isDrag(9, 0)).toBe(true);
    expect(isDrag(0, -12)).toBe(true);
  });
});
