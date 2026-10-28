/**
 * Geometry for the draggable "call in progress" window (FloatingCall). Pure, so every rule about where the
 * window may sit is unit-tested without a device.
 */
export interface Point {
  x: number;
  y: number;
}
export interface Size {
  w: number;
  h: number;
}
/** The area the window's edges must stay inside (screen coordinates). */
export interface Bounds {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

/** A touch that has moved this far (in either direction) is a drag, not a tap. */
export const DRAG_SLOP = 8;
/** Breathing room kept between the window and the screen / system bars. */
export const EDGE_MARGIN = 8;

export const isDrag = (dx: number, dy: number): boolean => Math.abs(dx) > DRAG_SLOP || Math.abs(dy) > DRAG_SLOP;

const clamp = (v: number, lo: number, hi: number) => Math.min(Math.max(v, lo), Math.max(lo, hi));

/** The nearest legal position: fully on screen, clear of the status bar and of the bottom navigation. */
export function clampPosition(p: Point, size: Size, b: Bounds): Point {
  return { x: clamp(p.x, b.left, b.right - size.w), y: clamp(p.y, b.top, b.bottom - size.h) };
}

/**
 * Where the window may sit: below the status bar / cutout, above the bottom navigation (so it never rests on
 * it), and inside the side insets (landscape cutouts). `bottomReserve` is the navigation bar's height.
 */
export function boundsFor(
  screen: { width: number; height: number },
  insets: { top: number; bottom: number; left: number; right: number },
  bottomReserve: number,
): Bounds {
  return {
    left: insets.left + EDGE_MARGIN,
    top: insets.top + EDGE_MARGIN,
    right: screen.width - insets.right - EDGE_MARGIN,
    bottom: screen.height - Math.max(insets.bottom, 10) - bottomReserve - EDGE_MARGIN,
  };
}

/** Where a fresh window first appears: the top-right, where the old fixed bar used to sit. */
export function defaultPosition(size: Size, b: Bounds): Point {
  return clampPosition({ x: b.right - size.w, y: b.top }, size, b);
}

/** A drag in progress: the position it started from, moved by the finger, kept on screen. */
export function dragTo(start: Point, dx: number, dy: number, size: Size, b: Bounds): Point {
  return clampPosition({ x: start.x + dx, y: start.y + dy }, size, b);
}
