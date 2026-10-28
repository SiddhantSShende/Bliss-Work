import { HORIZONTAL_BIAS, REPLY_MAX_PX, REPLY_TRIGGER_PX, rowOffset, shouldCaptureSwipe, shouldReply, SWIPE_SLOP_PX, swipeProgress, travel } from '../swipeReply';

describe('shouldCaptureSwipe (does the row claim the touch?)', () => {
  it('claims a clear horizontal drag in the reply direction', () => {
    expect(shouldCaptureSwipe(30, 4, 1)).toBe(true);
    expect(shouldCaptureSwipe(-30, 4, -1)).toBe(true); // RTL mirrors
  });
  it('leaves a small wobble alone — a tap or long press is not a swipe', () => {
    expect(shouldCaptureSwipe(SWIPE_SLOP_PX, 0, 1)).toBe(false);
    expect(shouldCaptureSwipe(6, 1, 1)).toBe(false);
  });
  it('leaves vertical scrolling to the list, even if it drifts sideways', () => {
    expect(shouldCaptureSwipe(20, 60, 1)).toBe(false);
    expect(shouldCaptureSwipe(30, 30, 1)).toBe(false);
    expect(shouldCaptureSwipe(30, 30 / HORIZONTAL_BIAS + 1, 1)).toBe(false);
  });
  it('ignores a drag the other way', () => {
    expect(shouldCaptureSwipe(-40, 0, 1)).toBe(false);
    expect(shouldCaptureSwipe(40, 0, -1)).toBe(false);
  });
});

describe('shouldReply (does letting go reply?)', () => {
  it('only once the threshold is reached', () => {
    expect(shouldReply(REPLY_TRIGGER_PX - 1, 1)).toBe(false);
    expect(shouldReply(REPLY_TRIGGER_PX, 1)).toBe(true);
    expect(shouldReply(200, 1)).toBe(true);
  });
  it('never for a small or backwards swipe', () => {
    expect(shouldReply(20, 1)).toBe(false);
    expect(shouldReply(-200, 1)).toBe(false);
  });
  it('mirrors in RTL', () => {
    expect(shouldReply(-REPLY_TRIGGER_PX, -1)).toBe(true);
    expect(shouldReply(REPLY_TRIGGER_PX, -1)).toBe(false);
  });
});

describe('rowOffset / swipeProgress', () => {
  it('follows the finger 1:1 up to the trigger, then resists, and stops at the maximum', () => {
    expect(rowOffset(30, 1)).toBe(30);
    expect(rowOffset(REPLY_TRIGGER_PX, 1)).toBe(REPLY_TRIGGER_PX);
    const past = rowOffset(REPLY_TRIGGER_PX + 40, 1);
    expect(past).toBeGreaterThan(REPLY_TRIGGER_PX);
    expect(past).toBeLessThan(REPLY_TRIGGER_PX + 40);
    expect(rowOffset(10_000, 1)).toBe(REPLY_MAX_PX);
  });
  it('does not move for a drag the wrong way', () => {
    expect(rowOffset(-50, 1)).toBe(0);
    expect(travel(-50, 1)).toBe(0);
  });
  it('drives the reply icon from 0 to 1 and no further', () => {
    expect(swipeProgress(0, 1)).toBe(0);
    expect(swipeProgress(REPLY_TRIGGER_PX / 2, 1)).toBeCloseTo(0.5);
    expect(swipeProgress(REPLY_TRIGGER_PX * 3, 1)).toBe(1);
  });
});
