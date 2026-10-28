import { useEffect, useRef, type ReactNode } from 'react';
import { Animated, PanResponder, Pressable, StyleSheet, View } from 'react-native';
import { clampPosition, dragTo, isDrag, type Bounds, type Point, type Size } from '../meetings/floatingWindow';

/**
 * The small picture-in-picture tile of the video call: your own camera (or the other person, when the views are
 * swapped), or a camera-off placeholder. It can be dragged anywhere inside `bounds` (the screen minus the top bar and
 * the control panel, so it can never cover a control) and starts in the top-right corner of them. A touch that moves
 * more than a few pixels is a drag and never a tap; a still touch is `onPress`.
 *
 * It positions with `left`/`top` rather than a transform: Android draws video on a separate surface that follows
 * layout changes more reliably than animated transforms of a parent view.
 */
export function FloatingTile({
  bounds,
  size,
  onPress,
  onInteract,
  accessibilityLabel,
  accessibilityHint,
  children,
}: {
  bounds: Bounds;
  size: Size;
  /** A tap on the tile. Omit for a tile that does nothing when tapped. */
  onPress?: () => void;
  /** Any touch on the tile (drag or tap): the call screen uses it to keep its controls from hiding mid-gesture. */
  onInteract?: () => void;
  accessibilityLabel: string;
  accessibilityHint?: string;
  children: ReactNode;
}) {
  const initial = clampPosition({ x: bounds.right - size.w, y: bounds.top }, size, bounds);
  const current = useRef<Point>(initial);
  const pos = useRef(new Animated.ValueXY(initial)).current;
  const start = useRef<Point>(initial);
  // The PanResponder is created once; it reads the live geometry and callbacks through refs.
  const sizeRef = useRef(size);
  sizeRef.current = size;
  const boundsRef = useRef(bounds);
  boundsRef.current = bounds;
  const interactRef = useRef(onInteract);
  interactRef.current = onInteract;

  // The bounds move when the controls are hidden/shown or the screen rotates, and the size when the screen turns
  // sideways: keep the tile inside them.
  useEffect(() => {
    const fitted = clampPosition(current.current, size, bounds);
    if (fitted.x !== current.current.x || fitted.y !== current.current.y) {
      current.current = fitted;
      pos.setValue(fitted);
    }
  }, [bounds, size, pos]);

  const pan = useRef(
    PanResponder.create({
      onStartShouldSetPanResponder: () => false,
      onMoveShouldSetPanResponder: (_e, g) => isDrag(g.dx, g.dy),
      onPanResponderTerminationRequest: () => false,
      onPanResponderGrant: () => {
        start.current = current.current;
        interactRef.current?.();
      },
      onPanResponderMove: (_e, g) => {
        const next = dragTo(start.current, g.dx, g.dy, sizeRef.current, boundsRef.current);
        current.current = next;
        pos.setValue(next);
      },
      onPanResponderRelease: () => interactRef.current?.(),
    }),
  ).current;

  return (
    <Animated.View
      {...pan.panHandlers}
      style={[styles.card, { width: size.w, height: size.h, left: pos.x, top: pos.y }]}
      accessibilityLabel={accessibilityLabel}
    >
      <Pressable
        onPress={
          onPress
            ? () => {
                onInteract?.();
                onPress();
              }
            : undefined
        }
        accessibilityRole={onPress ? 'button' : undefined}
        accessibilityLabel={accessibilityLabel}
        accessibilityHint={accessibilityHint}
        style={styles.clip}
      >
        <View style={StyleSheet.absoluteFill} pointerEvents="none">
          {children}
        </View>
      </Pressable>
    </Animated.View>
  );
}

const styles = StyleSheet.create({
  card: {
    position: 'absolute',
    borderRadius: 16,
    borderWidth: 2,
    borderColor: 'rgba(255,255,255,0.75)',
    backgroundColor: '#0b0d18',
    elevation: 6,
    shadowColor: '#000',
    shadowOpacity: 0.35,
    shadowRadius: 6,
    shadowOffset: { width: 0, height: 2 },
  },
  clip: { flex: 1, borderRadius: 14, overflow: 'hidden' },
});
