/**
 * Synthetic touch events for driving a PanResponder's handlers the way React Native's responder system does
 * (see Libraries/Interaction/PanResponder.js): the capture-phase move handler is what updates `dx`/`dy`, the
 * bubbling one decides whether to claim the gesture, `onResponderGrant` restarts `dx`/`dy` from the claim point.
 */
type Handlers = Record<string, ((e: any) => any) | undefined>;

interface Touch {
  x: number;
  y: number;
  t: number;
}

function event(prev: Touch, cur: Touch, active = true) {
  return {
    nativeEvent: { touches: [{ pageX: cur.x, pageY: cur.y }] },
    touchHistory: {
      indexOfSingleActiveTouch: 0,
      numberActiveTouches: active ? 1 : 0,
      mostRecentTimeStamp: cur.t,
      touchBank: [
        {
          touchActive: active,
          startPageX: 0,
          startPageY: 0,
          startTimeStamp: 0,
          currentPageX: cur.x,
          currentPageY: cur.y,
          currentTimeStamp: cur.t,
          previousPageX: prev.x,
          previousPageY: prev.y,
          previousTimeStamp: prev.t,
        },
      ],
    },
  };
}

export interface DragResult {
  /** Whether the pan responder claimed the gesture at any point. */
  claimed: boolean;
}

/** Press at (0,0), move through `path` (offsets from the start), then release (or terminate the gesture instead). */
export function drag(handlers: Handlers, path: [number, number][], end: 'release' | 'terminate' = 'release'): DragResult {
  let prev: Touch = { x: 0, y: 0, t: 1 };
  handlers.onStartShouldSetResponderCapture?.(event(prev, prev));
  handlers.onStartShouldSetResponder?.(event(prev, prev));
  let claimed = false;
  let t = 1;
  for (const [x, y] of path) {
    t += 16;
    const cur: Touch = { x, y, t };
    const ev = event(prev, cur);
    if (!claimed) {
      handlers.onMoveShouldSetResponderCapture?.(ev);
      if (handlers.onMoveShouldSetResponder?.(ev)) {
        claimed = true;
        handlers.onResponderGrant?.(ev);
      }
    } else {
      handlers.onResponderMove?.(ev);
    }
    prev = cur;
  }
  if (claimed) {
    const last = event(prev, { ...prev, t: prev.t + 16 }, false);
    if (end === 'release') handlers.onResponderRelease?.(last);
    else handlers.onResponderTerminate?.(last);
  }
  return { claimed };
}

/** A straight horizontal drag of `distance` px in `steps` moves. */
export const horizontal = (distance: number, steps = 12): [number, number][] =>
  Array.from({ length: steps }, (_, i) => [Math.round((distance * (i + 1)) / steps), 0] as [number, number]);

/** A drag that is mostly vertical, like scrolling the list with a slightly crooked thumb. */
export const vertical = (distance: number, drift = 10, steps = 12): [number, number][] =>
  Array.from({ length: steps }, (_, i) => [Math.round((drift * (i + 1)) / steps), Math.round((distance * (i + 1)) / steps)] as [number, number]);
