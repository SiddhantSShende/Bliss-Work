/**
 * The numbers behind swipe-to-reply, free of React so every threshold is testable.
 *
 * A message row is dragged toward the reading direction's "end" (right in LTR). Four rules keep it from
 * misfiring:
 *  - it only claims the touch for a drag that is clearly HORIZONTAL (twice as far across as down) and past a
 *    small slop, so vertical scrolling of the list, taps and long presses are left alone;
 *  - the row follows the finger with growing resistance and never travels further than MAX;
 *  - Reply fires on release only if the finger went at least TRIGGER across — a small or accidental drift
 *    springs back and does nothing;
 *  - a drag the other way never counts.
 */

/** How far the finger must travel (px) before releasing replies. */
export const REPLY_TRIGGER_PX = 64;
/** The furthest the row itself is pulled. */
export const REPLY_MAX_PX = 88;
/** Horizontal movement before the gesture is even considered a swipe (a tap wobbles a few px). */
export const SWIPE_SLOP_PX = 14;
/** The drag must be at least this many times wider than tall. */
export const HORIZONTAL_BIAS = 2;

/** `1` toward the right (LTR), `-1` toward the left (RTL: the end side mirrors). */
export type SwipeDirection = 1 | -1;

/** Finger travel in the reply direction; 0 for a drag the other way. */
export const travel = (dx: number, dir: SwipeDirection): number => Math.max(0, dx * dir);

/** Should this move claim the gesture from the list / the bubble's own touchables? */
export function shouldCaptureSwipe(dx: number, dy: number, dir: SwipeDirection): boolean {
  return dx * dir > SWIPE_SLOP_PX && Math.abs(dx) > HORIZONTAL_BIAS * Math.abs(dy);
}

/** Where the row sits (px, in the reply direction) for a given finger travel: 1:1 up to the trigger, then resisted. */
export function rowOffset(dx: number, dir: SwipeDirection): number {
  const t = travel(dx, dir);
  if (t <= REPLY_TRIGGER_PX) return t;
  return Math.min(REPLY_MAX_PX, REPLY_TRIGGER_PX + (t - REPLY_TRIGGER_PX) * 0.35);
}

/** 0..1 for the reply icon: how far toward the trigger the drag is. */
export const swipeProgress = (dx: number, dir: SwipeDirection): number => Math.min(1, travel(dx, dir) / REPLY_TRIGGER_PX);

/** Whether releasing now replies. */
export const shouldReply = (dx: number, dir: SwipeDirection): boolean => travel(dx, dir) >= REPLY_TRIGGER_PX;
